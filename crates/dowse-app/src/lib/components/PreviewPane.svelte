<script lang="ts">
	import { fade } from 'svelte/transition';
	import { convertFileSrc } from '@tauri-apps/api/core';
	import type { PreviewWindow, SearchHit, TextSegment } from '../types';
	import { colorizeCodeSegments } from '../codeHighlight';
	import { extOf, kindOf } from '../fileKind';
	import { middleEllipsis } from '../pathTruncate';
	import { scrollFade } from '../scrollFade';
	import ImageViewer from './ImageViewer.svelte';
	import FileIcon from './FileIcon.svelte';
	import Segments from './Segments.svelte';
	import { t } from '../i18n';

	let {
		hit,
		segments,
		windows = [],
		activeWindowIdx = 0,
		lineEditor = null,
		loading,
		ocrRunning = false,
		onselectwindow,
		onopenatline
	}: {
		hit: SearchHit | null;
		segments: TextSegment[] | null;
		windows?: PreviewWindow[];
		activeWindowIdx?: number;
		lineEditor?: string | null;
		loading: boolean;
		ocrRunning?: boolean;
		onselectwindow?: (index: number) => void;
		onopenatline?: (path: string, line: number) => void;
	} = $props();

	let isCode = $derived(hit !== null && kindOf(hit.path) === 'code');
	let isImage = $derived(hit !== null && kindOf(hit.path) === 'image');
	let fileExt = $derived(hit ? extOf(hit.path) : '');

	let clampedIdx = $derived(
		windows.length > 0 ? Math.min(Math.max(0, activeWindowIdx), windows.length - 1) : 0
	);
	let currentWindow = $derived(windows.length > 0 ? (windows[clampedIdx] ?? null) : null);
	let activeSegments = $derived(currentWindow ? currentWindow.segments : segments);
	let ocrHasMatch = $derived(Boolean(activeSegments?.some((s) => s.highlighted)));
	let renderedSegments = $derived(
		isCode && activeSegments ? colorizeCodeSegments(activeSegments, fileExt) : activeSegments
	);

	let activePage = $derived(currentWindow?.page ?? null);
	let activeLine = $derived(currentWindow?.line ?? null);
	let windowCount = $derived(windows.length);
	let showToolbar = $derived(
		!isImage && !loading && (activePage !== null || activeLine !== null || windowCount > 1)
	);

	let imageSrc = $derived(hit && isImage ? convertFileSrc(hit.path) : null);
	let viewer = $state<{ src: string; name: string } | null>(null);
	let failedSrc = $state<string | null>(null);
	let bodyEl = $state<HTMLDivElement | undefined>();

	$effect(() => {
		void hit?.path;
		void clampedIdx;
		if (bodyEl) bodyEl.scrollTop = 0;
	});

	function stepPrev() {
		if (windowCount <= 1) return;
		onselectwindow?.((clampedIdx - 1 + windowCount) % windowCount);
	}

	function stepNext() {
		if (windowCount <= 1) return;
		onselectwindow?.((clampedIdx + 1) % windowCount);
	}
</script>

