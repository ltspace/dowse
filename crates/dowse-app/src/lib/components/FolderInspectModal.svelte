<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { fade, scale } from 'svelte/transition';
	import { open } from '@tauri-apps/plugin-dialog';
	import * as api from '../api';
	import type { InspectFolderResult } from '../types';
	import { t } from '../i18n';
	import { middleEllipsis } from '../pathTruncate';

	let {
		dir,
		mode,
		onconfirm,
		oncancel,
		onstoragechanged
	}: {
		dir: string;
		mode: 'rebuild' | 'add';
		onconfirm: (targetDir: string, options: { respectGitignore: boolean; ocrEnabled: boolean }) => void;
		oncancel: () => void;
		onstoragechanged?: () => void;
	} = $props();

	let currentDir = $state('');
	let respectGitignoreOverride = $state<boolean | null>(null);
	let ocrEnabledOverride = $state<boolean | null>(null);
	let result = $state<InspectFolderResult | null>(null);
	let loading = $state(true);
	let error = $state('');
	let migrating = $state(false);
	let storageMsg = $state('');
	let storageMsgErr = $state(false);
	let cardEl: HTMLDivElement | undefined = $state();
	let inspectToken = 0;

	let folderName = $derived.by(() => {
		const raw = result?.path ?? currentDir;
		const clean = raw.replace(/[\\/]+$/, '');
		const parts = clean.split(/[\\/]/);
		return parts[parts.length - 1] || raw;
	});

	let textTotal = $derived(
		result ? result.text_files + result.head_only_text_files : 0
	);

	let blockingConflict = $derived(
		mode === 'add' && Boolean(result?.nesting_conflict)
	);

	let advisoryMessages = $derived.by(() => {
		if (!result) return [] as string[];
		const msgs: string[] = [];
		const topImg = result.top_dirs_by_images?.[0] ?? null;
		const topFile = result.top_dirs_by_files?.[0] ?? null;
		for (const code of result.advisories ?? []) {
			if (code === 'drive_root') msgs.push(t.fiWarnDriveRoot);
			else if (code === 'user_profile_root') msgs.push(t.fiWarnUserProfile);
			else if (code === 'system_or_appdata') msgs.push(t.fiWarnSystemAppdata);
			else if (code === 'network_drive') msgs.push(t.fiWarnNetwork);
			else if (code === 'large_ocr_queue') {
				msgs.push(
					t.fiWarnLargeOcr(
						result.image_files.toLocaleString('en-US'),
						topImg ? `${topImg.name} · ${topImg.images.toLocaleString('en-US')}` : null
					)
				);
			} else if (code === 'large_index_footprint') {
				msgs.push(
					t.fiWarnLargeFootprint(
						t.formatBytes(result.estimated_index_bytes),
						topFile ? topFile.name : null
					)
				);
			} else if (code === 'low_disk_space') {
				msgs.push(t.fiWarnLowDisk);
			}
		}
		return msgs;
	});

	let canConfirm = $derived(!loading && !migrating && result !== null && !blockingConflict);

	async function runInspect(targetDir: string, gitignore: boolean | null, ocr: boolean | null) {
		const token = ++inspectToken;
		loading = true;
		error = '';
		try {
			const res = await api.inspectFolder(targetDir, gitignore, ocr);
			if (token !== inspectToken) return;
			result = res;
			if (gitignore === null) respectGitignoreOverride = res.effective_respect_gitignore;
			if (ocr === null) ocrEnabledOverride = res.effective_ocr_enabled;
		} catch (err) {
			if (token !== inspectToken) return;
			result = null;
			error = t.fiInspectFailed(String(err));
		} finally {
			if (token === inspectToken) loading = false;
		}
	}

	function toggleOcr() {
		if (loading || migrating || ocrEnabledOverride === null) return;
		const next = !ocrEnabledOverride;
		ocrEnabledOverride = next;
		void runInspect(currentDir, respectGitignoreOverride, next);
	}

	function toggleGitignore() {
		if (loading || migrating || respectGitignoreOverride === null) return;
		const next = !respectGitignoreOverride;
		respectGitignoreOverride = next;
		void runInspect(currentDir, next, ocrEnabledOverride);
	}

	async function changeTargetFolder() {
		if (migrating) return;
		const picked = await open({
			directory: true,
			multiple: false,
			title: mode === 'add' ? t.dialogAddFolder : t.dialogPickIndexFolder
		});
		if (!picked || Array.isArray(picked)) {
			tick().then(() => cardEl?.focus());
			return;
		}
		currentDir = picked;
		await runInspect(picked, respectGitignoreOverride, ocrEnabledOverride);
		tick().then(() => cardEl?.focus());
	}

	async function changeStorageLocation() {
		if (migrating) return;
		const picked = await open({
			directory: true,
			multiple: false,
			title: t.dialogPickStorageFolder
		});
		if (!picked || Array.isArray(picked)) {
			tick().then(() => cardEl?.focus());
			return;
		}
		migrating = true;
		storageMsg = t.setStorageMigrating;
		storageMsgErr = false;
		try {
			const res = await api.migrateStorage(picked);
			storageMsg = res.cleanup_warning
				? t.setStorageMigratedWithWarning(res.cleanup_warning)
				: t.setStorageMigrated(t.formatBytes(res.copied_bytes), res.had_existing_index);
			storageMsgErr = false;
			onstoragechanged?.();
			await runInspect(currentDir, respectGitignoreOverride, ocrEnabledOverride);
		} catch (err) {
			storageMsg = t.setStorageMigrateFailed(String(err));
			storageMsgErr = true;
		} finally {
			migrating = false;
			tick().then(() => cardEl?.focus());
		}
	}

	function confirm() {
		if (!canConfirm || !result) return;
		onconfirm(result.path, {
			respectGitignore: respectGitignoreOverride ?? result.effective_respect_gitignore,
			ocrEnabled: ocrEnabledOverride ?? result.effective_ocr_enabled
		});
	}

	function handleKeydown(e: KeyboardEvent) {
		if (e.key === 'Escape') {
			e.preventDefault();
			e.stopPropagation();
			if (!migrating) oncancel();
			return;
		}
		if (e.key === 'Enter' && e.target === cardEl && canConfirm) {
			e.preventDefault();
			e.stopPropagation();
			confirm();
		}
	}

	onMount(() => {
		currentDir = dir;
		cardEl?.focus();
		void runInspect(dir, null, null);
	});
