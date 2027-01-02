<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { open } from '@tauri-apps/plugin-dialog';
	import * as api from '../api';
	import type { FolderOptions, InspectFolderResult } from '../types';
	import { t } from '../i18n';
	import { middleEllipsis } from '../pathTruncate';
	import { scrollFade } from '../scrollFade';
	import { panelPop, scrimFade } from '../transitions';

	let {
		dir,
		mode,
		onconfirm,
		oncancel,
		onstoragechanged
	}: {
		dir: string;
		mode: 'rebuild' | 'add';
		onconfirm: (targetDir: string, options: FolderOptions) => void;
		oncancel: () => void;
		onstoragechanged?: () => void;
	} = $props();

	let currentDir = $state('');
	let respectGitignoreOverride = $state<boolean | null>(null);
	let ocrEnabledOverride = $state<boolean | null>(null);
	/// 读视频字幕不影响预检统计，切换时不用重新预检。
	let mediaTextEnabled = $state(false);
	let result = $state<InspectFolderResult | null>(null);
	let loading = $state(true);
	let error = $state('');
	let migrating = $state(false);
	let storageMsg = $state('');
	let storageMsgErr = $state(false);
	let cardEl: HTMLDivElement | undefined = $state();
	let inspectToken = 0;

	// Progressive disclosure & scroll-edge states
	let detailsOpen = $state(false);
	let optionsOpen = $state(false);
	let warningsExpanded = $state(false);
	let userToggledOptions = false;
	let userToggledWarnings = false;
	let scrolledTop = $state(false);
	let scrolledBottom = $state(false);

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

	let advisoriesList = $derived(result?.advisories ?? []);

	const ADVISORY_PRIORITY: Record<string, number> = {
		drive_root: 0,
		user_profile_root: 1,
		system_or_appdata: 2,
		low_disk_space: 3,
		large_ocr_queue: 4,
		network_drive: 5,
		large_index_footprint: 6
	};

	let advisoryMessages = $derived.by(() => {
		if (!result) return [] as { code: string; text: string }[];
		const msgs: { code: string; text: string }[] = [];
		const topImg = result.top_dirs_by_images?.[0] ?? null;
		const topFile = result.top_dirs_by_files?.[0] ?? null;
		for (const code of advisoriesList) {
			if (code === 'drive_root') msgs.push({ code, text: t.fiWarnDriveRoot });
			else if (code === 'user_profile_root') msgs.push({ code, text: t.fiWarnUserProfile });
			else if (code === 'system_or_appdata') msgs.push({ code, text: t.fiWarnSystemAppdata });
			else if (code === 'network_drive') msgs.push({ code, text: t.fiWarnNetwork });
			else if (code === 'large_ocr_queue') {
				msgs.push({
					code,
					text: t.fiWarnLargeOcr(
						result.image_files.toLocaleString('en-US'),
						topImg ? `${topImg.name} · ${topImg.images.toLocaleString('en-US')}` : null
					)
				});
			} else if (code === 'large_index_footprint') {
				msgs.push({
					code,
					text: t.fiWarnLargeFootprint(
						t.formatBytes(result.estimated_index_bytes),
						topFile ? topFile.name : null
					)
				});
			} else if (code === 'low_disk_space') {
				msgs.push({ code, text: t.fiWarnLowDisk });
			}
		}
		msgs.sort((a, b) => (ADVISORY_PRIORITY[a.code] ?? 99) - (ADVISORY_PRIORITY[b.code] ?? 99));
		return msgs;
	});

	let primaryWarning = $derived(advisoryMessages[0] ?? null);
	let extraWarnings = $derived(advisoryMessages.slice(1));
	let isLowDisk = $derived(advisoriesList.includes('low_disk_space'));
	let compactWarnLayout = $derived(warningsExpanded && extraWarnings.length > 0);
	let warnOptionsLayout = $derived(Boolean(primaryWarning) && optionsOpen && !compactWarnLayout);

	let ocrActive = $derived(ocrEnabledOverride ?? result?.effective_ocr_enabled ?? true);
	let gitignoreActive = $derived(
		respectGitignoreOverride ?? result?.effective_respect_gitignore ?? true
	);

	let stage2Text = $derived.by(() => {
		if (!result) return '';
		if (!ocrActive) return t.fiStage2Off;
		if (result.image_files === 0) return t.fiStage2NoImages;
		return t.formatDurationEstimate(result.estimated_ocr_seconds);
	});

	let optionsSummaryBase = $derived.by(() => {
		if (!result) return '';
		return [
			ocrActive ? t.fiOcrShortOn : t.fiOcrShortOff,
			...(mediaTextEnabled ? [t.setFolderMediaText] : []),
			gitignoreActive ? t.fiGitignoreShortOn : t.fiGitignoreShortOff
		].join(' · ');
	});

	let storageFreeSummary = $derived(
		result?.storage.available_disk_bytes != null
			? t.fiStorageFree(t.formatBytes(result.storage.available_disk_bytes))
			: ''
	);

	let detailsSummary = $derived.by(() => {
		if (!result) return '';
		const items = [
			t.fiCatText(textTotal.toLocaleString('en-US')),
			t.fiCatDoc(result.doc_files.toLocaleString('en-US'))
		];
		if (result.skipped_total > 0) {
			items.push(t.fiSkippedShort(result.skipped_total.toLocaleString('en-US')));
		}
		return items.join(' · ');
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
			// Auto-open the options/storage drawer when an advisory directly points to a control inside it,
			// and auto-expand extra warnings if one of those actionable advisories would otherwise stay hidden.
			const codes = res.advisories ?? [];
			const hasActionableOptionWarn =
				codes.includes('large_ocr_queue') || codes.includes('low_disk_space');
			if (!userToggledOptions && hasActionableOptionWarn) {
				optionsOpen = true;
			}
			if (!userToggledWarnings && hasActionableOptionWarn) {
				const sorted = [...codes].sort(
					(a, b) => (ADVISORY_PRIORITY[a] ?? 99) - (ADVISORY_PRIORITY[b] ?? 99)
				);
				const hiddenActionable = sorted
					.slice(1)
					.some((c) => c === 'large_ocr_queue' || c === 'low_disk_space');
				if (hiddenActionable) warningsExpanded = true;
			}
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

	function toggleOptions() {
		userToggledOptions = true;
		optionsOpen = !optionsOpen;
	}

	function toggleWarnings() {
		userToggledWarnings = true;
		warningsExpanded = !warningsExpanded;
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
		if (!(await api.confirmDriveRootIfNeeded(picked))) {
			tick().then(() => cardEl?.focus());
			return;
		}
		currentDir = picked;
		userToggledOptions = false;
		userToggledWarnings = false;
		optionsOpen = false;
		warningsExpanded = false;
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
			ocrEnabled: ocrEnabledOverride ?? result.effective_ocr_enabled,
			mediaTextEnabled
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
	in:scrimFade={{ duration: 200 }}
	out:scrimFade={{ duration: 140 }}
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
		in:panelPop={{ duration: 250, y: 10, start: 0.968 }}
		out:panelPop={{ duration: 150, y: 6, start: 0.978, out: true }}
	>
		<!-- Fixed Header: title + target folder line stay anchored while scrolling -->
		<header class="modal-header" class:scrolled={scrolledTop}>
			<div class="head-row">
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

			<div class="folder-line">
				<span class="folder-icon" aria-hidden="true">
					<svg width="15" height="15" viewBox="0 0 16 16" fill="none">
						<path
							d="M2.1 4.2A1.4 1.4 0 0 1 3.5 2.8h2.8l1.25 1.45h4.95a1.4 1.4 0 0 1 1.4 1.4v6.1a1.4 1.4 0 0 1-1.4 1.4h-9a1.4 1.4 0 0 1-1.4-1.4V4.2Z"
							stroke="currentColor"
							stroke-width="1.35"
							stroke-linejoin="round"
						/>
					</svg>
				</span>
				<div class="folder-meta">
					<span class="folder-name">{folderName}</span>
					<span class="folder-path mono" title={result?.path ?? currentDir}>
						{middleEllipsis(result?.path ?? currentDir, 52)}
					</span>
				</div>
				<button type="button" class="mini-btn" disabled={migrating} onclick={changeTargetFolder}>
					{t.fiChangeFolder}
				</button>
			</div>
		</header>

		<!-- Scrollable Body with dynamic top/bottom gradient fade mask -->
		<div
			class="modal-body"
			class:compact-warn={compactWarnLayout}
			class:warn-options-open={warnOptionsLayout}
			use:scrollFade={{
				topSize: 18,
				bottomSize: 30,
				onstate: (s) => {
					scrolledTop = s.canScrollTop;
					scrolledBottom = s.canScrollBottom;
				}
			}}
		>
			{#if loading && !result}
				<div class="skeleton-wrap" aria-label={t.fiScanning}>
					<div class="skeleton-metrics">
						<div class="sk-col">
							<span class="sk-bar w48"></span>
							<span class="sk-bar lg w76"></span>
							<span class="sk-bar w60"></span>
						</div>
						<div class="sk-col">
							<span class="sk-bar w48"></span>
							<span class="sk-bar lg w68"></span>
							<span class="sk-bar w52"></span>
						</div>
						<div class="sk-col">
							<span class="sk-bar w48"></span>
							<span class="sk-bar lg w60"></span>
							<span class="sk-bar w72"></span>
						</div>
					</div>
					<p class="scanning-note">{t.fiScanning}</p>
				</div>
			{:else if error}
				<div class="callout error">
					<svg class="callout-icon" width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
						<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.35" />
						<path d="M8 5v3.6M8 10.9v.1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
					</svg>
					<p class="advisory-line">{error}</p>
				</div>
			{:else if result}
				{#if blockingConflict}
					<div class="callout error">
						<svg class="callout-icon" width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
							<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.35" />
							<path d="M5.7 5.7l4.6 4.6M10.3 5.7l-4.6 4.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" />
						</svg>
						<p class="advisory-line">{result.nesting_conflict}</p>
					</div>
				{:else if result.already_indexed && mode === 'add'}
					<div class="callout info">
						<svg class="callout-icon" width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
							<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.35" />
							<path d="M8 7.3v3.5M8 5v.1" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
						</svg>
						<p class="advisory-line">{t.fiAlreadyIndexed}</p>
					</div>
				{/if}

				{#if primaryWarning}
					<div class="callout warn">
						<div class="callout-main">
							<svg class="callout-icon" width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
								<path
									d="M7.15 2.75a1 1 0 0 1 1.7 0l5.45 9.6A1 1 0 0 1 13.43 13.8H2.57a1 1 0 0 1-.87-1.45l5.45-9.6Z"
									stroke="currentColor"
									stroke-width="1.3"
									stroke-linejoin="round"
								/>
								<path d="M8 6.1v3.1M8 11.2v.1" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" />
							</svg>
							<div class="callout-text">
								<p class="advisory-line">{primaryWarning.text}</p>
								{#if extraWarnings.length > 0}
									<div class="disclosure-body" class:open={warningsExpanded}>
										<div class="disclosure-inner">
											<ul class="extra-warnings">
												{#each extraWarnings as warn (warn.code)}
													<li>{warn.text}</li>
												{/each}
											</ul>
										</div>
									</div>
									<button
										type="button"
										class="inline-disclosure-btn"
										aria-expanded={warningsExpanded}
										onclick={toggleWarnings}
									>
										<span>
											{warningsExpanded
												? t.fiCollapse
												: `${t.fiMoreWarnings(extraWarnings.length)} · ${t.fiExpand}`}
										</span>
										<svg
											class="chev"
											class:open={warningsExpanded}
											width="10"
											height="10"
											viewBox="0 0 10 10"
											fill="none"
											aria-hidden="true"
										>
											<path
												d="M2.5 3.8 5 6.3l2.5-2.5"
												stroke="currentColor"
												stroke-width="1.35"
												stroke-linecap="round"
												stroke-linejoin="round"
											/>
										</svg>
									</button>
								{/if}
							</div>
						</div>
					</div>
				{/if}

				<!-- Hero Metrics Strip: calm typographic rhythm, zero box soup -->
				<section class="metrics-strip" class:reloading={loading}>
					<div class="metric">
						<span class="metric-label">{t.fiFilesHeading}</span>
						<span class="metric-value mono">
							{result.total_indexable_files.toLocaleString('en-US')}<span class="metric-unit">{t.fiFilesUnit}</span>
						</span>
						<span class="metric-sub mono">
							{t.fiCatImage(result.image_files.toLocaleString('en-US'))}
						</span>
					</div>
					<span class="metric-sep" aria-hidden="true"></span>
					<div class="metric">
						<span class="metric-label">{t.fiSpaceHeading}</span>
						<span class="metric-value mono">
							<span class="metric-prefix">~</span>{t.formatBytes(result.estimated_index_bytes)}
						</span>
						<span class="metric-sub">
							{t.fiSkippedShort(result.skipped_total.toLocaleString('en-US'))}
						</span>
					</div>
					<span class="metric-sep" aria-hidden="true"></span>
					<div class="metric">
						<span class="metric-label">{t.fiStage1Short}</span>
						<span class="metric-value mono">
							{t.formatDurationEstimate(result.estimated_text_seconds)}
						</span>
						<span class="metric-sub">
							{#if !ocrActive || result.image_files === 0}
								{stage2Text}
							{:else}
								{t.fiStage2Summary(stage2Text)}
							{/if}
						</span>
					</div>
				</section>

				<!-- Progressive Disclosure Sections -->
				<div class="disclosure-list">
					<!-- 1. Breakdown & 2-stage explanation (collapsed by default) -->
					<div class="disclosure-section">
						<button
							type="button"
							class="disclosure-trigger"
							aria-expanded={detailsOpen}
							onclick={() => (detailsOpen = !detailsOpen)}
						>
							<span class="trigger-label">{t.fiDetailsToggle}</span>
							{#if !detailsOpen}
								<span class="trigger-summary mono">{detailsSummary}</span>
							{/if}
							<svg
								class="chev"
								class:open={detailsOpen}
								width="12"
								height="12"
								viewBox="0 0 12 12"
								fill="none"
								aria-hidden="true"
							>
								<path
									d="M3 4.5 6 7.5l3-3"
									stroke="currentColor"
									stroke-width="1.35"
									stroke-linecap="round"
									stroke-linejoin="round"
								/>
							</svg>
						</button>

						<div class="disclosure-body" class:open={detailsOpen}>
							<div class="disclosure-inner">
								<div class="section-content">
									<div class="breakdown-chips mono">
										<span class="bd-chip">{t.fiCatText(textTotal.toLocaleString('en-US'))}</span>
										<span class="bd-chip">{t.fiCatDoc(result.doc_files.toLocaleString('en-US'))}</span>
										<span class="bd-chip">{t.fiCatImage(result.image_files.toLocaleString('en-US'))}</span>
										<span class="bd-chip">{t.fiCatMedia(result.media_files.toLocaleString('en-US'))}</span>
									</div>
									<p class="detail-note">
										{t.fiSkippedNote(result.skipped_total.toLocaleString('en-US'))}{#if result.skipped_secret > 0} {t.fiSkippedSecretNote(result.skipped_secret.toLocaleString('en-US'))}{/if}
									</p>
									<div class="timeline">
										<div class="stage-row">
											<span class="stage-marker" aria-hidden="true">
												<span class="stage-dot active"></span>
												<span class="stage-stem"></span>
											</span>
											<div class="stage-info">
												<p class="stage-title">{t.fiStage1Label}</p>
												<p class="stage-desc">{t.fiStage1Desc}</p>
											</div>
											<span class="stage-eta mono">
												{t.formatDurationEstimate(result.estimated_text_seconds)}
											</span>
										</div>
										<div class="stage-row">
											<span class="stage-marker" aria-hidden="true">
												<span class="stage-dot" class:active={ocrActive && result.image_files > 0}></span>
											</span>
											<div class="stage-info">
												<p class="stage-title">{t.fiStage2Label}</p>
												<p class="stage-desc">{t.fiStage2Desc}</p>
											</div>
											<span class="stage-eta mono">
												{#if !ocrActive}
													{t.fiStage2Off}
												{:else if result.image_files === 0}
													{t.fiStage2NoImages}
												{:else}
													{stage2Text}{t.fiBgSuffix}
												{/if}
											</span>
										</div>
									</div>
								</div>
							</div>
						</div>
					</div>

					<!-- 2. Folder options & index storage (always below warnings & summary; auto-opens on OCR/disk advisories) -->
					<div class="disclosure-section">
						<button
							type="button"
							class="disclosure-trigger"
							aria-expanded={optionsOpen}
							data-testid="inspect-options-toggle"
							onclick={toggleOptions}
						>
							<span class="trigger-label">{t.fiOptionsToggle}</span>
							<span class="trigger-summary mono" class:is-open={optionsOpen}>
								{optionsSummaryBase}{#if storageFreeSummary}{' · '}<span class:low-disk={isLowDisk}>{storageFreeSummary}</span>{/if}
							</span>
							<svg
								class="chev"
								class:open={optionsOpen}
								width="12"
								height="12"
								viewBox="0 0 12 12"
								fill="none"
								aria-hidden="true"
							>
								<path
									d="M3 4.5 6 7.5l3-3"
									stroke="currentColor"
									stroke-width="1.35"
									stroke-linecap="round"
									stroke-linejoin="round"
								/>
							</svg>
						</button>

						<div class="disclosure-body" class:open={optionsOpen}>
							<div class="disclosure-inner">
								<div class="section-content">
									<button
										type="button"
										class="opt-row"
										role="switch"
										aria-checked={ocrActive}
										disabled={loading || migrating}
										onclick={toggleOcr}
									>
										<span class="opt-text">
											<span class="opt-title">{t.fiOptOcrTitle}</span>
											<span class="opt-hint">{t.fiOptOcrHint}</span>
										</span>
										<span class="switch" class:on={ocrActive} aria-hidden="true">
											<span class="knob"></span>
										</span>
									</button>

									<button
										type="button"
										class="opt-row"
										role="switch"
										aria-checked={mediaTextEnabled}
										disabled={loading || migrating}
										onclick={() => (mediaTextEnabled = !mediaTextEnabled)}
									>
										<span class="opt-text">
											<span class="opt-title">{t.fiOptMediaTextTitle}</span>
											<span class="opt-hint">{t.fiOptMediaTextHint}</span>
										</span>
										<span class="switch" class:on={mediaTextEnabled} aria-hidden="true">
											<span class="knob"></span>
										</span>
									</button>

									<button
										type="button"
										class="opt-row"
										role="switch"
										aria-checked={gitignoreActive}
										disabled={loading || migrating}
										onclick={toggleGitignore}
									>
										<span class="opt-text">
											<span class="opt-title">{t.fiOptGitignoreTitle}</span>
											<span class="opt-hint">{t.fiOptGitignoreHint}</span>
										</span>
										<span class="switch" class:on={gitignoreActive} aria-hidden="true">
											<span class="knob"></span>
										</span>
									</button>

									<div class="storage-line">
										<div class="storage-meta">
											<span class="storage-label">{t.fiStorageHeading}</span>
											<span class="storage-path mono" title={result.storage.storage_dir}>
												{middleEllipsis(result.storage.storage_dir, 42)}{#if result.storage.available_disk_bytes !== null}{' · '}<span class:low-disk={isLowDisk}>{t.fiStorageFree(t.formatBytes(result.storage.available_disk_bytes))}</span>{/if}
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
								</div>
							</div>
						</div>
					</div>
				</div>
			{/if}
		</div>

		<!-- Fixed Footer: always accessible regardless of body scroll -->
		<footer class="footer" class:scrolled={scrolledBottom}>
			<button type="button" class="mini-btn cancel-btn" disabled={migrating} onclick={oncancel}>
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
		</footer>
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
		backdrop-filter: blur(10px);
		-webkit-backdrop-filter: blur(10px);
	}

	.card {
		display: flex;
		flex-direction: column;
		width: min(504px, calc(100% - 32px));
		max-height: calc(100% - 32px);
		overflow: hidden;
		text-align: left;
		background: var(--surface-elevated);
		backdrop-filter: var(--surface-backdrop);
		-webkit-backdrop-filter: var(--surface-backdrop);
		border: 1px solid var(--panel-border);
		border-radius: 12px;
		box-shadow: var(--panel-shadow);
		outline: none;
	}

	/* ── Fixed Header ─────────────────────────────────────────────────────── */
	.modal-header {
		flex-shrink: 0;
		display: flex;
		flex-direction: column;
		gap: 12px;
		padding: 18px 22px 14px;
		border-bottom: 1px solid transparent;
		transition: border-color 180ms var(--ease-out);
	}

	.modal-header.scrolled {
		border-bottom-color: var(--divider);
	}

	.head-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
	}

	.title {
		margin: 0;
		font-size: 14.5px;
		font-weight: 600;
		letter-spacing: -0.015em;
		color: var(--fg-primary);
	}

	.close {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 24px;
		height: 24px;
		border: none;
		background: transparent;
		border-radius: 6px;
		color: var(--fg-tertiary);
		cursor: default;
		transition:
			background-color 130ms var(--ease-out),
			color 130ms var(--ease-out),
			transform 90ms var(--ease-spring);
	}

	.close:hover:not(:disabled) {
		color: var(--fg-primary);
		background: var(--row-hover);
	}

	.close:active:not(:disabled) {
		transform: scale(0.92);
	}

	.folder-line {
		display: flex;
		align-items: center;
		gap: 10px;
	}

	.folder-icon {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 30px;
		height: 30px;
		border-radius: 8px;
		background: var(--badge-bg);
		color: var(--accent-strong);
		flex-shrink: 0;
	}

	.folder-meta {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 1px;
	}

	.folder-name {
		font-size: 13px;
		font-weight: 600;
		color: var(--fg-primary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.folder-path {
		font-family: var(--font-mono);
		font-size: 11px;
		color: var(--fg-tertiary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	/* ── Scrollable Body ──────────────────────────────────────────────────── */
	.modal-body {
		flex: 1;
		min-height: 0;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		gap: 13px;
		padding: 6px 22px 16px;
		transition:
			gap 220ms var(--ease-out),
			padding 220ms var(--ease-out);
	}

	.modal-body.warn-options-open {
		gap: 10px;
		padding: 4px 22px 12px;
	}

	.modal-body.compact-warn {
		gap: 8px;
		padding: 4px 22px 12px;
	}

	/* ── Skeleton Loading ─────────────────────────────────────────────────── */
	.skeleton-wrap {
		display: flex;
		flex-direction: column;
		gap: 18px;
		padding: 16px 0 8px;
	}

	.skeleton-metrics {
		display: grid;
		grid-template-columns: repeat(3, minmax(0, 1fr));
		gap: 20px;
	}

	.sk-col {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}

	.sk-bar {
		height: 9px;
		border-radius: 4px;
		background: linear-gradient(
			90deg,
			var(--row-hover) 0%,
			color-mix(in srgb, var(--fg-tertiary) 16%, transparent) 50%,
			var(--row-hover) 100%
		);
		background-size: 200% 100%;
		animation: sk-shimmer 1.2s ease-in-out infinite;
	}

	.sk-bar.lg { height: 22px; border-radius: 6px; }
	.sk-bar.w48 { width: 48%; }
	.sk-bar.w52 { width: 52%; }
	.sk-bar.w60 { width: 60%; }
	.sk-bar.w68 { width: 68%; }
	.sk-bar.w72 { width: 72%; }
	.sk-bar.w76 { width: 76%; }

	@keyframes sk-shimmer {
		0% { background-position: 100% 0; }
		100% { background-position: -100% 0; }
	}

	.scanning-note {
		margin: 0;
		font-size: 11.5px;
		color: var(--fg-tertiary);
	}

	/* ── Callouts ─────────────────────────────────────────────────────────── */
	.callout {
		display: flex;
		align-items: flex-start;
		gap: 9px;
		padding: 11px 13px;
		border-radius: 8px;
		font-size: 11.5px;
		line-height: 1.55;
		color: var(--fg-primary);
		background: var(--input-bg);
	}

	.callout-main {
		display: flex;
		align-items: flex-start;
		gap: 9px;
		width: 100%;
	}

	.callout-text {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 6px;
	}

	.callout-icon {
		flex-shrink: 0;
		margin-top: 2px;
	}

	.callout.warn {
		background: color-mix(in srgb, #d97706 10%, var(--input-bg));
		color: var(--fg-primary);
		transition: padding 220ms var(--ease-out);
	}

	.modal-body.warn-options-open .callout.warn {
		padding: 9px 12px;
	}

	.modal-body.compact-warn .callout.warn {
		padding: 7px 11px;
		font-size: 11px;
		line-height: 1.44;
	}

	.modal-body.compact-warn .callout-text {
		gap: 3px;
	}

	.modal-body.compact-warn .extra-warnings {
		margin: 2px 0 0;
		gap: 2px;
		font-size: 10.5px;
		line-height: 1.38;
	}

	.callout.warn .callout-icon {
		color: #b45309;
	}

	:global(:root[data-theme='smoked-mica']) .callout.warn .callout-icon {
		color: #f59e0b;
	}

	.callout.error {
		background: color-mix(in srgb, #dc2626 9%, var(--input-bg));
	}

	.callout.error .callout-icon {
		color: #dc2626;
	}

	:global(:root[data-theme='smoked-mica']) .callout.error .callout-icon {
		color: #f87171;
	}

	.callout.info {
		background: var(--accent-soft);
	}

	.callout.info .callout-icon {
		color: var(--accent-strong);
	}

	.advisory-line {
		margin: 0;
		text-wrap: pretty;
	}

	.extra-warnings {
		margin: 6px 0 2px;
		padding-left: 16px;
		display: flex;
		flex-direction: column;
		gap: 5px;
		font-size: 11px;
		line-height: 1.5;
		color: var(--fg-secondary);
	}

	.inline-disclosure-btn {
		align-self: flex-start;
		display: inline-flex;
		align-items: center;
		gap: 4px;
		padding: 0;
		border: none;
		background: transparent;
		font: inherit;
		font-size: 11px;
		font-weight: 500;
		color: #92400e;
		cursor: default;
		transition: opacity 120ms ease-out;
	}

	:global(:root[data-theme='smoked-mica']) .inline-disclosure-btn {
		color: #fbbf24;
	}

	.inline-disclosure-btn:hover {
		opacity: 0.78;
	}

	/* ── Hero Metrics Strip (calm, borderless, breathable) ────────────────── */
	.metrics-strip {
		display: grid;
		grid-template-columns: minmax(0, 1fr) 1px minmax(0, 1fr) 1px minmax(0, 1fr);
		align-items: center;
		gap: 16px;
		padding: 10px 4px 8px;
		transition:
			opacity 180ms var(--ease-out),
			padding 220ms var(--ease-out);
	}

	.modal-body.warn-options-open .metrics-strip {
		padding: 6px 4px 5px;
	}

	.modal-body.compact-warn .metrics-strip {
		padding: 3px 4px 3px;
	}

	.metrics-strip.reloading {
		opacity: 0.55;
	}

	.metric {
		display: flex;
		flex-direction: column;
		gap: 3px;
		min-width: 0;
	}

	.metric-label {
		font-size: 11px;
		color: var(--fg-tertiary);
	}

	.metric-value {
		font-size: 20px;
		font-weight: 600;
		letter-spacing: -0.025em;
		line-height: 1.25;
		color: var(--fg-primary);
		white-space: nowrap;
	}

	.metric-prefix {
		font-weight: 400;
		color: var(--fg-tertiary);
		margin-right: 1px;
	}

	.metric-unit {
		margin-left: 3px;
		font-size: 12.5px;
		font-weight: 400;
		letter-spacing: 0;
		color: var(--fg-secondary);
	}

	.metric-sub {
		font-size: 11px;
		color: var(--fg-secondary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.metric-sep {
		width: 1px;
		height: 36px;
		background: var(--divider);
	}

	/* ── Progressive Disclosure Sections ──────────────────────────────────── */
	.disclosure-list {
		display: flex;
		flex-direction: column;
		border-top: 1px solid var(--divider);
	}

	.disclosure-section {
		border-bottom: 1px solid var(--divider);
	}

	.disclosure-section:last-child {
		border-bottom: none;
	}

	.disclosure-trigger {
		display: flex;
		align-items: center;
		gap: 10px;
		width: 100%;
		padding: 12px 2px;
		border: none;
		background: transparent;
		text-align: left;
		cursor: default;
		transition:
			color 130ms var(--ease-out),
			padding 220ms var(--ease-out);
	}

	.modal-body.warn-options-open .disclosure-trigger {
		padding: 10px 2px;
	}

	.modal-body.compact-warn .disclosure-trigger {
		padding: 8px 2px;
	}

	.disclosure-trigger:hover .trigger-label,
	.disclosure-trigger:hover .chev {
		color: var(--fg-primary);
	}

	.trigger-label {
		flex-shrink: 0;
		font-size: 12px;
		font-weight: 500;
		color: var(--fg-secondary);
		transition: color 130ms var(--ease-out);
	}

	.trigger-summary {
		flex: 1;
		min-width: 0;
		font-size: 11px;
		color: var(--fg-tertiary);
		text-align: right;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
		transition: opacity 180ms var(--ease-out);
	}

	.trigger-summary.is-open {
		opacity: 0.78;
	}

	.chev {
		flex-shrink: 0;
		margin-left: auto;
		color: var(--fg-tertiary);
		transition:
			transform 220ms var(--ease-out),
			color 130ms var(--ease-out);
	}

	.trigger-summary + .chev {
		margin-left: 0;
	}

	.chev.open {
		transform: rotate(180deg);
	}

	.section-content {
		display: flex;
		flex-direction: column;
		gap: 12px;
		padding: 2px 2px 14px;
		transition:
			gap 220ms var(--ease-out),
			padding 220ms var(--ease-out);
	}

	.modal-body.warn-options-open .section-content,
	.modal-body.compact-warn .section-content {
		gap: 9px;
		padding: 0 2px 10px;
	}

	.low-disk {
		color: #b45309;
		font-weight: 500;
	}

	:global(:root[data-theme='smoked-mica']) .low-disk {
		color: #f59e0b;
	}

	/* ── Details Breakdown & Stage Timeline ───────────────────────────────── */
	.breakdown-chips {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}

	.bd-chip {
		padding: 3px 9px;
		border-radius: 6px;
		background: var(--badge-bg);
		font-size: 11px;
		color: var(--fg-secondary);
	}

	.detail-note {
		margin: 0;
		font-size: 11px;
		line-height: 1.5;
		color: var(--fg-tertiary);
		text-wrap: pretty;
	}

	.timeline {
		display: flex;
		flex-direction: column;
		gap: 10px;
		padding-top: 2px;
	}

	.stage-row {
		display: flex;
		align-items: stretch;
		gap: 10px;
	}

	.stage-marker {
		position: relative;
		display: flex;
		flex-direction: column;
		align-items: center;
		width: 10px;
		padding-top: 5px;
		flex-shrink: 0;
	}

	.stage-dot {
		position: relative;
		z-index: 1;
		width: 7px;
		height: 7px;
		border-radius: 999px;
		background: var(--divider);
		flex-shrink: 0;
	}

	.stage-dot.active {
		background: var(--accent-caret);
	}

	.stage-stem {
		position: absolute;
		top: 14px;
		bottom: -15px;
		width: 1px;
		background: var(--divider);
	}

	.stage-info {
		flex: 1;
		min-width: 0;
	}

	.stage-title {
		margin: 0;
		font-size: 11.5px;
		font-weight: 500;
		color: var(--fg-primary);
	}

	.stage-desc {
		margin: 1px 0 0;
		font-size: 11px;
		line-height: 1.4;
		color: var(--fg-tertiary);
	}

	.stage-eta {
		flex-shrink: 0;
		font-size: 11px;
		font-weight: 500;
		color: var(--fg-secondary);
		white-space: nowrap;
		padding-top: 1px;
	}

	/* ── Options Switches & Storage Row ───────────────────────────────────── */
	.opt-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 14px;
		width: 100%;
		padding: 3px 0;
		border: none;
		background: transparent;
		text-align: left;
		cursor: default;
		border-radius: 6px;
		transition: opacity 120ms ease-out;
	}

	.opt-row:disabled {
		opacity: 0.55;
	}

	.opt-text {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
	}

	.opt-title {
		font-size: 12px;
		font-weight: 500;
		color: var(--fg-primary);
	}

	.opt-hint {
		font-size: 11px;
		color: var(--fg-tertiary);
		line-height: 1.4;
		text-wrap: pretty;
	}

	.switch {
		position: relative;
		width: 32px;
		height: 18px;
		border-radius: 999px;
		background: var(--divider);
		flex-shrink: 0;
		transition:
			background-color 180ms var(--ease-out),
			box-shadow 150ms var(--ease-out);
	}

	.opt-row:hover:not(:disabled) .switch {
		box-shadow: 0 0 0 3px var(--row-hover);
	}

	.switch.on {
		background: var(--accent-caret);
	}

	.knob {
		position: absolute;
		top: 2px;
		left: 2px;
		width: 14px;
		height: 14px;
		border-radius: 999px;
		background: #fff;
		box-shadow: 0 1px 2px rgba(0, 0, 0, 0.2);
		transition: transform 200ms var(--ease-spring);
	}

	.switch.on .knob {
		transform: translateX(14px);
	}

	.opt-row:active:not(:disabled) .knob {
		transform: scale(0.92);
	}

	.opt-row:active:not(:disabled) .switch.on .knob {
		transform: translateX(14px) scale(0.92);
	}

	.storage-line {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
		padding-top: 10px;
		margin-top: 2px;
		border-top: 1px dashed var(--divider);
	}

	.storage-meta {
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.storage-label {
		font-size: 11px;
		font-weight: 500;
		color: var(--fg-secondary);
	}

	.storage-path {
		font-family: var(--font-mono);
		font-size: 11px;
		color: var(--fg-tertiary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.storage-msg {
		margin: -4px 0 0;
		font-size: 11px;
		color: var(--accent-strong);
	}

	.storage-msg.err {
		color: #dc2626;
	}

	:global(:root[data-theme='smoked-mica']) .storage-msg.err {
		color: #f87171;
	}

	/* ── Fixed Footer ─────────────────────────────────────────────────────── */
	.footer {
		flex-shrink: 0;
		display: flex;
		align-items: center;
		justify-content: flex-end;
		gap: 8px;
		padding: 12px 22px 16px;
		border-top: 1px solid transparent;
		transition: border-color 180ms var(--ease-out);
	}

	.footer.scrolled {
		border-top-color: var(--divider);
	}

	.mini-btn {
		flex-shrink: 0;
		font: inherit;
		font-size: 11.5px;
		font-weight: 500;
		padding: 6px 12px;
		border-radius: 7px;
		border: 1px solid var(--panel-border);
		background: transparent;
		color: var(--fg-secondary);
		cursor: default;
		transition:
			background-color 120ms var(--ease-out),
			border-color 120ms var(--ease-out),
			color 120ms var(--ease-out),
			transform 90ms var(--ease-spring);
	}

	.mini-btn:hover:not(:disabled) {
		background: var(--row-hover);
		color: var(--fg-primary);
	}

	.mini-btn:active:not(:disabled) {
		transform: scale(0.97);
	}

	.cancel-btn {
		border-color: transparent;
	}

	.confirm-btn {
		flex-shrink: 0;
		font: inherit;
		font-size: 12px;
		font-weight: 500;
		padding: 6px 16px;
		border-radius: 7px;
		border: none;
		background: var(--accent-strong);
		color: #ffffff;
		box-shadow: 0 1px 2px rgba(15, 23, 42, 0.14);
		cursor: default;
		transition:
			filter 130ms var(--ease-out),
			transform 90ms var(--ease-spring),
			opacity 130ms var(--ease-out);
	}

	:global(:root[data-theme='smoked-mica']) .confirm-btn {
		color: #09131f;
		font-weight: 600;
	}

	.confirm-btn:hover:not(:disabled) {
		filter: brightness(1.06);
	}

	.confirm-btn:active:not(:disabled) {
		transform: scale(0.97);
	}

	.mini-btn:disabled,
	.confirm-btn:disabled,
	.close:disabled {
		opacity: 0.42;
	}

	.mono {
		font-variant-numeric: tabular-nums;
	}
</style>