<div class="preview">
	{#if !hit}
		<p class="hint">{t.previewSelectHint}</p>
	{:else}
		<div class="header">
			<FileIcon path={hit.path} />
			<span class="name"><Segments segments={hit.name_segments} /></span>
		</div>
		<div class="meta-block">
			<div class="path" title={hit.display_path}>{middleEllipsis(hit.display_path)}</div>
			{#if showToolbar}
				<div class="preview-toolbar">
					{#if activePage !== null}
						<span class="loc-badge">{t.previewPageBadge(activePage)}</span>
					{:else if activeLine !== null}
						{#if lineEditor}
							<button
								type="button"
								class="loc-badge loc-jump"
								aria-label={t.previewOpenAtLineHint(lineEditor, activeLine)}
								onmousedown={(e) => e.preventDefault()}
								onclick={() => hit && onopenatline?.(hit.path, activeLine)}
							>
								<span>{t.previewLineJumpBadge(activeLine, lineEditor)}</span>
								<span class="tooltip tooltip-left" aria-hidden="true">
									{t.previewOpenAtLineHint(lineEditor, activeLine)}
								</span>
							</button>
						{:else}
							<span class="loc-badge">{t.previewLineBadge(activeLine)}</span>
						{/if}
					{/if}

					{#if windowCount > 1}
						<div
							class="match-stepper"
							role="group"
							aria-label={t.previewMatchNavLabel(clampedIdx + 1, windowCount)}
						>
							<button
								type="button"
								class="step-btn"
								aria-label={t.previewPrevMatch}
								onmousedown={(e) => e.preventDefault()}
								onclick={stepPrev}
							>
								<svg viewBox="0 0 12 12" aria-hidden="true">
									<path d="M7.5 2.5 4 6l3.5 3.5" />
								</svg>
								<span class="tooltip tooltip-right" aria-hidden="true">
									{t.previewPrevMatchHint}
								</span>
							</button>
							<span class="step-count" aria-live="polite">{clampedIdx + 1} / {windowCount}</span>
							<button
								type="button"
								class="step-btn"
								aria-label={t.previewNextMatch}
								onmousedown={(e) => e.preventDefault()}
								onclick={stepNext}
							>
								<svg viewBox="0 0 12 12" aria-hidden="true">
									<path d="M4.5 2.5 8 6l-3.5 3.5" />
								</svg>
								<span class="tooltip tooltip-right" aria-hidden="true">
									{t.previewNextMatchHint}
								</span>
							</button>
						</div>
					{/if}
				</div>
			{/if}
		</div>
		<div
			class="body"
			class:image-body={isImage}
			bind:this={bodyEl}
			use:scrollFade={{ topSize: 16, bottomSize: 28, key: `${hit.path}:${clampedIdx}:${isImage}` }}
		>
			{#if isImage}
				{#if imageSrc}
					<button
						class="image-preview"
						disabled={failedSrc === imageSrc}
						aria-label={t.imageEnlarge}
						onclick={() => {
							if (imageSrc && hit) viewer = { src: imageSrc, name: hit.name };
						}}
					>
						{#if failedSrc === imageSrc}
							<span>{t.imageLoadFailed}</span>
						{:else}
							<img src={imageSrc} alt={hit.name} onerror={() => (failedSrc = imageSrc)} />
						{/if}
						<span class="enlarge">{t.imageEnlarge}</span>
					</button>
				{/if}
				<details class="ocr-details">
					<summary>
						<svg class="ocr-chev" width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
							<path
								d="M3.5 2.5 6.2 5l-2.7 2.5"
								stroke="currentColor"
								stroke-width="1.35"
								stroke-linecap="round"
								stroke-linejoin="round"
							/>
						</svg>
						<span>{t.ocrCaption}</span>
						{#if ocrHasMatch}
							<span class="ocr-match-badge">{t.ocrMatchedBadge}</span>
						{/if}
					</summary>
					<div class="ocr-text-wrap" use:scrollFade={{ topSize: 10, bottomSize: 18, key: activeSegments?.length ?? 0 }}>
						{#if loading}
							<p class="hint">{t.ocrLoading}</p>
						{:else if activeSegments && activeSegments.length > 0}
							<p class="context ocr-text"><Segments segments={activeSegments} /></p>
						{:else}
							<p class="hint">{ocrRunning ? t.ocrEmptyQueued : t.ocrEmpty}</p>
						{/if}
					</div>
				</details>
			{:else if loading}
				<div class="skeleton" aria-label={t.previewLoading}>
					<span class="sk-line w85"></span>
					<span class="sk-line w68"></span>
					<span class="sk-line w92"></span>
					<span class="sk-line w54"></span>
				</div>
			{:else if renderedSegments && renderedSegments.length > 0}
				{#key `${hit.path}:${clampedIdx}`}
					<p class="context" class:mono={isCode} in:fade={{ duration: 75 }}>
						<Segments segments={renderedSegments} />
					</p>
				{/key}
			{:else}
				<p class="hint">{t.previewEmpty}</p>
			{/if}
		</div>
	{/if}
</div>

{#if viewer}
	<ImageViewer src={viewer.src} name={viewer.name} onclose={() => (viewer = null)} />
{/if}

<style>
	.preview {
		height: 100%;
		display: flex;
		flex-direction: column;
		padding: 18px 20px;
		gap: 8px;
		overflow: hidden;
	}

	.header {
		display: flex;
		align-items: center;
		gap: 8px;
	}

	.name {
		font-size: 13.5px;
		font-weight: 600;
		letter-spacing: -0.01em;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.meta-block {
		position: relative;
		z-index: 10;
		display: flex;
		flex-direction: column;
		gap: 7px;
		padding-bottom: 9px;
		border-bottom: 1px solid var(--divider);
		flex-shrink: 0;
	}

	.path {
		font-family: var(--font-mono);
		font-size: 11px;
		color: var(--fg-tertiary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.preview-toolbar {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		min-height: 22px;
	}

	.loc-badge {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		height: 22px;
		padding: 0 8px;
		font-family: var(--font-ui);
		font-size: 11px;
		font-weight: 500;
		font-variant-numeric: tabular-nums;
		color: var(--fg-secondary);
		background: var(--badge-bg);
		border: 1px solid var(--badge-border);
		border-radius: var(--radius-chip);
		white-space: nowrap;
	}

	.loc-jump {
		position: relative;
		cursor: pointer;
		color: var(--fg-primary);
		background: var(--shortcut-chip-bg);
		border-color: var(--kbd-border);
		box-shadow: var(--kbd-shadow);
		transition:
			color 110ms ease-out,
			border-color 110ms ease-out,
			background 110ms ease-out,
			transform 85ms var(--ease-spring),
			box-shadow 85ms var(--ease-spring);
	}

	.loc-jump:hover {
		color: var(--accent-strong);
		border-color: var(--accent-border);
	}

	.loc-jump:active {
		transform: translateY(1px);
		box-shadow: inset 0 1px 1px rgba(0, 0, 0, 0.1);
	}

	.loc-jump:focus-visible {
		outline: 1px solid var(--accent-border);
		outline-offset: 1px;
	}

	.match-stepper {
		margin-left: auto;
		display: inline-flex;
		align-items: center;
		height: 22px;
		padding: 0 2px;
		background: var(--shortcut-chip-bg);
		border: 1px solid var(--kbd-border);
		border-radius: var(--radius-chip);
		box-shadow: var(--kbd-shadow);
		flex-shrink: 0;
	}

	.step-btn {
		position: relative;
		display: grid;
		place-items: center;
		width: 19px;
		height: 18px;
		padding: 0;
		border: 0;
		border-radius: 3px;
		background: transparent;
		color: var(--fg-secondary);
		cursor: pointer;
		transition:
			background 90ms ease-out,
			color 90ms ease-out;
	}

	.step-btn:hover {
		background: var(--row-hover);
		color: var(--fg-primary);
	}

	.step-btn:active {
		color: var(--accent-strong);
	}

	.step-btn:focus-visible {
		outline: 1px solid var(--accent-border);
		outline-offset: -1px;
	}

	.tooltip {
		position: absolute;
		top: calc(100% + 7px);
		z-index: 40;
		padding: 5px 8px;
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
		background: var(--surface-elevated);
		backdrop-filter: var(--surface-backdrop);
		-webkit-backdrop-filter: var(--surface-backdrop);
		box-shadow: var(--panel-shadow);
		color: var(--fg-secondary);
		font-family: var(--font-ui);
		font-size: 11px;
		font-weight: 500;
		line-height: 1;
		white-space: nowrap;
		opacity: 0;
		transform: translateY(-2px);
		pointer-events: none;
		transition:
			opacity 0.12s ease-out,
			transform 0.12s ease-out;
	}

	.tooltip-left {
		left: 0;
	}

	.tooltip-right {
		right: 0;
	}

	.loc-jump:hover .tooltip,
	.loc-jump:focus-visible .tooltip,
	.step-btn:hover .tooltip,
	.step-btn:focus-visible .tooltip {
		opacity: 1;
		transform: translateY(0);
	}

	.step-btn svg {
		width: 11px;
		height: 11px;
		fill: none;
		stroke: currentColor;
		stroke-width: 1.5;
		stroke-linecap: round;
		stroke-linejoin: round;
	}

	.step-count {
		min-width: 38px;
		padding: 0 4px;
		text-align: center;
		font-size: 10.5px;
		font-weight: 500;
		font-variant-numeric: tabular-nums;
		color: var(--fg-secondary);
	}

	.body {
		flex: 1;
		min-height: 0;
		overflow-y: auto;
	}

	.context {
		margin: 0;
		font-size: 12.5px;
		line-height: 1.95;
		color: var(--fg-secondary);
		white-space: pre-wrap;
		word-break: break-word;
	}

	.context.mono {
		font-family: var(--font-mono);
		font-size: 12px;
		line-height: 1.82;
		color: color-mix(in srgb, var(--fg-primary) 88%, var(--fg-secondary));
	}

	.skeleton {
		display: flex;
		flex-direction: column;
		gap: 10px;
		padding-top: 6px;
	}

	.sk-line {
		display: block;
		height: 10px;
		border-radius: 4px;
		background: linear-gradient(
			90deg,
			var(--row-hover) 0%,
			color-mix(in srgb, var(--fg-tertiary) 16%, transparent) 50%,
			var(--row-hover) 100%
		);
		background-size: 200% 100%;
		animation: sk-shimmer 1.1s ease-in-out infinite;
	}

	.sk-line.w85 { width: 85%; }
	.sk-line.w68 { width: 68%; }
	.sk-line.w92 { width: 92%; }
	.sk-line.w54 { width: 54%; }

	@keyframes sk-shimmer {
		0% { background-position: 100% 0; }
		100% { background-position: -100% 0; }
	}

	.image-body {
		display: flex;
		flex-direction: column;
		gap: 10px;
		overflow: hidden;
	}

	.image-preview {
		position: relative;
		flex: 1;
		min-height: 60px;
		width: 100%;
		padding: 0;
		border: 1px solid var(--divider);
		border-radius: 7px;
		background: var(--row-hover);
		color: var(--fg-secondary);
		cursor: zoom-in;
		overflow: hidden;
		transition: border-color 130ms ease-out;
	}

	.image-preview:hover:not(:disabled) {
		border-color: var(--accent-border);
	}

	.image-preview img {
		display: block;
		width: 100%;
		height: 100%;
		object-fit: contain;
	}

	.image-preview:disabled {
		cursor: default;
	}

	.enlarge {
		position: absolute;
		right: 8px;
		bottom: 8px;
		background: var(--surface-elevated);
		backdrop-filter: var(--surface-backdrop);
		-webkit-backdrop-filter: var(--surface-backdrop);
		border: 1px solid var(--panel-border);
		box-shadow: var(--panel-shadow);
		border-radius: 6px;
		padding: 4px 9px;
		font-size: 11px;
		font-weight: 500;
		color: var(--fg-secondary);
		transition:
			color 120ms ease-out,
			transform 120ms var(--ease-spring);
	}

	.image-preview:hover:not(:disabled) .enlarge {
		color: var(--fg-primary);
		transform: translateY(-1px);
	}

	.ocr-details {
		flex: none;
		max-height: 45%;
		overflow-y: auto;
	}

	summary {
		list-style: none;
		display: inline-flex;
		align-items: center;
		gap: 5px;
		cursor: pointer;
		color: var(--fg-secondary);
		font-size: 11px;
		font-weight: 500;
		padding: 4px 0;
		transition: color 120ms ease-out;
	}

	summary::-webkit-details-marker {
		display: none;
	}

	summary:hover {
		color: var(--fg-primary);
	}

	.ocr-chev {
		flex-shrink: 0;
		opacity: 0.78;
		transition: transform 210ms var(--ease-out);
	}

	.ocr-details[open] .ocr-chev {
		transform: rotate(90deg);
	}

	.ocr-text-wrap {
		max-height: 200px;
		overflow-y: auto;
		padding-top: 2px;
	}

	.ocr-text {
		color: var(--fg-primary);
	}

	.hint {
		margin: 0;
		font-size: 12.5px;
		color: var(--fg-tertiary);
	}

	.ocr-match-badge {
		padding: 1px 6px;
		border-radius: 999px;
		background: var(--accent-soft);
		border: 1px solid var(--accent-border);
		color: var(--accent-strong);
		font-size: 10px;
		font-weight: 500;
	}
</style>
