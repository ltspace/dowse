<script lang="ts">
	// 幽灵态下拉：默认收隐，悬停微亮；打开时从右上角做锚点微缩放展开 + 箭头翻转，
	// 键盘焦点全程留在主搜索框中不打断输入。
	import { fade } from 'svelte/transition';
	import { menuPop } from '../transitions';

	let {
		idleLabel,
		options,
		value,
		defaultValue,
		open,
		activeIndex = $bindable(0),
		onselect,
		ontoggle
	}: {
		idleLabel: string;
		options: readonly { value: string; label: string }[];
		value: string;
		defaultValue: string;
		open: boolean;
		activeIndex?: number;
		onselect: (value: string) => void;
		ontoggle: () => void;
	} = $props();

	let isDefault = $derived(value === defaultValue);
	let selectedLabel = $derived(options.find((o) => o.value === value)?.label ?? idleLabel);
</script>

<div class="dropdown">
	<button
		type="button"
		class="trigger"
		class:marked={!isDefault}
		class:open
		aria-haspopup="listbox"
		aria-expanded={open}
		onclick={ontoggle}
	>
		<span class="trigger-text">{isDefault ? idleLabel : selectedLabel}</span>
		<svg class="chevron" width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
			<path
				d="M2.5 3.8 5 6.3l2.5-2.5"
				stroke="currentColor"
				stroke-width="1.35"
				fill="none"
				stroke-linecap="round"
				stroke-linejoin="round"
			/>
		</svg>
	</button>
	{#if open}
		<div
			class="menu"
			role="listbox"
			in:menuPop={{ duration: 185, y: -4, start: 0.955 }}
			out:fade={{ duration: 95 }}
		>
			{#each options as opt, i (opt.value)}
				<button
					type="button"
					class="item"
					class:current={opt.value === value}
					class:hovered={i === activeIndex}
					role="option"
					aria-selected={opt.value === value}
					onmouseenter={() => (activeIndex = i)}
					onclick={() => onselect(opt.value)}
				>
					<span>{opt.label}</span>
					{#if opt.value === value}
						<svg class="check" width="11" height="11" viewBox="0 0 12 12" fill="none" aria-hidden="true">
							<path
								d="M2.4 6.3 4.9 8.8 9.7 3.6"
								stroke="currentColor"
								stroke-width="1.5"
								stroke-linecap="round"
								stroke-linejoin="round"
							/>
						</svg>
					{/if}
				</button>
			{/each}
		</div>
	{/if}
</div>

<style>
	.dropdown {
		position: relative;
	}

	.trigger {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		border: none;
		background: transparent;
		padding: 4px 7px;
		border-radius: var(--radius-chip);
		font: inherit;
		font-size: 12px;
		color: var(--fg-tertiary);
		cursor: default;
		transition:
			color 0.12s ease-out,
			background-color 0.12s ease-out,
			transform 0.08s ease-out;
	}

	.trigger:hover,
	.trigger.open {
		color: var(--fg-secondary);
		background: var(--row-hover);
	}

	.trigger:active {
		transform: scale(0.96);
	}

	.trigger.marked {
		color: var(--accent-strong);
		font-weight: 500;
	}

	.trigger-text {
		white-space: nowrap;
	}

	.chevron {
		flex-shrink: 0;
		opacity: 0.78;
		transition: transform 200ms var(--ease-out);
	}

	.trigger.open .chevron {
		transform: rotate(180deg);
	}

	.menu {
		position: absolute;
		top: calc(100% + 6px);
		right: 0;
		z-index: 30;
		min-width: 124px;
		padding: 4px;
		display: flex;
		flex-direction: column;
		gap: 1px;
		transform-origin: top right;
		background: var(--surface-elevated);
		backdrop-filter: var(--surface-backdrop);
		-webkit-backdrop-filter: var(--surface-backdrop);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-row);
		box-shadow: var(--panel-shadow);
	}

	.item {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
		border: none;
		background: transparent;
		text-align: left;
		font: inherit;
		font-size: 12.5px;
		padding: 6px 9px;
		border-radius: 6px;
		color: var(--fg-primary);
		cursor: default;
		white-space: nowrap;
		transition:
			background-color 90ms ease-out,
			color 90ms ease-out;
	}

	.item.hovered {
		background: var(--row-hover);
	}

	.item.current {
		color: var(--accent-strong);
		font-weight: 500;
	}

	.check {
		flex-shrink: 0;
		color: var(--accent-strong);
	}
</style>