</script>

<div
	class="scrim"
	role="presentation"
	onclick={() => {
		if (!migrating) oncancel();
	}}
	onkeydown={handleKeydown}
	in:fade={{ duration: 95 }}
	out:fade={{ duration: 70 }}
>
	<div
		bind:this={cardEl}
		class="card"
		role="dialog"
		aria-modal="true"
		aria-label={mode === 'add' ? t.fiTitleAdd : t.fiTitleRebuild}
		data-testid="folder-inspect-modal"
		tabindex="-1"
		onclick={(e) => e.stopPropagation()}
		onkeydown={handleKeydown}
		in:scale={{ duration: 130, start: 0.97, opacity: 0 }}
	>
		<div class="head">
			<h2 class="title">{mode === 'add' ? t.fiTitleAdd : t.fiTitleRebuild}</h2>
			<button
				type="button"
				class="close"
				disabled={migrating}
				aria-label={t.fiCloseLabel}
				onclick={oncancel}
			>
				<svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
					<path
						d="M1.5 1.5l9 9M10.5 1.5l-9 9"
						stroke="currentColor"
						stroke-width="1.4"
						stroke-linecap="round"
					/>
				</svg>
			</button>
		</div>

		<div class="folder-bar">
			<div class="folder-meta">
				<span class="folder-name">{folderName}</span>
				<span class="folder-path mono" title={result?.path ?? currentDir}>
					{middleEllipsis(result?.path ?? currentDir, 56)}
				</span>
			</div>
			<button type="button" class="mini-btn" disabled={migrating} onclick={changeTargetFolder}>
				{t.fiChangeFolder}
			</button>
		</div>

		{#if loading && !result}
			<div class="loading-box">{t.fiScanning}</div>
		{:else if error}
			<div class="callout error">{error}</div>
		{:else if result}
			{#if blockingConflict}
				<div class="callout error">{result.nesting_conflict}</div>
			{:else if result.already_indexed && mode === 'add'}
				<div class="callout info">{t.fiAlreadyIndexed}</div>
			{/if}

			{#if advisoryMessages.length > 0}
				<div class="callout warn">
					{#each advisoryMessages as msg (msg)}
						<p class="advisory-line">{msg}</p>
					{/each}
				</div>
			{/if}

			<div class="stats-grid">
				<div class="stat-box">
					<span class="stat-label">{t.fiFilesHeading}</span>
					<span class="stat-value mono">{t.fiFilesTotal(result.total_indexable_files.toLocaleString('en-US'))}</span>
					<span class="stat-sub mono">
						{t.fiCatText(textTotal.toLocaleString('en-US'))} · {t.fiCatDoc(result.doc_files.toLocaleString('en-US'))} · {t.fiCatImage(result.image_files.toLocaleString('en-US'))}
					</span>
				</div>
				<div class="stat-box">
					<span class="stat-label">{t.fiSpaceHeading}</span>
					<span class="stat-value mono">{t.fiApprox(t.formatBytes(result.estimated_index_bytes))}</span>
					<span class="stat-sub">
						{t.fiSkippedNote(result.skipped_total.toLocaleString('en-US'))}{#if result.skipped_secret > 0} {t.fiSkippedSecretNote(result.skipped_secret.toLocaleString('en-US'))}{/if}
					</span>
				</div>
			</div>

			<div class="stages-box">
				<span class="stat-label">{t.fiTimeHeading}</span>
				<div class="stage-row">
					<div class="stage-left">
						<span class="stage-dot active" aria-hidden="true"></span>
						<div>
							<p class="stage-title">{t.fiStage1Label}</p>
							<p class="stage-desc">{t.fiStage1Desc}</p>
						</div>
					</div>
					<span class="stage-eta mono">{t.formatDurationEstimate(result.estimated_text_seconds)}</span>
				</div>
				<div class="stage-row">
					<div class="stage-left">
						<span class="stage-dot" aria-hidden="true"></span>
						<div>
							<p class="stage-title">{t.fiStage2Label}</p>
							<p class="stage-desc">{t.fiStage2Desc}</p>
						</div>
					</div>
					<span class="stage-eta mono">
						{#if !result.effective_ocr_enabled}
							{t.fiStage2Off}
						{:else if result.image_files === 0}
							{t.fiStage2NoImages}
						{:else}
							{t.formatDurationEstimate(result.estimated_ocr_seconds)}{t.fiBgSuffix}
						{/if}
					</span>
				</div>
			</div>

			<div class="storage-row">
				<div class="storage-meta">
					<span class="stat-label">{t.fiStorageHeading}</span>
					<span class="storage-path mono" title={result.storage.storage_dir}>
						{middleEllipsis(result.storage.storage_dir, 46)}{#if result.storage.available_disk_bytes !== null} · {t.fiStorageFree(t.formatBytes(result.storage.available_disk_bytes))}{/if}
					</span>
				</div>
				<button
					type="button"
					class="mini-btn"
					disabled={migrating || loading}
					onclick={changeStorageLocation}
				>
					{migrating ? t.fiStorageChanging : t.fiStorageChange}
				</button>
			</div>
			{#if storageMsg}
				<p class="storage-msg" class:err={storageMsgErr}>{storageMsg}</p>
			{/if}

			<div class="options-box">
				<span class="stat-label">{t.fiOptionsHeading}</span>
				<button
					type="button"
					class="opt-row"
					role="switch"
					aria-checked={ocrEnabledOverride ?? result.effective_ocr_enabled}
					disabled={loading || migrating}
					onclick={toggleOcr}
				>
					<span class="opt-text">
						<span class="opt-title">{t.fiOptOcrTitle}</span>
						<span class="opt-hint">{t.fiOptOcrHint}</span>
					</span>
					<span class="switch" class:on={ocrEnabledOverride ?? result.effective_ocr_enabled} aria-hidden="true">
						<span class="knob"></span>
					</span>
				</button>
				<button
					type="button"
					class="opt-row"
					role="switch"
					aria-checked={respectGitignoreOverride ?? result.effective_respect_gitignore}
					disabled={loading || migrating}
					onclick={toggleGitignore}
				>
					<span class="opt-text">
						<span class="opt-title">{t.fiOptGitignoreTitle}</span>
						<span class="opt-hint">{t.fiOptGitignoreHint}</span>
					</span>
					<span class="switch" class:on={respectGitignoreOverride ?? result.effective_respect_gitignore} aria-hidden="true">
						<span class="knob"></span>
					</span>
				</button>
			</div>
		{/if}

		<div class="footer">
			<button type="button" class="mini-btn" disabled={migrating} onclick={oncancel}>
				{t.fiCancel}
			</button>
			<button
				type="button"
				class="confirm-btn"
				data-testid="inspect-confirm-btn"
				disabled={!canConfirm}
				onclick={confirm}
			>
				{mode === 'add' ? t.fiConfirmAdd : t.fiConfirmRebuild}
			</button>
		</div>
	</div>
</div>

<style>
	.scrim {
		position: absolute;
		inset: 0;
		z-index: 70;
		display: flex;
		align-items: center;
		justify-content: center;
		background: var(--scrim-bg);
		backdrop-filter: blur(8px);
		-webkit-backdrop-filter: blur(8px);
	}

	.card {
		display: flex;
		flex-direction: column;
		gap: 10px;
		width: min(510px, calc(100% - 28px));
		max-height: calc(100% - 24px);
		overflow-y: auto;
		padding: 16px 20px 16px;
		text-align: left;
		background: var(--surface-elevated);
		backdrop-filter: var(--surface-backdrop);
		-webkit-backdrop-filter: var(--surface-backdrop);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-row);
		box-shadow: var(--panel-shadow);
		outline: none;
	}

	.head {
		display: flex;
		align-items: center;
		justify-content: space-between;
	}

	.title {
		margin: 0;
		font-size: 13.5px;
		font-weight: 600;
		color: var(--fg-primary);
	}

	.close {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 22px;
		height: 22px;
		border: none;
		background: transparent;
		border-radius: var(--radius-chip);
		color: var(--fg-tertiary);
		cursor: default;
	}

	.close:hover:not(:disabled) {
		color: var(--fg-primary);
		background: var(--row-hover);
	}

	.folder-bar {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
		padding: 8px 10px;
		background: var(--input-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
	}

	.folder-meta {
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.folder-name {
		font-size: 12.5px;
		font-weight: 600;
		color: var(--fg-primary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.folder-path {
		font-family: var(--font-mono);
		font-size: 10.5px;
		color: var(--fg-tertiary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.loading-box {
		padding: 20px 12px;
		text-align: center;
		font-size: 12px;
		color: var(--fg-secondary);
		background: var(--input-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
	}

	.callout {
		display: flex;
		flex-direction: column;
		gap: 4px;
		padding: 8px 10px;
		border-radius: var(--radius-chip);
		font-size: 11px;
		line-height: 1.5;
		color: var(--fg-primary);
		border: 1px solid var(--panel-border);
		background: var(--input-bg);
	}

	.callout.warn {
		border-color: color-mix(in srgb, #d97706 45%, var(--panel-border));
		background: color-mix(in srgb, #d97706 8%, var(--input-bg));
	}

	.callout.error {
		border-color: color-mix(in srgb, #ef4444 45%, var(--panel-border));
		background: color-mix(in srgb, #ef4444 8%, var(--input-bg));
	}

	.callout.info {
		border-color: var(--accent-border);
		background: var(--accent-soft);
	}

	.advisory-line {
		margin: 0;
	}

	.stats-grid {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 8px;
	}

	.stat-box,
	.stages-box,
	.options-box {
		display: flex;
		flex-direction: column;
		gap: 5px;
		padding: 9px 11px;
		background: var(--input-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
	}

	.stat-label {
		font-size: 10.5px;
		font-weight: 500;
		color: var(--fg-tertiary);
	}

	.stat-value {
		font-size: 15px;
		font-weight: 600;
		color: var(--fg-primary);
	}

	.stat-sub {
		font-size: 10.5px;
		line-height: 1.4;
		color: var(--fg-secondary);
	}

	.stage-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
		padding: 2px 0;
	}

	.stage-left {
		display: flex;
		align-items: flex-start;
		gap: 8px;
		min-width: 0;
	}

	.stage-dot {
		width: 7px;
		height: 7px;
		margin-top: 5px;
		border-radius: 999px;
		background: var(--divider);
		flex-shrink: 0;
	}

	.stage-dot.active {
		background: var(--accent-caret);
	}

	.stage-title {
		margin: 0;
		font-size: 11.5px;
		font-weight: 500;
		color: var(--fg-primary);
	}

	.stage-desc {
		margin: 0;
		font-size: 10.5px;
		color: var(--fg-tertiary);
		line-height: 1.35;
	}

	.stage-eta {
		flex-shrink: 0;
		font-size: 11px;
		font-weight: 500;
		color: var(--fg-secondary);
		white-space: nowrap;
	}

	.storage-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
		padding: 8px 11px;
		background: var(--input-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
	}

	.storage-meta {
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.storage-path {
		font-family: var(--font-mono);
		font-size: 10.5px;
		color: var(--fg-secondary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.storage-msg {
		margin: -4px 0 0;
		font-size: 10.5px;
		color: var(--accent-strong);
	}

	.storage-msg.err {
		color: color-mix(in srgb, #ef4444 82%, var(--fg-primary));
	}

	.opt-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
		width: 100%;
		padding: 4px 0;
		border: none;
		background: transparent;
		text-align: left;
		cursor: default;
	}

	.opt-text {
		display: flex;
		flex-direction: column;
		gap: 1px;
		min-width: 0;
	}

	.opt-title {
		font-size: 11.5px;
		font-weight: 500;
		color: var(--fg-primary);
	}

	.opt-hint {
		font-size: 10.5px;
		color: var(--fg-tertiary);
		line-height: 1.35;
	}

	.switch {
		position: relative;
		width: 30px;
		height: 17px;
		border-radius: 999px;
		background: var(--divider);
		flex-shrink: 0;
		transition: background 140ms ease-out;
	}

	.switch.on {
		background: var(--accent-caret);
	}

	.knob {
		position: absolute;
		top: 2px;
		left: 2px;
		width: 13px;
		height: 13px;
		border-radius: 999px;
		background: #fff;
		box-shadow: 0 1px 2px rgba(0, 0, 0, 0.18);
		transition: transform 140ms var(--ease-spring);
	}

	.switch.on .knob {
		transform: translateX(13px);
	}

	.footer {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		gap: 8px;
		padding-top: 4px;
	}

	.mini-btn {
		flex-shrink: 0;
		font: inherit;
		font-size: 11.5px;
		font-weight: 500;
		padding: 5px 11px;
		border-radius: var(--radius-chip);
		border: 1px solid var(--panel-border);
		background: transparent;
		color: var(--fg-secondary);
		cursor: default;
	}

	.mini-btn:hover:not(:disabled) {
		background: var(--row-hover);
		color: var(--fg-primary);
	}

	.confirm-btn {
		flex-shrink: 0;
		font: inherit;
		font-size: 11.5px;
		font-weight: 500;
		padding: 5px 14px;
		border-radius: var(--radius-chip);
		border: 1px solid var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
		cursor: default;
	}

	.confirm-btn:hover:not(:disabled) {
		filter: brightness(1.05);
	}

	.mini-btn:disabled,
	.confirm-btn:disabled,
	.close:disabled {
		opacity: 0.45;
	}

	.mono {
		font-variant-numeric: tabular-nums;
	}
</style>
