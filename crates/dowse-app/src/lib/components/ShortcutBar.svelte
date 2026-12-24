<script lang="ts">
	import { t } from '../i18n';

	let {
		hasSelection,
		pressedAction = null
	}: {
		hasSelection: boolean;
		pressedAction?: 'copy' | 'reveal' | 'open' | null;
	} = $props();
</script>

<div class="bar">
	<span class="brand" aria-hidden="true">
		<svg class="brand-mark" width="14" height="14" viewBox="0 0 18 18" fill="none">
			<circle cx="7" cy="6.4" r="5" fill="var(--accent-strong)" opacity="0.92" />
			<circle cx="11" cy="11.6" r="5" fill="var(--accent-strong)" opacity="0.68" />
		</svg>
		<span class="brand-name">dowse</span>
	</span>

	<span class="spacer"></span>

	<span class="hint dim"><kbd>Esc</kbd> {t.scHide}</span>
	<span class="hint" class:dim={!hasSelection} class:active={pressedAction === 'copy'}>
		<kbd class:is-pressed={pressedAction === 'copy'}>Ctrl</kbd><kbd
			class:is-pressed={pressedAction === 'copy'}>C</kbd
		>
		{t.scCopyPath}
	</span>
	<span class="hint" class:dim={!hasSelection} class:active={pressedAction === 'reveal'}>
		<kbd class:is-pressed={pressedAction === 'reveal'}>Ctrl</kbd><kbd
			class:is-pressed={pressedAction === 'reveal'}>↵</kbd
		>
		{t.scReveal}
	</span>

	<span class="divider-h" aria-hidden="true"></span>

	<span class="hint primary" class:dim={!hasSelection} class:active={pressedAction === 'open'}>
		<kbd class:is-pressed={pressedAction === 'open'}>↵</kbd>
		{t.scOpen}
	</span>
</div>

<style>
	.bar {
		display: flex;
		align-items: center;
		gap: 16px;
		padding: 0 16px;
		height: 44px;
		background: var(--footer-bg);
		border-top: 1px solid var(--search-border, var(--divider));
		font-size: 11px;
		color: var(--fg-secondary);
		flex-shrink: 0;
		white-space: nowrap;
		overflow: hidden;
	}

	.brand {
		display: inline-flex;
		align-items: center;
		gap: 8px;
		flex-shrink: 0;
		opacity: 0.9;
		transition: opacity 160ms var(--ease-out);
	}

	.brand:hover {
		opacity: 1;
	}

	.brand-mark {
		flex-shrink: 0;
	}

	.brand-mark circle {
		transition: transform 280ms var(--ease-spring-pop);
		transform-origin: center;
	}

	.brand:hover .brand-mark circle:first-child {
		transform: translate(0.7px, 0.5px);
	}

	.brand:hover .brand-mark circle:last-child {
		transform: translate(-0.7px, -0.5px);
	}

	.brand-name {
		font-size: 11.5px;
		font-weight: 600;
		letter-spacing: -0.01em;
		color: var(--fg-secondary);
	}

	.hint {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		flex-shrink: 0;
		transition:
			opacity 0.15s ease,
			color 0.12s ease;
	}

	.hint.dim {
		opacity: 0.52;
	}

	.hint.active {
		color: var(--accent-strong);
	}

	.hint.primary {
		font-weight: 500;
		color: var(--fg-primary);
	}

	.spacer {
		flex: 1;
	}

	.divider-h {
		width: 1px;
		height: 14px;
		background: var(--divider);
		flex-shrink: 0;
	}

	@media (max-width: 560px) {
		.bar {
			gap: 10px;
			padding: 0 12px;
		}
	}

	@media (max-width: 480px) {
		.brand,
		.hint.dim {
			display: none;
		}
	}
</style>
