<script lang="ts">
	import type { SearchHit } from '../types';
	import { extOf } from '../fileKind';
	import { matchRootForDisplayPath, type LabeledRoot } from '../rootDisplay';
	import FileIcon from './FileIcon.svelte';
	import Segments from './Segments.svelte';

	let {
		hit,
		selected,
		labeledRoots = [],
		onhover,
		onselect,
		oncontextmenu
	}: {
		hit: SearchHit;
		selected: boolean;
		labeledRoots?: readonly LabeledRoot[];
		onhover: () => void;
		onselect: () => void;
		oncontextmenu: () => void;
	} = $props();

	// 右键先把这一行选中（跟资源管理器的习惯一致），再交给父组件弹原生菜单——
	// 菜单本身是 Win32 原生绘制的（见 Rust 侧 context_menu.rs），这里只负责触发。
	function handleContextMenu(e: MouseEvent) {
		e.preventDefault();
		onhover();
		oncontextmenu();
	}

	// 目录部分给路径行用：文件名已经单独占一行了，路径行只需要目录。
	// 用 display_path（已剥掉 \\?\ 前缀）而不是 path——这一行是纯展示，
	// path 留给 FileIcon/打开/定位这些真正做文件操作的地方用。
	let dirOf = $derived.by(() => {
		const p = hit.display_path;
		const slash = Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\'));
		return slash >= 0 ? p.slice(0, slash + 1) : p;
	});
	let rootMatch = $derived(
		labeledRoots.length > 1 ? matchRootForDisplayPath(hit.display_path, labeledRoots) : null
	);

	// 行右侧的类型提示——Raycast 每行右边都挂一个与图标同层级的分类小字；
	// 这里用扩展名（没有就不渲染，不留空占位）。
	let typeLabel = $derived(extOf(hit.path).toUpperCase());
</script>

<button
	type="button"
	class="row"
	class:selected
	onmouseenter={onhover}
	onclick={onselect}
	ondblclick={onselect}
	oncontextmenu={handleContextMenu}
>
	<span class="row-icon"><FileIcon path={hit.path} /></span>
	<span class="row-text">
		<span class="row-name"><Segments segments={hit.name_segments} /></span>
		{#if rootMatch}
			<span class="row-path has-root" title={hit.display_path}>
				<span class="row-root">{rootMatch.rootLabel}</span>
				{#if rootMatch.relativeDir}
					<span class="row-rel">{rootMatch.relativeDir}</span>
				{/if}
			</span>
		{:else}
			<span class="row-path" title={hit.display_path}>{dirOf}</span>
		{/if}
		{#if hit.snippet_segments.length > 0}
			<span class="row-snippet"><Segments segments={hit.snippet_segments} /></span>
		{/if}
	</span>
	{#if typeLabel}
		<span class="row-type">{typeLabel}</span>
	{/if}
</button>

<style>
	.row {
		display: flex;
		align-items: flex-start;
		gap: 12px;
		width: 100%;
		padding: 8px 12px;
		border: 1px solid transparent;
		border-radius: var(--radius-row);
		background: transparent;
		font: inherit;
		text-align: left;
		cursor: default;
		color: var(--fg-primary);
		transition:
			background-color 0.1s ease-out,
			transform 0.08s ease-out;
	}

	.row:hover:not(.selected) {
		background: var(--row-hover);
	}

	.row:active {
		transform: scale(0.996);
	}

	/* 选中底色与左侧水蓝指示条由父级 ResultList 的 .selection-glider 统一承载，
	   避免上下移动时生切闪烁；当滑块尚未完成首帧测量前以透明兜底。 */
	.row.selected {
		background: transparent;
	}

	.row-icon {
		display: flex;
		align-items: center;
		height: 20px;
		margin-top: 1px;
	}

	.row-text {
		min-width: 0;
		flex: 1;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.row-name {
		font-size: 13.5px;
		font-weight: 500;
		line-height: 1.3;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.row-path {
		font-family: var(--font-mono);
		font-size: 11px;
		color: var(--fg-tertiary);
		line-height: 1.3;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.row-path.has-root {
		display: flex;
		align-items: center;
		gap: 6px;
	}

	.row-root {
		flex-shrink: 0;
		max-width: 160px;
		padding: 0 5px;
		border-radius: 4px;
		background: var(--badge-bg);
		border: 1px solid var(--badge-border);
		font-family: var(--font-ui);
		font-size: 10px;
		font-weight: 500;
		line-height: 1.45;
		color: var(--fg-secondary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.row-rel {
		min-width: 0;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.row-snippet {
		font-size: 12px;
		color: var(--fg-secondary);
		line-height: 1.4;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	/* 右侧类型微标：精致等高小胶囊，不挤占标题宽度。 */
	.row-type {
		flex-shrink: 0;
		align-self: flex-start;
		margin-top: 1px;
		padding: 1.5px 5px;
		border-radius: 4px;
		background: var(--badge-bg);
		border: 1px solid var(--badge-border);
		font-size: 10px;
		font-weight: 600;
		letter-spacing: 0.03em;
		color: var(--fg-tertiary);
	}
</style>
