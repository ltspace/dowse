<script lang="ts">
	// 最大化 / 还原窗口按钮：与 PinButton / SettingsButton 同属 24px 幽灵图标按钮家族，
	// 面向需要看清整张长截图或大屏对照预览的用户（Issue #64）。
	import { t } from '../i18n';

	let { maximized, onclick }: { maximized: boolean; onclick: () => void } = $props();
	let label = $derived(maximized ? `${t.windowRestore} · F11` : `${t.windowMaximize} · F11`);
</script>

<button
	type="button"
	class="maximize"
	class:maximized
	aria-label={label}
	aria-pressed={maximized}
	{onclick}
>
	<svg class="icon" width="14" height="14" viewBox="0 0 20 20" fill="none" aria-hidden="true">
		{#if maximized}
			<rect
				x="3.2"
				y="6.2"
				width="10.4"
				height="10.4"
				rx="1.6"
				stroke="currentColor"
				stroke-width="1.45"
			/>
			<path
				d="M6.8 6.2V4.8c0-.9.7-1.6 1.6-1.6h6.8c.9 0 1.6.7 1.6 1.6v6.8c0 .9-.7 1.6-1.6 1.6h-1.6"
				stroke="currentColor"
				stroke-width="1.45"
				stroke-linecap="round"
			/>
		{:else}
			<rect
				x="3.4"
				y="3.4"
				width="13.2"
				height="13.2"
				rx="1.8"
				stroke="currentColor"
				stroke-width="1.45"
			/>
		{/if}
	</svg>
	<span class="tooltip" aria-hidden="true">{label}</span>
</button>

<style>
	.maximize {
		position: relative;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		width: 24px;
		height: 24px;
		border: none;
		background: transparent;
		border-radius: var(--radius-chip);
		color: var(--fg-tertiary);
		cursor: default;
		transition:
			color 0.12s ease-out,
			background-color 0.12s ease-out,
			transform 0.08s ease-out;
	}

	.maximize:active {
		transform: scale(0.92);
	}

	.maximize:hover,
	.maximize:focus-visible {
		color: var(--fg-secondary);
		background: var(--row-hover);
	}

	.maximize:focus-visible {
		outline: 1px solid var(--accent-border);
		outline-offset: 1px;
	}

	.maximize.maximized {
		color: var(--accent-strong);
	}

	.tooltip {
		position: absolute;
		top: calc(100% + 7px);
		right: 0;
		z-index: 40;
		padding: 5px 8px;
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
		background: var(--surface-elevated);
		backdrop-filter: var(--surface-backdrop);
		-webkit-backdrop-filter: var(--surface-backdrop);
		box-shadow: var(--panel-shadow);
		color: var(--fg-secondary);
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

	.maximize:hover .tooltip,
	.maximize:focus-visible .tooltip {
		opacity: 1;
		transform: translateY(0);
	}
</style>
