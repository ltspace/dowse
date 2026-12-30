<script lang="ts">
	import { fade } from 'svelte/transition';
	import AnimatedNumber from './AnimatedNumber.svelte';
	import { middleEllipsis } from '../pathTruncate';
	import { buildRootLabels } from '../rootDisplay';
	import { scrollFade } from '../scrollFade';
	import { springRise } from '../transitions';
	import { t } from '../i18n';
	import type { ExtGroup, IndexingPhase, IndexingStage, RecommendedDir } from '../types';

	type Kind = 'idle' | 'no-index' | 'no-results' | 'rebuilding' | 'error';

	/// 建索引完成后的冷报告——出现片刻取代实时计数，再由父组件收起整个引导层。
	/// 不再带 ocrPending：图片后台识别的进度改由常驻的 `IndexingStrip` 组件
	/// 接管（症状 3：那行字要能持续刷新，不是重建完成那一刻的静态快照）。
	interface IndexReport {
		indexed: number;
		seconds: number;
		/** 本次因体积超限被跳过的文件数，0/null/未给出都不展示这一行——索引
		 * 规则面板改了 `max_file_mb` 之后，用户点"立即重建"，这一行让他们
		 * 看得见新上限是否真的生效了。`null` 见 `IndexStats.skipped_oversize`
		 * 的注释：不是所有重建路径都拿得到这份明细。 */
		skippedOversize?: number | null;
	}

	let {
		kind,
		query,
		numDocs,
		errorMessage,
		errorPrimaryAction = 'pick-rebuild',
		canDismissError = false,
		indexingStage = 'scanning',
		indexingProcessed = 0,
		indexingTotal = null,
		indexingCurrentFile = '',
		indexingReport = null,
		indexingPhase = 'idle',
		ocrPending = 0,
		extGroup = 'all',
		roots = [],
		recommendedDirs = [],
		history = [],
		historyIndex = 0,
		onpick,
		onpickrecommended,
		onaddfolder,
		onretryrebuild,
		ondismisserror,
		onselecthistory,
		onhoverhistory,
		onclearhistory,
		onselectroot,
		oninsertquery,
		onresetextgroup,
		onopensettings
	}: {
		kind: Kind;
		query: string;
		numDocs: number;
		errorMessage?: string;
		errorPrimaryAction?: 'pick-rebuild' | 'add-root' | 'retry-rebuild' | 'dismiss-only';
		canDismissError?: boolean;
		indexingStage?: IndexingStage;
		indexingProcessed?: number;
		indexingTotal?: number | null;
		indexingCurrentFile?: string;
		indexingReport?: IndexReport | null;
		indexingPhase?: IndexingPhase;
		ocrPending?: number;
		extGroup?: ExtGroup;
		/** 已注册的全部索引根（已过 display_path 清洗），空态以紧凑胶囊展示。 */
		roots?: string[];
		/** 冷启动常用推荐目录（桌面 / 文档 / 下载）。 */
		recommendedDirs?: RecommendedDir[];
		/** 最近查询词，最新在前——只在 kind === 'idle'（输入框为空）时展示。 */
		history?: string[];
		historyIndex?: number;
		onpick: () => void;
		onpickrecommended?: (path: string) => void;
		onaddfolder?: () => void;
		onretryrebuild?: () => void;
		ondismisserror?: () => void;
		onselecthistory?: (query: string) => void;
		onhoverhistory?: (index: number) => void;
		onclearhistory?: () => void;
		onselectroot?: (path: string, label: string) => void;
		oninsertquery?: (snippet: string) => void;
		onresetextgroup?: () => void;
		onopensettings?: (tab?: 'general' | 'rules' | 'mcp') => void;
	} = $props();

	let activeFilterLabel = $derived.by(() => {
		if (extGroup === 'doc') return t.filterDoc;
		if (extGroup === 'code') return t.filterCode;
		if (extGroup === 'image') return t.filterImage;
		if (extGroup === 'video') return t.filterVideo;
		if (extGroup === 'audio') return t.filterAudio;
		return t.filterAll;
	});

	const MAX_IDLE_ROOT_PILLS = 6;
	let rootsExpanded = $state(false);
	let labeledRoots = $derived(buildRootLabels(roots));
	let visibleRoots = $derived(
		rootsExpanded ? labeledRoots : labeledRoots.slice(0, MAX_IDLE_ROOT_PILLS)
	);
	let overflowCount = $derived(Math.max(0, labeledRoots.length - MAX_IDLE_ROOT_PILLS));

	$effect(() => {
		if (kind !== 'idle' || roots.length <= MAX_IDLE_ROOT_PILLS) {
			rootsExpanded = false;
		}
	});

	function recommendedLabel(dirKind: string): string {
		if (dirKind === 'desktop') return t.esQuickDesktop;
		if (dirKind === 'documents') return t.esQuickDocuments;
		if (dirKind === 'downloads') return t.esQuickDownloads;
		return dirKind;
	}

	// "37 秒" 这种整数量级用四舍五入；不到 10 秒时留一位小数——冒烟测试用的
	// 小目录经常一眨眼就建完，整数会显示成没有意义的 "0 秒"。文案与单位收进 i18n。
	function formatSeconds(seconds: number): string {
		return t.formatSeconds(seconds);
	}

	let stageLabel = $derived.by(() => {
		switch (indexingStage) {
			case 'scanning':
				return t.esStageScanning;
			case 'committing':
				return t.esStageCommitting;
			case 'merging':
				return t.esStageMerging;
			default:
				return t.esStageIndexing;
		}
	});

	let hasKnownTotal = $derived(
		indexingStage !== 'scanning' && indexingTotal !== null && indexingTotal > 0
	);
	let progressPercent = $derived.by(() => {
		if (!hasKnownTotal || indexingTotal === null || indexingTotal <= 0) return 0;
		if (indexingStage === 'committing' || indexingStage === 'merging') return 100;
		return Math.min(100, Math.max(0, Math.round((indexingProcessed / indexingTotal) * 100)));
	});
	let stageDetail = $derived.by(() => {
		if (indexingStage === 'committing') return t.esCommittingHint;
		if (indexingStage === 'merging') return t.esMergingHint;
		return indexingCurrentFile ? middleEllipsis(indexingCurrentFile) : '';
	});
