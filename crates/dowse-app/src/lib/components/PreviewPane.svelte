<script lang="ts">
	import { fade } from 'svelte/transition';
	import { convertFileSrc } from '@tauri-apps/api/core';
	import type { SearchHit, TextSegment } from '../types';
	import { kindOf } from '../fileKind';
	import { middleEllipsis } from '../pathTruncate';
	import ImageViewer from './ImageViewer.svelte';
	import FileIcon from './FileIcon.svelte';
	import Segments from './Segments.svelte';
	import { t } from '../i18n';

	let {
		hit,
		segments,
		loading
	}: {
		hit: SearchHit | null;
		segments: TextSegment[] | null;
		loading: boolean;
	} = $props();

	let isCode = $derived(hit !== null && kindOf(hit.path) === 'code');
	let isImage = $derived(hit !== null && kindOf(hit.path) === 'image');

	let imageSrc = $derived(hit && isImage ? convertFileSrc(hit.path) : null);
	let viewer = $state<{ src: string; name: string } | null>(null);
	let failedSrc = $state<string | null>(null);
</script>

<div class="preview">
	{#if !hit}
		<p class="hint">{t.previewSelectHint}</p>
	{:else}
		<div class="header">
			<FileIcon path={hit.path} />
			<span class="name"><Segments segments={hit.name_segments} /></span>
		</div>
		<div class="path">{middleEllipsis(hit.display_path)}</div>
		<div class="body" class:image-body={isImage}>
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
					</summary>
					<div class="ocr-text-wrap">
						{#if loading}
							<p class="hint">{t.ocrLoading}</p>
						{:else if segments && segments.length > 0}
							<p class="context ocr-text"><Segments {segments} /></p>
						{:else}
							<p class="hint">{t.ocrEmpty}</p>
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
			{:else if segments && segments.length > 0}
				{#key hit.path}
					<p class="context" class:mono={isCode} in:fade={{ duration: 85 }}>
						<Segments {segments} />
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

	.path {
		font-family: var(--font-mono);
		font-size: 11px;
		color: var(--fg-tertiary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
		padding-bottom: 9px;
		border-bottom: 1px solid var(--divider);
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
		transition: transform 150ms var(--ease-spring);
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
</style>
