<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { animate, stagger } from 'motion';
	import type { SearchHit } from '../types';
	import { buildRootLabels } from '../rootDisplay';
	import { scrollFade } from '../scrollFade';
	import ResultRow from './ResultRow.svelte';
	import { t } from '../i18n';

	let {
		hits,
		selectedIndex,
		roots = [],
		onhover,
		onselect,
		oncontextmenu
	}: {
		hits: SearchHit[];
		selectedIndex: number;
		roots?: string[];
		onhover: (i: number) => void;
		onselect: (i: number) => void;
		oncontextmenu: (i: number) => void;
	} = $props();

	let labeledRoots = $derived(buildRootLabels(roots));

	let listEl: HTMLDivElement | undefined = $state();
	let gliderTop = $state(0);
	let gliderHeight = $state(0);
	let gliderVisible = $state(false);
	let gliderAnimated = $state(false);

	function measureGlider(animateGlide: boolean) {
		if (!listEl || hits.length === 0 || selectedIndex < 0 || selectedIndex >= hits.length) {
			gliderVisible = false;
			return;
		}
		const target = listEl.querySelector<HTMLElement>(`[data-idx="${selectedIndex}"]`);
		if (!target) {
			gliderVisible = false;
			return;
		}
		gliderAnimated = animateGlide && gliderVisible;
		gliderTop = target.offsetTop;
		gliderHeight = target.offsetHeight;
		gliderVisible = true;
	}

	// 选中项变化时：滚入可视区并驱动 GPU transform 选中胶囊平滑跟手移动。
	$effect(() => {
		const idx = selectedIndex;
		if (!listEl || idx < 0) return;
		const row = listEl.querySelector<HTMLElement>(`[data-idx="${idx}"]`);
		row?.scrollIntoView({ block: 'nearest' });
		measureGlider(true);
	});

	// 新一批结果上屏时：重置滑块位置（不从旧批次位置飞越）并对前 10 行做克制错峰浮现。
	let lastRevealKey = '';
	$effect(() => {
		const key = hits.map((h) => h.path).join('|');
		if (key === lastRevealKey || !listEl) return;
		lastRevealKey = key;
		tick().then(() => {
			measureGlider(false);
			if (!listEl) return;
			const rows = Array.from(listEl.querySelectorAll<HTMLElement>('.row')).slice(0, 10);
			if (rows.length === 0) return;
			animate(
				rows,
				{ opacity: [0, 1], y: [5, 0] },
				{ type: 'spring', bounce: 0.14, duration: 0.12, delay: stagger(0.011) }
			);
		});
	});

	onMount(() => {
		if (!listEl) return;
		const ro = new ResizeObserver(() => measureGlider(false));
		ro.observe(listEl);
		return () => ro.disconnect();
	});
</script>

<div
	class="list"
	bind:this={listEl}
	role="listbox"
	aria-label={t.resultListLabel}
	use:scrollFade={{ topSize: 16, bottomSize: 28, key: hits.length }}
>
	{#if gliderVisible}
		<div
			class="selection-glider"
			class:animated={gliderAnimated}
			style="transform: translate3d(0, {gliderTop}px, 0); height: {gliderHeight}px;"
			aria-hidden="true"
		></div>
	{/if}
	{#each hits as hit, i (hit.path)}
		<div class="row-slot" data-idx={i}>
			<ResultRow
				{hit}
				selected={i === selectedIndex}
				{labeledRoots}
				onhover={() => onhover(i)}
				onselect={() => onselect(i)}
				oncontextmenu={() => oncontextmenu(i)}
			/>
		</div>
	{/each}
</div>

<style>
	.list {
		position: relative;
		flex: 1;
		min-height: 0;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		gap: 2px;
		padding: 6px 8px 8px;
	}

	.row-slot {
		position: relative;
		z-index: 1;
	}

	.selection-glider {
		position: absolute;
		top: 0;
		left: 8px;
		right: 8px;
		z-index: 0;
		border-radius: var(--radius-row);
		background: var(--row-sel-bg);
		border: 1px solid var(--row-sel-border);
		box-shadow: var(--row-sel-shadow);
		pointer-events: none;
		will-change: transform, height;
	}

	.selection-glider.animated {
		transition:
			transform 175ms var(--ease-out),
			height 175ms var(--ease-out);
	}

	.selection-glider::before {
		content: '';
		position: absolute;
		left: 0;
		top: 9px;
		bottom: 9px;
		width: 2.5px;
		border-radius: 99px;
		background: var(--row-sel-bar);
	}
</style>