</script>

<div class="empty" use:scrollFade={{ topSize: 16, bottomSize: 24, key: kind }}>
	<div class="empty-inner">
	{#if kind === 'idle'}
		{#if history.length > 0}
			<!-- 最近查询：贴在空态提示上方，键盘导航（↑↓/Enter/Delete）由父组件
			     （+page.svelte 的 handleKeydown）统一处理——这里跟 GhostDropdown
			     一样只负责呈现和鼠标交互，避免抢走输入框的 DOM 焦点。 -->
			<div class="history" role="listbox" aria-label={t.historyLabel}>
				<div class="history-head">
					<span class="history-title">{t.historyTitle}</span>
					<button type="button" class="history-clear" onclick={onclearhistory}>{t.historyClear}</button>
				</div>
				{#each history as q, i (q)}
					<button
						type="button"
						class="history-item"
						class:active={i === historyIndex}
						role="option"
						aria-selected={i === historyIndex}
						onmouseenter={() => onhoverhistory?.(i)}
						onclick={() => onselecthistory?.(q)}
					>
						{q}
					</button>
				{/each}
			</div>
		{/if}
		<p class="title hero-title" in:springRise={{ duration: 300, y: 8 }}>{t.esTypeToSearch}</p>
		{#if roots.length > 0 && numDocs > 0}
			<p class="sub summary mono" in:springRise={{ duration: 320, delay: 40, y: 6 }}>{t.esIndexSummary(numDocs.toLocaleString('en-US'), roots.length)}</p>
			<p class="sub help">{t.esSearchHelp}</p>
		{:else}
			<p class="sub">{t.esSearchHelp}</p>
		{/if}
		{#if roots.length > 0}
			<div class="root-chips" class:expanded={rootsExpanded} role="group" aria-label={t.esIndexedFoldersLabel}>
				{#each visibleRoots as item (item.path)}
					<button
						type="button"
						class="root-chip"
						title={t.esScopeToFolderHint(item.path)}
						onmousedown={(e) => e.preventDefault()}
						onclick={() => onselectroot?.(item.path, item.label)}
					>
						<svg class="root-chip-icon" width="11" height="11" viewBox="0 0 16 16" fill="none" aria-hidden="true">
							<path
								d="M2.2 4.3a1.3 1.3 0 0 1 1.3-1.3h2.7l1.2 1.4h5.1a1.3 1.3 0 0 1 1.3 1.3v6a1.3 1.3 0 0 1-1.3 1.3h-9a1.3 1.3 0 0 1-1.3-1.3V4.3Z"
								stroke="currentColor"
								stroke-width="1.35"
								stroke-linejoin="round"
							/>
						</svg>
						<span class="root-chip-label">{item.label}</span>
					</button>
				{/each}
				{#if !rootsExpanded && overflowCount > 0}
					<button
						type="button"
						class="root-chip more mono"
						title={t.esShowAllFolders(roots.length)}
						onmousedown={(e) => e.preventDefault()}
						onclick={() => (rootsExpanded = true)}
					>
						+{overflowCount}
					</button>
				{/if}
			</div>
			{#if onaddfolder || onopensettings || rootsExpanded}
				<div class="idle-actions">
					{#if onaddfolder}
						<button type="button" class="link" onclick={onaddfolder}>{t.esAddFolder}</button>
					{/if}
					{#if onopensettings}
						{#if onaddfolder}<span class="action-sep" aria-hidden="true">·</span>{/if}
						<button type="button" class="link" onclick={() => onopensettings('rules')}>{t.esManageFolders}</button>
					{/if}
					{#if rootsExpanded}
						{#if onaddfolder || onopensettings}<span class="action-sep" aria-hidden="true">·</span>{/if}
						<button type="button" class="link" onclick={() => (rootsExpanded = false)}>{t.esCollapseFolders}</button>
					{/if}
				</div>
			{/if}
		{/if}
		{#if oninsertquery && roots.length > 0}
			<div class="syntax-chips" role="group">
				<button
					type="button"
					class="syntax-chip"
					onmousedown={(e) => e.preventDefault()}
					onclick={() => oninsertquery('ext:pdf ')}
				>
					<code class="mono">ext:pdf</code>
					<span>{t.esTipPdf}</span>
				</button>
				<button
					type="button"
					class="syntax-chip"
					onmousedown={(e) => e.preventDefault()}
					onclick={() => oninsertquery('ext:png ')}
				>
					<code class="mono">ext:png</code>
					<span>{t.esTipImage}</span>
				</button>
				<button
					type="button"
					class="syntax-chip"
					onmousedown={(e) => e.preventDefault()}
					onclick={() => oninsertquery('size:>10mb ')}
				>
					<code class="mono">size:&gt;10mb</code>
					<span>{t.esTipLarge}</span>
				</button>
				<button
					type="button"
					class="syntax-chip"
					onmousedown={(e) => e.preventDefault()}
					onclick={() => oninsertquery('text:')}
				>
					<code class="mono">text:</code>
					<span>{t.esTipBody}</span>
				</button>
			</div>
		{/if}
	{:else if kind === 'no-index'}
		<div class="hero-mark" aria-hidden="true">
			<svg width="44" height="44" viewBox="0 0 44 44" fill="none">
				<circle class="mark-a" cx="17.5" cy="16.5" r="11.5" fill="var(--accent-strong)" opacity="0.92" />
				<circle class="mark-b" cx="26.5" cy="27.5" r="11.5" fill="var(--accent-strong)" opacity="0.58" />
			</svg>
		</div>
		{#if roots.length > 0 && onretryrebuild}
			<p class="title hero-title hero-rise" style="--stagger: 40ms">{t.esNeedsRebuildTitle}</p>
			<p class="sub hero-sub hero-rise" style="--stagger: 85ms">
				{t.esNeedsRebuildSub(roots.length)}
			</p>
			<button
				type="button"
				class="pick hero-rise"
				style="--stagger: 160ms"
				onclick={onretryrebuild}
			>
				{t.esRebuildAllFolders(roots.length)}
			</button>
			{#if onopensettings}
				<button
					type="button"
					class="link hero-rise"
					style="--stagger: 220ms"
					onclick={() => onopensettings('rules')}
				>
					{t.esManageFolders}
				</button>
			{/if}
			<p class="trust-hint hero-fade" style="--stagger: 280ms">{t.esNoIndexTrustHint}</p>
		{:else}
			<p class="title hero-title hero-rise" style="--stagger: 40ms">{t.esNoIndexTitle}</p>
			<p class="sub hero-sub hero-rise" style="--stagger: 85ms">
				{recommendedDirs.length > 0 ? t.esNoIndexQuickHint : t.esNoIndexSub}
			</p>
			{#if recommendedDirs.length > 0 && onpickrecommended}
				<div class="quick-picks" role="group">
					{#each recommendedDirs as rec, idx (rec.path)}
						<button
							type="button"
							class="quick-chip hero-rise"
							style="--stagger: {120 + idx * 45}ms"
							title={rec.path}
							onclick={() => onpickrecommended(rec.path)}
						>
							{#if rec.kind === 'desktop'}
								<svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
									<rect x="1.8" y="2.5" width="12.4" height="8.6" rx="1.5" stroke="currentColor" stroke-width="1.3" />
									<path d="M5.5 13.5h5M8 11.1v2.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
								</svg>
							{:else if rec.kind === 'downloads'}
								<svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
									<path d="M8 2.5v7.2m0 0L5.3 7m2.7 2.7L10.7 7" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" />
									<path d="M2.8 11.6v1.1a1.1 1.1 0 0 0 1.1 1.1h8.2a1.1 1.1 0 0 0 1.1-1.1v-1.1" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" />
								</svg>
							{:else}
								<svg width="13" height="13" viewBox="0 0 16 16" fill="none" aria-hidden="true">
									<path d="M2.2 4.3a1.3 1.3 0 0 1 1.3-1.3h2.7l1.2 1.4h5.1a1.3 1.3 0 0 1 1.3 1.3v6a1.3 1.3 0 0 1-1.3 1.3h-9a1.3 1.3 0 0 1-1.3-1.3V4.3Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" />
								</svg>
							{/if}
							<span>{recommendedLabel(rec.kind)}</span>
						</button>
					{/each}
				</div>
			{/if}
			<button
				type="button"
				class="pick hero-rise"
				class:secondary={recommendedDirs.length > 0}
				style="--stagger: 240ms"
				onclick={onpick}
			>
				{recommendedDirs.length > 0 ? t.esChooseOtherFolder : t.esPickAndIndex}
			</button>
			<p class="trust-hint hero-fade" style="--stagger: 300ms">{t.esNoIndexTrustHint}</p>
		{/if}
	{:else if kind === 'rebuilding'}
		{#if indexingReport}
			<p class="title mono report" in:springRise={{ duration: 360, y: 10, start: 0.94 }}>
				{t.indexReport(
					indexingReport.indexed.toLocaleString('en-US'),
					formatSeconds(indexingReport.seconds)
				)}
			</p>
			{#if ocrPending > 0}
				<p class="sub">{t.indexReportOcrContinuing(ocrPending)}</p>
			{/if}
			{#if indexingReport.skippedOversize}
				<p class="sub">{t.esSkippedOversize(indexingReport.skippedOversize)}</p>
			{/if}
		{:else}
			<!-- 明确告知用户共有 2 个阶段，完成后各自解锁什么搜索能力。 -->
			<div class="phase-steps" aria-live="polite">
				<span class="phase-pill active">{t.esPhase1Badge}</span>
				<span class="phase-pill">{t.esPhase2Badge}</span>
			</div>
			<!-- 分阶段真实进度：扫描阶段总量未知不画假进度条；枚举完成后进入 indexing/
			     committing/merging 且拿到真实 total 时，才配一条与 IndexingStrip 同款的
			     发丝进度条，绝不放转圈 spinner 或虚假百分比（Issue #71）。 -->
			<p class="stage-label">{stageLabel}</p>
			<p class="big-count mono"><AnimatedNumber value={indexingProcessed} /></p>
			<p class="count-unit mono">
				{#if indexingStage === 'scanning'}
					{t.esScannedUnit}
				{:else if hasKnownTotal && indexingTotal !== null}
					{t.esProgressOfTotal(indexingTotal.toLocaleString('en-US'), progressPercent)}
				{:else}
					{t.esCountUnit}
				{/if}
			</p>
			{#if hasKnownTotal}
				<div class="progress-track" aria-hidden="true">
					<div class="progress-fill" style="width: {progressPercent}%"></div>
				</div>
			{/if}
			<div class="current-file-slot">
				{#key stageDetail}
					{#if stageDetail}
						<p
							class="current-file mono"
							in:fade={{ duration: 90 }}
							out:fade={{ duration: 90 }}
						>
							{stageDetail}
						</p>
					{/if}
				{/key}
			</div>
			<p class="sub phase-explain">{t.esPhase1Explain}</p>
		{/if}
	{:else if kind === 'error'}
		<p class="title">{t.esErrorTitle}</p>
		<p class="sub">{errorMessage ?? t.esUnknownError}</p>
		{#if errorPrimaryAction === 'add-root' && onaddfolder}
			<button type="button" class="pick" onclick={onaddfolder}>{t.esRetryAddFolder}</button>
		{:else if errorPrimaryAction === 'retry-rebuild' && onretryrebuild}
			<button type="button" class="pick" onclick={onretryrebuild}>{t.esRetryRebuild}</button>
		{:else if errorPrimaryAction === 'dismiss-only' && ondismisserror}
			<button type="button" class="pick" onclick={ondismisserror}>{t.esBackToSearch}</button>
		{:else}
			<button type="button" class="pick" onclick={onpick}>{t.esRepick}</button>
		{/if}
		{#if canDismissError && errorPrimaryAction !== 'dismiss-only' && ondismisserror}
			<button type="button" class="link" onclick={ondismisserror}>{t.esBackToSearch}</button>
		{/if}
	{:else}
		<p class="title">{t.esNoMatch(numDocs)}</p>
		{#if extGroup !== 'all'}
			<p class="sub">{t.esNoMatchFilterHint(activeFilterLabel)}</p>
			{#if onresetextgroup}
				<button type="button" class="pick reset-filter-btn" onclick={onresetextgroup}>
					{t.esResetFilter}
				</button>
			{/if}
		{:else}
			<p class="sub">{t.esNoMatchSub}</p>
		{/if}
		{#if indexingPhase === 'ocr' && ocrPending > 0}
			<p class="sub phase-explain">{t.esNoMatchOcrRunning(ocrPending)}</p>
		{/if}
	{/if}
	</div>
</div>

<style>
	.empty {
		flex: 1;
		width: 100%;
		height: 100%;
		min-height: 0;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: flex-start;
		text-align: center;
		padding: 24px 36px;
	}

	.empty-inner {
		margin: auto 0;
		width: 100%;
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: 8px;
	}

	.title {
		margin: 0;
		font-size: 14px;
		font-weight: 500;
		color: var(--fg-primary);
	}

	.title.hero-title {
		font-size: 16px;
		font-weight: 600;
		letter-spacing: -0.02em;
	}

	.hero-mark {
		margin-bottom: 6px;
		animation: hero-mark-pop 520ms var(--ease-spring-pop) both;
	}

	.hero-mark .mark-a {
		transform-origin: center;
		animation: mark-converge-a 620ms var(--ease-spring-pop) both;
	}

	.hero-mark .mark-b {
		transform-origin: center;
		animation: mark-converge-b 620ms var(--ease-spring-pop) both;
	}

	@keyframes hero-mark-pop {
		from {
			opacity: 0;
			transform: scale(0.8) translateY(6px);
		}
		to {
			opacity: 1;
			transform: scale(1) translateY(0);
		}
	}

	@keyframes mark-converge-a {
		from {
			transform: translate(-5px, -4px);
		}
		to {
			transform: translate(0, 0);
		}
	}

	@keyframes mark-converge-b {
		from {
			transform: translate(5px, 4px);
		}
		to {
			transform: translate(0, 0);
		}
	}

	.hero-rise {
		animation: hero-rise-in 420ms var(--ease-spring-pop) var(--stagger, 0ms) both;
	}

	.hero-fade {
		animation: hero-fade-in 320ms var(--ease-out) var(--stagger, 0ms) both;
	}

	@keyframes hero-rise-in {
		from {
			opacity: 0;
			transform: translate3d(0, 10px, 0) scale(0.95);
		}
		to {
			opacity: 1;
			transform: translate3d(0, 0, 0) scale(1);
		}
	}

	@keyframes hero-fade-in {
		from {
			opacity: 0;
		}
		to {
			opacity: 0.72;
		}
	}

	.hero-sub {
		max-width: 380px;
		text-wrap: pretty;
	}

	.trust-hint {
		margin: 8px 0 0;
		font-size: 11px;
		color: var(--fg-tertiary);
		opacity: 0.72;
	}

	.sub {
		margin: 0;
		font-size: 12px;
		color: var(--fg-tertiary);
		max-width: 320px;
		line-height: 1.6;
	}

	.mono {
		font-variant-numeric: tabular-nums;
	}

	/* 建索引完成时的冷报告：陈述句、等宽数字、句号收尾——跟计数用同一个
	   .title 位置，替换掉而不是新起一段，避免整块引导层跳一下高度。 */
	.title.report {
		font-weight: 400;
	}

	.stage-label {
		margin: 0;
		font-size: 12px;
		font-weight: 500;
		letter-spacing: 0.02em;
		color: var(--fg-secondary);
	}

	/* 阶段一大号滚动计数：36px、极细字重、紧凑字距，让等待也富有呼吸感。 */
	.big-count {
		margin: 0;
		font-size: 36px;
		font-weight: 300;
		letter-spacing: -0.03em;
		color: var(--fg-primary);
		line-height: 1.15;
	}

	.count-unit {
		margin: 0 0 4px;
		font-size: 12px;
		color: var(--fg-tertiary);
	}

	/* 与 IndexingStrip 同款发丝进度条：只在枚举完成拿到真实 total 后出现。 */
	.progress-track {
		width: min(240px, 64%);
		height: 2.5px;
		margin: 4px 0 6px;
		border-radius: 999px;
		background: var(--divider);
		overflow: hidden;
	}

	.progress-fill {
		position: relative;
		height: 100%;
		border-radius: 999px;
		background: var(--accent-caret);
		transition: width 280ms var(--ease-out);
		overflow: hidden;
	}

	.progress-fill::after {
		content: '';
		position: absolute;
		inset: 0;
		background: linear-gradient(
			90deg,
			transparent 0%,
			rgba(255, 255, 255, 0.45) 50%,
			transparent 100%
		);
		transform: translateX(-100%);
		animation: stage-sheen 2.1s var(--ease-out) infinite;
	}

	@keyframes stage-sheen {
		0% { transform: translateX(-100%); }
		60%, 100% { transform: translateX(100%); }
	}

	/* 固定高度的槽位：文件名一行流过时用 fade 进出，占位高度不随有无内容
	   跳动——没有文件名时槽位仍在，只是空着。 */
	.current-file-slot {
		height: 15px;
		display: grid;
	}

	.current-file-slot > * {
		grid-area: 1 / 1;
	}

	.current-file {
		margin: 0;
		font-size: 11px;
		color: var(--fg-tertiary);
		opacity: 0.75;
		max-width: 360px;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.sub.summary {
		font-size: 12px;
		color: var(--fg-secondary);
		max-width: 440px;
	}

	.sub.help {
		font-size: 11.5px;
		color: var(--fg-tertiary);
		max-width: 460px;
		opacity: 0.88;
	}

	/* 空态已索引目录胶囊条：默认最多 6 枚 + "+N" 折叠计数，点击直接插入 `path:`
	   限定词，展开后变为限高可滚柔和容器，避免重复前缀刷屏与纵深裁切。 */
	.root-chips {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: center;
		gap: 6px;
		max-width: 520px;
		margin-top: 4px;
	}

	.root-chips.expanded {
		max-width: 560px;
		max-height: 124px;
		overflow-y: auto;
		padding: 8px 10px;
		background: var(--input-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-row);
	}

	.root-chip {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		max-width: 180px;
		padding: 3.5px 9px;
		border-radius: 999px;
		border: 1px solid var(--badge-border);
		background: var(--badge-bg);
		color: var(--fg-secondary);
		font: inherit;
		font-size: 11px;
		line-height: 1.35;
		cursor: default;
		transition:
			background-color 110ms ease-out,
			border-color 110ms ease-out,
			color 110ms ease-out,
			transform 80ms var(--ease-spring);
	}

	.root-chip:hover {
		background: var(--row-hover);
		border-color: var(--accent-border);
		color: var(--accent-strong);
	}

	.root-chip:active {
		transform: translateY(1px);
	}

	.root-chip-icon {
		flex-shrink: 0;
		opacity: 0.72;
	}

	.root-chip-label {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.root-chip.more {
		border-color: var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
		font-weight: 500;
	}

	.root-chip.more:hover {
		filter: brightness(1.05);
	}

	.idle-actions {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: 8px;
		margin-top: 2px;
	}

	.idle-actions .link {
		margin-top: 0;
	}

	.action-sep {
		font-size: 11px;
		color: var(--fg-tertiary);
		opacity: 0.55;
		user-select: none;
	}

	/* 最近查询：整块比 .sub 再淡一档，跟空态其余内容一样克制——不是主角，
	   只是"顺手能拿到"的入口。宽度卡住不跟随内容拉伸，行内文字左对齐，
	   跟 .empty 本身的居中布局区分开（.empty 只负责把这个整块居中）。 */
	.history {
		width: min(280px, 100%);
		margin-bottom: 8px;
		display: flex;
		flex-direction: column;
		gap: 1px;
		text-align: left;
	}

	.history-head {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: 8px;
		padding: 0 2px 4px;
	}

	.history-title {
		font-size: 11px;
		letter-spacing: 0.04em;
		color: var(--fg-tertiary);
		opacity: 0.85;
	}

	/* 清空入口：跟 .link 同一档处理——无边框无底色，比标题本身更淡，
	   只有 hover 才提示可点。 */
	.history-clear {
		font: inherit;
		font-size: 11px;
		color: var(--accent-strong);
		opacity: 0.7;
		background: none;
		border: none;
		padding: 0;
		cursor: default;
	}

	.history-clear:hover {
		opacity: 1;
		text-decoration: underline;
	}

	.history-item {
		display: block;
		width: 100%;
		font: inherit;
		font-size: 12.5px;
		text-align: left;
		padding: 5px 8px;
		border: none;
		border-radius: var(--radius-row);
		background: transparent;
		color: var(--fg-secondary);
		cursor: default;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.history-item:hover,
	.history-item.active {
		background: var(--row-hover);
		color: var(--fg-primary);
	}

	.pick {
		margin-top: 12px;
		font: inherit;
		font-size: 12px;
		font-weight: 500;
		padding: 8px 16px;
		border-radius: 8px;
		border: 1px solid var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
		cursor: default;
		transition:
			background-color 140ms var(--ease-out),
			border-color 140ms var(--ease-out),
			filter 140ms var(--ease-out),
			transform 90ms var(--ease-spring);
	}

	.pick:hover {
		filter: brightness(1.05);
	}

	.pick:active {
		transform: scale(0.97);
	}

	.pick.secondary {
		margin-top: 4px;
		padding: 7px 14px;
		border-color: var(--panel-border);
		background: transparent;
		color: var(--fg-secondary);
	}

	.pick.secondary:hover {
		background: var(--row-hover);
		color: var(--fg-primary);
		filter: none;
	}

	.quick-picks {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: center;
		gap: 8px;
		margin-top: 8px;
	}

	.quick-chip {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		font: inherit;
		font-size: 12px;
		font-weight: 500;
		padding: 8px 15px;
		border-radius: 8px;
		border: 1px solid var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
		cursor: default;
		transition:
			transform 150ms var(--ease-spring-pop),
			filter 130ms var(--ease-out),
			box-shadow 150ms var(--ease-out);
	}

	.quick-chip:hover {
		filter: brightness(1.05);
		transform: translateY(-1.5px);
		box-shadow: 0 3px 10px color-mix(in srgb, var(--accent-strong) 14%, transparent);
	}

	.quick-chip:active {
		transform: translateY(0) scale(0.97);
		box-shadow: none;
	}

	/* "更改文件夹"是空态里的次要出口，链接级别，不能喧宾夺主——没有边框/
	   底色，比 .sub 再淡一档，只有 hover 时才提示可点。 */
	.link {
		margin-top: 2px;
		font: inherit;
		font-size: 11px;
		color: var(--accent-strong);
		opacity: 0.85;
		background: none;
		border: none;
		padding: 0;
		cursor: default;
	}

	.link:hover {
		opacity: 1;
		text-decoration: underline;
	}

	.phase-steps {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: center;
		gap: 6px;
		margin-bottom: 4px;
	}

	.phase-pill {
		font-size: 10.5px;
		padding: 2.5px 9px;
		border-radius: 999px;
		border: 1px solid var(--panel-border);
		background: transparent;
		color: var(--fg-tertiary);
	}

	.phase-pill.active {
		border-color: var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
		font-weight: 500;
	}

	.phase-explain {
		max-width: 420px;
		font-size: 11px;
		opacity: 0.85;
		text-wrap: pretty;
	}

	/* 语法提示降为第三层级：默认轻盈无重框，悬停时再亮起引导发现。 */
	.syntax-chips {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: center;
		gap: 6px;
		margin-top: 10px;
		opacity: 0.78;
		transition: opacity 180ms var(--ease-out);
	}

	.syntax-chips:hover {
		opacity: 1;
	}

	.syntax-chip {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		padding: 3px 8px;
		border-radius: 6px;
		border: 1px solid transparent;
		background: var(--row-hover);
		color: var(--fg-tertiary);
		font: inherit;
		font-size: 10.5px;
		cursor: default;
		transition:
			border-color 140ms var(--ease-out),
			color 140ms var(--ease-out),
			background-color 140ms var(--ease-out),
			transform 120ms var(--ease-spring-pop);
	}

	.syntax-chip:hover {
		border-color: var(--accent-border);
		color: var(--accent-strong);
		background: var(--accent-soft);
		transform: translateY(-0.5px);
	}

	.syntax-chip:active {
		transform: scale(0.96);
	}

	.syntax-chip code {
		font-family: var(--font-mono);
		font-size: 10px;
		color: var(--fg-secondary);
		transition: color 140ms var(--ease-out);
	}

	.syntax-chip:hover code {
		color: var(--accent-strong);
	}
</style>
