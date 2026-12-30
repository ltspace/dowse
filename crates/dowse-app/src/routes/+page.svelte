<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { fade, fly } from 'svelte/transition';
	import { listen } from '@tauri-apps/api/event';
	import { getCurrentWindow } from '@tauri-apps/api/window';
	import { open } from '@tauri-apps/plugin-dialog';
	import { animate } from 'motion';

	import * as api from '../lib/api';
	import type {
		ExtGroup,
		IndexingPhase,
		IndexingSnapshot,
		SyncProgress,
		IndexingStage,
		IndexProgress,
		PreviewWindow,
		RecommendedDir,
		SearchHit,
		SortOption,
		TextSegment
	} from '../lib/types';
	import ResultList from '../lib/components/ResultList.svelte';
	import PreviewPane from '../lib/components/PreviewPane.svelte';
	import ShortcutBar from '../lib/components/ShortcutBar.svelte';
	import EmptyState from '../lib/components/EmptyState.svelte';
	import GhostDropdown from '../lib/components/GhostDropdown.svelte';
	import PinButton from '../lib/components/PinButton.svelte';
	import MaximizeButton from '../lib/components/MaximizeButton.svelte';
	import SettingsButton from '../lib/components/SettingsButton.svelte';
	import AnimatedNumber from '../lib/components/AnimatedNumber.svelte';
	import ShortcutOverlay from '../lib/components/ShortcutOverlay.svelte';
	import IndexingStrip from '../lib/components/IndexingStrip.svelte';
	import SettingsPanel from '../lib/components/SettingsPanel.svelte';
	import FolderInspectModal from '../lib/components/FolderInspectModal.svelte';
	import { formatHotkey, setLayoutLabels } from '../lib/hotkey';
	import { t } from '../lib/i18n';
	import { easeOutCubic, easeOutExpo } from '../lib/transitions';
	import {
		applyRecordHistory,
		applyRemoveHistoryEntry,
		loadLocalHistory,
		saveLocalHistory
	} from '../lib/searchHistory';
	import { reduceIndexingView, resolveErrorRecovery } from '../lib/indexingState';
	import { buildPathFilterQuery } from '../lib/rootDisplay';
	import {
		SEARCH_PAGE_SIZE,
		clampPageIndex,
		pageCount,
		pageOffset
	} from '../lib/pagination.js';
	import {
		DEFAULT_SPLIT_RATIO,
		SPLIT_DIVIDER_WIDTH,
		clampSplitWidth,
		normalizeSplitRatio,
		splitRatioFromWidth,
		splitWidthFromRatio
	} from '../lib/splitPane.js';
	import {
		DEFAULT_UI_SCALE,
		formatUiScalePercent,
		normalizeUiScale,
		resolveZoomShortcutAction,
		stepUiScale
	} from '../lib/uiScale.js';

	// 类型筛选 / 排序器两个幽灵态下拉的选项表——顺序即菜单里的显示顺序，
	// 第一项永远是"默认值"（对应 GhostDropdown 的 defaultValue）。文案跟随系统语言。
	const TYPE_OPTIONS = [
		{ value: 'all', label: t.filterAll },
		{ value: 'doc', label: t.filterDoc },
		{ value: 'code', label: t.filterCode },
		{ value: 'image', label: t.filterImage },
		{ value: 'video', label: t.filterVideo },
		{ value: 'audio', label: t.filterAudio }
	];
	const SORT_OPTIONS = [
		{ value: 'relevance', label: t.sortRelevance },
		{ value: 'mtime_desc', label: t.sortNewest },
		{ value: 'mtime_asc', label: t.sortOldest },
		{ value: 'size_desc', label: t.sortLargest }
	];

	let query = $state('');
	let hits = $state<SearchHit[]>([]);
	let totalHits = $state(0);
	let pageIndex = $state(0);
	let searchPending = $state(false);
	let selectedIndex = $state(0);
	let hasIndex = $state<boolean | null>(null);
	let numDocs = $state(0);
	/** 已注册的全部索引根（已过 display_path 清洗），空态逐行列出。 */
	let roots = $state<string[]>([]);
	let recommendedDirs = $state<RecommendedDir[]>([]);
	let searchRevision = $state(0);
	let previewSegments = $state<TextSegment[] | null>(null);
	let previewWindows = $state<PreviewWindow[]>([]);
	let activePreviewWindowIdx = $state(0);
	let lastPreviewPath = $state('');
	let lineEditor = $state<string | null>(null);
	let previewLoading = $state(false);
	let rebuildState = $state<'idle' | 'rebuilding' | 'error'>('idle');
	let rebuildError = $state('');
	let failedAction = $state<'rebuild' | 'rebuild-all' | 'add-root' | null>(null);
	let toast = $state('');

	// 建索引"实时直播"：processed/currentFile 在整个重建期间随
	// dowse://rebuild-progress 事件滚动更新；report 只在重建成功的那一刻
	// 赋值，浮窗拿它替换掉实时计数、停留片刻后再收回引导层（见
	// pickDirectoryAndRebuild）。
	let indexingStage = $state<IndexingStage>('scanning');
	let indexingProcessed = $state(0);
	let indexingTotal = $state<number | null>(null);
	let indexingCurrentFile = $state('');
	let indexingReport = $state<{
		indexed: number;
		seconds: number;
		skippedOversize?: number | null;
	} | null>(null);
	// Svelte 5 的 `$state` 会把普通对象包成 Proxy，不能用 `indexingReport !== report`
	// 比引用相等（永远为 true，会导致完成报告 1.8s 后永远收不回）；改用递增 token。
	let indexingReportToken = 0;

	// 建索引进度的"活的"状态：`indexingPhase` 是单一事实来源，决定要不要展示
	// 文本阶段的全屏引导层（'text'）、OCR 阶段的常驻进度条（'ocr'，不遮挡
	// 搜索结果）。事件流只在窗口开着时有意义，`refreshIndexingStatus` 在
	// 窗口每次呼出/挂载时拉一次快照续播，避免窗口隐藏期间错过事件后留下
	// 一片空白（症状 2/3 的验收场景：反复唤出/隐藏窗口，进度视图每次都活着）。
	let indexingPhase = $state<IndexingPhase>('idle');
	let indexingOcrProcessed = $state(0);
	let indexingOcrTotal = $state(0);
	/// 正在同步的目录，可以跟 OCR 同时进行，所以不并进 `indexingPhase`。
	let syncProgress = $state<SyncProgress | null>(null);

	function applyIndexingEvent(
		event:
			| { type: 'text-progress'; progress: IndexProgress }
			| { type: 'snapshot'; snapshot: IndexingSnapshot }
	) {
		const next = reduceIndexingView(
			{
				phase: indexingPhase,
				textStage: indexingStage,
				textProcessed: indexingProcessed,
				textTotal: indexingTotal,
				textCurrentFile: indexingCurrentFile,
				ocrProcessed: indexingOcrProcessed,
				ocrTotal: indexingOcrTotal
			},
			event
		);
		indexingPhase = next.phase;
		indexingStage = next.textStage;
		indexingProcessed = next.textProcessed;
		indexingTotal = next.textTotal;
		indexingCurrentFile = next.textCurrentFile;
		indexingOcrProcessed = next.ocrProcessed;
		indexingOcrTotal = next.ocrTotal;
		if (event.type === 'snapshot') syncProgress = event.snapshot.sync ?? null;
	}

	// 本次搜索耗时（发起请求到结果上屏），结果标题小字用；null 表示还没有可展示
	// 的一次搜索（空查询/首次挂载）。刻意不做滚动动画——每次搜索都变，
	// 动画反而晃眼。
	let lastSearchMs = $state<number | null>(null);

	let extGroup = $state<ExtGroup>('all');
	let sortOption = $state<SortOption>('relevance');
	let typeMenuOpen = $state(false);
	let sortMenuOpen = $state(false);
	let typeMenuIndex = $state(0);
	let sortMenuIndex = $state(0);
	let pinned = $state(false);
	let maximized = $state(false);
	let uiScale = $state(DEFAULT_UI_SCALE);
	let uiScaleToken = 0;
	let shortcutOverlayOpen = $state(false);
	let hotkeyLabel = $state('Alt+`');
	/** 设置面板（Ctrl+, 打开）。跟 shortcutOverlayOpen 不同，这个面板里有真实
	 * 表单字段，打开时 DOM 焦点会移进面板本身（见 SettingsPanel 组件顶部
	 * 注释），不是靠 handleKeydown 拦截键盘。 */
	type SettingsTab = 'general' | 'rules' | 'mcp';
	let settingsPanelOpen = $state(false);
	let settingsInitialTab = $state<SettingsTab>('general');
	let inspectModal = $state<{ dir: string; mode: 'rebuild' | 'add' } | null>(null);
	let ocrRemaining = $derived(
		indexingPhase === 'ocr' ? Math.max(0, indexingOcrTotal - indexingOcrProcessed) : 0
	);
	let pressedAction = $state<'copy' | 'reveal' | 'open' | null>(null);
	let pressedActionTimer: ReturnType<typeof setTimeout> | null = null;

	function flashShortcutKey(action: 'copy' | 'reveal' | 'open') {
		pressedAction = action;
		if (pressedActionTimer !== null) clearTimeout(pressedActionTimer);
		pressedActionTimer = setTimeout(() => {
			pressedAction = null;
			pressedActionTimer = null;
		}, 140);
	}

	// 搜索历史：只在"打开了某条结果"的那一刻记（见 recordSearchHistory），
	// 不在击键/出结果时记。只在输入框为空时展示（historyMode），跟结果列表的
	// ↑↓/Enter 天然互斥——查询非空时 hits 才可能非空，两套导航不会抢键。
	let history = $state<string[]>([]);
	let historyIndex = $state(0);
	let historyRevision = 0;
	let historyMode = $derived(query.trim().length === 0 && history.length > 0);

	// 历史条目增删后夹紧选中下标，避免删空/删到末尾后指向一个不存在的位置。
	$effect(() => {
		if (historyIndex >= history.length) historyIndex = Math.max(0, history.length - 1);
	});

	let inputEl: HTMLInputElement | undefined = $state();
	let caretFlourishEl: HTMLSpanElement | undefined = $state();
	let controlsEl: HTMLDivElement | undefined = $state();
	let bodyEl: HTMLDivElement | undefined = $state();
	let splitRatio = $state(DEFAULT_SPLIT_RATIO);
	let resultsWidth = $state(0);
	let splitResizing = $state(false);
	const SPLIT_RATIO_KEY = 'dowse:results-preview-split';

	let selectedHit = $derived(hits[selectedIndex] ?? null);
	let isPreviewForSelected = $derived(
		selectedHit !== null && selectedHit.path === lastPreviewPath
	);
	let currentPreviewWindow = $derived(
		isPreviewForSelected
			? (previewWindows[activePreviewWindowIdx] ?? previewWindows[0] ?? null)
			: null
	);
	let totalPages = $derived(pageCount(totalHits));

	// 文本阶段（'text'）无论触发源（浮窗按钮/托盘"重建索引"/托盘"更改索引
	// 文件夹…"）都要接管成全屏引导层——`indexingPhase` 是跨触发源统一的
	// 事实来源；`rebuildState === 'rebuilding'` 仍然保留，覆盖"点击到第一次
	// 状态同步之间"那一小段间隙，避免按钮点下去的瞬间还没转譯成
	// indexingPhase 更新时闪一下结果视图。OCR 阶段（'ocr'）不在这里处理——
	// 它不遮挡搜索结果，见下面的 <IndexingStrip>。
	let guidanceKind = $derived.by((): 'idle' | 'no-index' | 'no-results' | 'rebuilding' | 'error' => {
		if (rebuildState === 'rebuilding' || indexingPhase === 'text') return 'rebuilding';
		if (rebuildState === 'error') return 'error';
		if (hasIndex === false) return 'no-index';
		if (query.trim().length === 0) return 'idle';
		if (hits.length === 0) return 'no-results';
		return 'idle';
	});
	let showGuidance = $derived(guidanceKind !== 'idle' || query.trim().length === 0);
	let errorRecovery = $derived(
		resolveErrorRecovery({
			hasIndex,
			rootCount: roots.length,
			failedAction
		})
	);

	async function refreshIndexStatus() {
		try {
			const status = await api.indexStatus();
			hasIndex = status.has_index;
			numDocs = status.num_docs;
			roots = status.roots;
		} catch {
			hasIndex = false;
			numDocs = 0;
			roots = [];
		}
	}

	async function refreshIndexAndActiveSearch() {
		await refreshIndexStatus();
		if (query.trim().length > 0) {
			searchRevision += 1;
		}
	}

	/// OCR 队列进度的归一化更新：`pending` 是队列里还剩多少张待处理，跟
	/// Rust 侧 `indexing_status.rs::set_ocr_pending` 同一套语义（常驻监听
	/// 期间又发现新图片时顺势抬高 total，保证 processed 不会算出负数）。
	function applyOcrPending(pending: number) {
		if (pending <= 0) {
			indexingPhase = 'idle';
			indexingOcrProcessed = 0;
			indexingOcrTotal = 0;
			return;
		}
		indexingPhase = 'ocr';
		if (pending > indexingOcrTotal) indexingOcrTotal = pending;
		indexingOcrProcessed = Math.max(0, indexingOcrTotal - pending);
	}

	/// 拉一次后端的"当前建索引进度"快照，跟事件流接续起来——窗口每次呼出
	/// 都要调用一次：事件在窗口隐藏期间照样会发，但前端没监听、没地方存，
	/// 重新唤出时必须能补一次，不能是一片空白或者停在呼出前那一刻的旧状态。
	async function refreshIndexingStatus() {
		try {
			const snap = await api.indexingStatus();
			applyIndexingEvent({ type: 'snapshot', snapshot: snap });
		} catch {
			// 拉取失败（比如 Tauri IPC 一次性抖动）保留上一次已知状态，
			// 不主动清空——清空反而会让活着的进度视图短暂"消失"一下。
		}
	}

	// 键入 30ms 防抖即搜——查询词变了就重新发起，过期响应用 token 挡掉。
	// 类型筛选 / 排序器的选择跟查询词一起参与防抖：选中即重搜，不需要额外
	// 的"应用"按钮。这个常量同时喂给下面的 setTimeout 和 reportSearchPerf
	// 的日志文案，避免两处各写一份 30 而将来改漏一处。
	const SEARCH_DEBOUNCE_MS = 30;
	let searchToken = 0;
	let previousSearchCriteria = '';
	let pendingPageSelection: 'first' | 'last' = 'first';
	$effect(() => {
		const q = query;
		const group = extGroup;
		const sort = sortOption;
		const requestedPage = pageIndex;
		const _revision = searchRevision;
		void _revision;
		const token = ++searchToken;
		const criteria = `${q}\u0000${group}\u0000${sort}`;
		if (criteria !== previousSearchCriteria) {
			previousSearchCriteria = criteria;
			pendingPageSelection = 'first';
			if (requestedPage !== 0) {
				pageIndex = 0;
				return;
			}
		}
		// 击键到渲染性能埋点的起点：近似"触发搜索的输入事件"的时刻——
		// $effect 因 query/extGroup/sortOption 变化而重跑，跟用户敲键盘/
		// 切换筛选几乎同时发生。真正测的是下面 setTimeout 跑完之后（见
		// reportSearchPerf），中间的等待就是防抖窗口本身。
		const keystrokeAt = performance.now();
		if (q.trim().length === 0) {
			hits = [];
			totalHits = 0;
			selectedIndex = 0;
			lastSearchMs = null;
			searchPending = false;
			return;
		}
		if (rebuildState === 'error' && hasIndex === true) {
			rebuildState = 'idle';
			rebuildError = '';
			failedAction = null;
		}
		const timer = setTimeout(async () => {
			// 计时窗口：从这里"发起请求"到下面结果赋值"上屏"，不含防抖等待——
			// 标题栏毫秒数是给用户看引擎有多快，不是给他们看输了多久的字。
			const startedAt = performance.now();
			searchPending = true;
			try {
				const results = await api.search(
					q,
					SEARCH_PAGE_SIZE,
					pageOffset(requestedPage),
					group,
					sort
				);
				if (token !== searchToken) return;
				const resolvedPages = pageCount(results.total);
				const resolvedPage = clampPageIndex(requestedPage, resolvedPages);
				if (resolvedPage !== requestedPage) {
					pageIndex = resolvedPage;
					return;
				}
				hits = results.hits;
				totalHits = results.total;
				selectedIndex = pendingPageSelection === 'last' ? Math.max(0, results.hits.length - 1) : 0;
				pendingPageSelection = 'first';
				lastSearchMs = performance.now() - startedAt;
				reportSearchPerf(keystrokeAt, startedAt, token);
			} catch (err) {
				if (token !== searchToken) return;
				hits = [];
				totalHits = 0;
				lastSearchMs = null;
				console.error('search failed', err);
			} finally {
				if (token === searchToken) searchPending = false;
			}
		}, SEARCH_DEBOUNCE_MS);
		return () => clearTimeout(timer);
	});

	function goToPage(nextPage: number, selection: 'first' | 'last' = 'first') {
		const next = clampPageIndex(nextPage, totalPages);
		if (next === pageIndex || searchPending) return;
		pendingPageSelection = selection;
		pageIndex = next;
	}

	/// 击键到渲染性能埋点：`hits` 赋值只是把新数据排进 Svelte 的响应式
	/// 更新队列，不代表 DOM 已经画出来——`await tick()` 等 Svelte 把这次
	/// 更新刷进 DOM，再等一帧 `requestAnimationFrame` 确认浏览器完成绘制，
	/// 这时才是"结果渲染完成"的真实时刻。`token` 复核放在渲染之后——如果
	/// 这次搜索已经被后续输入取代（`token !== searchToken`），说明用户又
	/// 敲了字，这次上报的数字已经没有意义，静默丢弃。任何一步失败（理论上
	/// 不会，但 invoke 本身可能抖动）都吞掉，不影响搜索主流程。
	async function reportSearchPerf(keystrokeAt: number, invokedAt: number, token: number) {
		await tick();
		requestAnimationFrame(() => {
			if (token !== searchToken) return;
			const renderedAt = performance.now();
			const e2eMs = renderedAt - keystrokeAt;
			const netMs = renderedAt - invokedAt;
			api.reportSearchPerf(e2eMs, netMs, SEARCH_DEBOUNCE_MS).catch(() => {
				// 失败安全：埋点不能影响搜索主流程。
			});
		});
	}

	// 选中行变了就换一份更长的预览上下文；轻微防抖避免按住方向键连续刷。
	let previewToken = 0;
	$effect(() => {
		const hit = selectedHit;
		const q = query;
		if (!hit) {
			lastPreviewPath = '';
			previewSegments = null;
			previewWindows = [];
			activePreviewWindowIdx = 0;
			previewLoading = false;
			return;
		}
		if (hit.path !== lastPreviewPath) {
			lastPreviewPath = hit.path;
			previewSegments = null;
			previewWindows = [];
			activePreviewWindowIdx = 0;
		}
		previewLoading = true;
		const token = ++previewToken;
		const timer = setTimeout(async () => {
			try {
				const result = await api.preview(hit.path, q);
				if (token !== previewToken) return;
				previewSegments = result?.segments ?? null;
				const nextWindows =
					result?.windows && result.windows.length > 0
						? result.windows
						: result?.segments
							? [{ segments: result.segments, line: null, page: null }]
							: [];
				previewWindows = nextWindows;
				activePreviewWindowIdx = 0;
			} catch (err) {
				if (token !== previewToken) return;
				previewSegments = null;
				previewWindows = [];
				activePreviewWindowIdx = 0;
				console.error('preview failed', err);
			} finally {
				if (token === previewToken) previewLoading = false;
			}
		}, 40);
		return () => clearTimeout(timer);
	});

	let toastTimer: ReturnType<typeof setTimeout> | null = null;
	function showToast(msg: string) {
		toast = msg;
		if (toastTimer !== null) clearTimeout(toastTimer);
		toastTimer = setTimeout(() => {
			toastTimer = null;
			if (toast === msg) toast = '';
		}, 2400);
	}

	async function applyUiScale(next: number, showFeedback = true) {
		const normalized = normalizeUiScale(next);
		const token = ++uiScaleToken;
		uiScale = normalized;
		if (showFeedback) {
			showToast(t.toastUiScale(formatUiScalePercent(normalized)));
		}
		try {
			const applied = await api.setUiScale(normalized);
			if (token === uiScaleToken) {
				uiScale = normalizeUiScale(applied);
			}
		} catch (err) {
			console.error('setUiScale failed', err);
		}
	}

	/// 全量重建的共同实现：`pickDirectoryAndRebuild`（先弹目录选择器）和
	/// `rebuildCurrentIndex`（索引规则面板"立即重建"，目标目录已知）都走
	/// 这一份，避免"实时直播 + 冷报告"这套 UI 节奏在两个入口各写一遍、
	/// 后续改动漏改一处。
	async function rebuildWithDir(
		dir: string,
		options?: { respectGitignore?: boolean | null; ocrEnabled?: boolean | null }
	) {
		rebuildState = 'rebuilding';
		failedAction = null;
		indexingPhase = 'text';
		indexingStage = 'scanning';
		indexingProcessed = 0;
		indexingTotal = null;
		indexingCurrentFile = '';
		indexingReport = null;
		const reportToken = ++indexingReportToken;
		try {
			const stats = await api.rebuildIndex(dir, options);
			hasIndex = true;
			void refreshIndexAndActiveSearch();
			// 文本阶段结束，交接给 OCR 阶段（如果还有图片没识别完）——不等
			// 第一个 `dowse://ocr-progress` 事件，直接用这次 invoke 返回的
			// 初始值起播，衔接文本直播 → 完成报告 → 图片余量递减的完整时间线。
			applyOcrPending(stats.ocr_pending);
			// 冷报告替换掉实时计数，停留片刻后收回整个引导层——用户看得见
			// "完成了"，不需要再点一下才能回到搜索态。
			indexingReport = {
				indexed: stats.indexed,
				seconds: stats.seconds,
				skippedOversize: stats.skipped_oversize
			};
			setTimeout(() => {
				if (reportToken !== indexingReportToken) return;
				rebuildState = 'idle';
				indexingReport = null;
			}, 1800);
		} catch (err) {
			failedAction = 'rebuild';
			rebuildState = 'error';
			rebuildError = String(err);
			indexingPhase = 'idle';
			void refreshIndexStatus();
		}
	}

	function dismissRebuildError() {
		++indexingReportToken;
		rebuildState = 'idle';
		rebuildError = '';
		failedAction = null;
		inputEl?.focus();
	}

	async function pickDirectoryAndRebuild() {
		const dir = await open({ directory: true, multiple: false, title: t.dialogPickIndexFolder });
		if (!dir || Array.isArray(dir)) return;
		if (!(await api.confirmDriveRootIfNeeded(dir))) return;
		inspectModal = { dir, mode: 'rebuild' };
	}

	/// 设置面板「保存并立即重建」/ 错误页「重试重建」：支持任意数量的已注册根目录
	/// （1 个根走代际全量重建；2+ 个根在单次独占锁内逐根无损重建，绝不抹掉其它兄弟目录）。
	async function rebuildCurrentIndex() {
		if (roots.length < 1) return;
		rebuildState = 'rebuilding';
		failedAction = null;
		indexingPhase = 'text';
		indexingStage = 'scanning';
		indexingProcessed = 0;
		indexingTotal = null;
		indexingCurrentFile = '';
		indexingReport = null;
		const reportToken = ++indexingReportToken;
		try {
			const stats = await api.rebuildAllRoots();
			hasIndex = true;
			void refreshIndexAndActiveSearch();
			applyOcrPending(stats.ocr_pending);
			indexingReport = {
				indexed: stats.indexed,
				seconds: stats.seconds,
				skippedOversize: stats.skipped_oversize
			};
			setTimeout(() => {
				if (reportToken !== indexingReportToken) return;
				rebuildState = 'idle';
				indexingReport = null;
			}, 1800);
		} catch (err) {
			failedAction = 'rebuild-all';
			rebuildState = 'error';
			rebuildError = String(err);
			indexingPhase = 'idle';
			void refreshIndexStatus();
		}
	}

	function openSettingsPanel(nextTab: SettingsTab = 'general') {
		typeMenuOpen = false;
		sortMenuOpen = false;
		shortcutOverlayOpen = false;
		toast = '';
		if (toastTimer !== null) {
			clearTimeout(toastTimer);
			toastTimer = null;
		}
		settingsInitialTab = nextTab;
		settingsPanelOpen = true;
	}

	function closeSettingsPanel() {
		settingsPanelOpen = false;
		// 面板关闭后把焦点交还给搜索框——面板打开期间焦点在面板内
		// （见 SettingsPanel 组件顶部注释），关闭动作不该让用户还要再点
		// 一下才能继续打字，跟呼出浮窗时 focusAndSelectAll 是同一个诉求。
		inputEl?.focus();
	}

	function selectRootScope(_rootPath: string, label: string) {
		const prefix = buildPathFilterQuery(label);
		if (!prefix) return;
		query = prefix;
		tick().then(() => {
			if (!inputEl) return;
			inputEl.focus();
			const len = inputEl.value.length;
			inputEl.setSelectionRange(len, len);
		});
	}

	/**
	 * Settings is a window-level action, not a search-input action. Keeping this
	 * handler above the focused control means Ctrl+, still works after the user
	 * clicks a result, the preview pane, the divider, or any other blank area.
	 * `code` also covers keyboard layouts/IMEs whose localized `key` is not `,`.
	 */
	function handleWindowKeydown(e: KeyboardEvent) {
		// Dialogs and menus handle Escape first. Only unhandled events reach this
		// fallback, including focus restored to the preview button after a viewer.
		if (e.defaultPrevented || e.isComposing) return;
		const zoomAction = resolveZoomShortcutAction(e);
		if (zoomAction !== null && !shortcutOverlayOpen && !document.querySelector('dialog[open]')) {
			e.preventDefault();
			const target =
				zoomAction === 'reset'
					? DEFAULT_UI_SCALE
					: stepUiScale(uiScale, zoomAction === 'in' ? 1 : -1);
			void applyUiScale(target, !settingsPanelOpen);
			return;
		}
		if (e.key === 'Escape') {
			e.preventDefault();
			if (inspectModal) inspectModal = null;
			else if (shortcutOverlayOpen) shortcutOverlayOpen = false;
			else if (settingsPanelOpen) closeSettingsPanel();
			else if (typeMenuOpen || sortMenuOpen) closeMenus();
			else api.hideWindow().catch((err) => console.error('hideWindow failed', err));
			return;
		}
		if (e.key === 'F11') {
			e.preventDefault();
			void toggleMaximized();
			return;
		}
		if (
			e.target !== inputEl &&
			!shortcutOverlayOpen &&
			!settingsPanelOpen &&
			!typeMenuOpen &&
			!sortMenuOpen
		) {
			if (e.altKey && !e.ctrlKey && !e.metaKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
				e.preventDefault();
				stepPreviewWindow(e.key === 'ArrowDown' ? 1 : -1);
				return;
			}
			if (e.ctrlKey && e.shiftKey && e.key === 'Enter' && selectedHit) {
				e.preventDefault();
				flashShortcutKey('open');
				void openSelectedAtLine();
				return;
			}
		}
		if (!e.ctrlKey || (e.key !== ',' && e.code !== 'Comma')) return;
		e.preventDefault();
		openSettingsPanel();
	}

	/// 空态"添加文件夹"链接：多根索引场景下追加一个根，不动现有内容——跟
	/// pickDirectoryAndRebuild 走的是同一套"实时直播 + 冷报告"UI 节奏
	/// （同一批 dowse://rebuild-progress 事件），唯一区别是调用的命令
	/// （add_root 而不是 rebuild_index）和完成后不整体替换 hasIndex/roots，
	/// 而是照常刷新（roots 会多出这一项）。
	async function pickDirectoryAndAddRoot() {
		const dir = await open({ directory: true, multiple: false, title: t.dialogAddFolder });
		if (!dir || Array.isArray(dir)) return;
		if (!(await api.confirmDriveRootIfNeeded(dir))) return;
		inspectModal = { dir, mode: 'add' };
	}

	async function addRootWithDir(
		dir: string,
		options?: { respectGitignore?: boolean | null; ocrEnabled?: boolean | null }
	) {
		rebuildState = 'rebuilding';
		failedAction = null;
		indexingPhase = 'text';
		indexingStage = 'scanning';
		indexingProcessed = 0;
		indexingTotal = null;
		indexingCurrentFile = '';
		indexingReport = null;
		const reportToken = ++indexingReportToken;
		try {
			const stats = await api.addRoot(dir, options);
			void refreshIndexAndActiveSearch();
			applyOcrPending(stats.ocr_pending);
			indexingReport = {
				indexed: stats.indexed,
				seconds: stats.seconds,
				skippedOversize: stats.skipped_oversize
			};
			setTimeout(() => {
				if (reportToken !== indexingReportToken) return;
				rebuildState = 'idle';
				indexingReport = null;
			}, 1800);
		} catch (err) {
			failedAction = 'add-root';
			rebuildState = 'error';
			rebuildError = String(err);
			indexingPhase = 'idle';
			void refreshIndexStatus();
		}
	}

	function insertQuerySnippet(snippet: string) {
		query = snippet;
		tick().then(() => {
			if (!inputEl) return;
			inputEl.focus();
			const len = inputEl.value.length;
			inputEl.setSelectionRange(len, len);
		});
	}

	function persistHistory(next: string[]) {
		historyRevision += 1;
		history = next;
		saveLocalHistory(next);
		api.setSearchHistory(next).catch(() => {});
	}

	/// 记一次搜索历史：只在用户明确要"打开"某条结果的时刻调用（openSelected/
	/// revealSelected/showContextMenu），不在击键或结果刷新时调用——那会把
	/// 历史刷满中间态。当前查询词为空时不记（没有词可记）。
	function recordSearchHistory() {
		if (query.trim().length === 0) return;
		persistHistory(applyRecordHistory(history, query));
	}

	function openSelected() {
		if (!selectedHit) return;
		recordSearchHistory();
		api.openFile(selectedHit.path).catch((err) => showToast(t.toastOpenFailed(String(err))));
	}

	function openAtLine(path: string, line: number | null) {
		recordSearchHistory();
		api
			.openFileAtLine(path, line)
			.catch((err) => showToast(t.toastOpenFailed(String(err))));
	}

	async function openSelectedAtLine() {
		const hit = selectedHit;
		if (!hit) return;
		const targetPath = hit.path;
		const currentQuery = query;
		let line: number | null = currentPreviewWindow?.line ?? hit.first_line ?? null;
		if (
			line === null &&
			(previewLoading || hit.path !== lastPreviewPath) &&
			currentQuery.trim().length > 0
		) {
			try {
				const fresh = await api.preview(targetPath, currentQuery);
				line = fresh?.windows?.[0]?.line ?? null;
			} catch {
				// Fall back to line = null so open_file_at_line still opens the file.
			}
		}
		openAtLine(targetPath, line);
	}

	function stepPreviewWindow(delta: 1 | -1) {
		if (previewWindows.length <= 1) return;
		activePreviewWindowIdx =
			(activePreviewWindowIdx + delta + previewWindows.length) % previewWindows.length;
	}

	function revealSelected() {
		if (!selectedHit) return;
		recordSearchHistory();
		api.revealInFolder(selectedHit.path).catch((err) => showToast(t.toastRevealFailed(String(err))));
	}

	function copySelectedPath() {
		if (!selectedHit) return;
		api
			.copyText(selectedHit.display_path || selectedHit.path)
			.then(() => showToast(t.toastPathCopied))
			.catch(() => showToast(t.toastCopyFailed));
	}

	function togglePinned() {
		pinned = !pinned;
		api.setPinned(pinned).catch((err) => console.error('setPinned failed', err));
	}

	async function toggleMaximized() {
		try {
			maximized = await api.toggleMaximize();
		} catch (err) {
			console.error('toggleMaximize failed', err);
		}
	}

	function showContextMenu(i: number) {
		selectedIndex = i;
		const hit = hits[i];
		if (!hit) return;
		// 右键菜单的具体动作（打开/定位/复制路径）是 Rust 侧原生处理的
		// （context_menu.rs::handle_context_menu_event），前端拿不到"选中了
		// 哪一项"的回调；退而在弹出菜单的这一刻记录，近似"用户对这条结果
		// 表达了打开/定位的意图"——唯一的误差是"仅复制路径"也会计入历史，
		// 可接受（历史本身就是去重+faint 展示，不是精确审计）。
		recordSearchHistory();
		api.showResultContextMenu(hit.path).catch((err) => console.error('showResultContextMenu failed', err));
	}

	/// 历史条目被选中（Enter 或鼠标点击）：填入查询词并让已有的搜索 $effect
	/// 接管防抖+发起搜索，这里不用重复实现一遍。
	function selectHistoryEntry(q: string) {
		query = q;
		inputEl?.focus();
	}

	function removeHistoryAt(index: number) {
		const target = history[index];
		if (target === undefined) return;
		persistHistory(applyRemoveHistoryEntry(history, target));
	}

	function clearAllHistory() {
		persistHistory([]);
	}

	function closeMenus() {
		typeMenuOpen = false;
		sortMenuOpen = false;
	}

	function openTypeMenu() {
		sortMenuOpen = false;
		typeMenuOpen = !typeMenuOpen;
		typeMenuIndex = Math.max(
			0,
			TYPE_OPTIONS.findIndex((o) => o.value === extGroup)
		);
	}

	function openSortMenu() {
		typeMenuOpen = false;
		sortMenuOpen = !sortMenuOpen;
		sortMenuIndex = Math.max(
			0,
			SORT_OPTIONS.findIndex((o) => o.value === sortOption)
		);
	}

	function handleKeydown(e: KeyboardEvent) {
		// 速查浮层打开期间，主输入完全不响应——任意键都只用来关掉浮层，
		// 不会漏进搜索框变成一个字符，也不会触发下面任何快捷键分支。
		if (inspectModal) {
			e.preventDefault();
			if (e.key === 'Escape') inspectModal = null;
			return;
		}
		if (shortcutOverlayOpen) {
			e.preventDefault();
			shortcutOverlayOpen = false;
			return;
		}
		// 设置面板打开期间的保险丝：正常情况下 DOM 焦点在面板内、本处理器
		// （绑在 .search-input 上）根本不会触发。但焦点转移可能落空——比如
		// 字段还在 loading disabled 态、或未来某个改动打断了聚焦时机——那时
		// 绝不能让按键漏进面板背后的搜索 UI：Esc 只关面板（不是藏整个窗口），
		// 其余按键一律吞掉。改键捕获态的 Esc 由面板自己（stopPropagation）先
		// 行拦截，走不到这里，所以这里的 Esc 只会是"关面板"语义。
		if (settingsPanelOpen) {
			e.preventDefault();
			if (e.key === 'Escape') {
				closeSettingsPanel();
			}
			return;
		}
		if (e.ctrlKey && e.key === '/') {
			e.preventDefault();
			closeMenus();
			shortcutOverlayOpen = true;
			return;
		}

		// Ctrl+P / Ctrl+S 开关类型/排序菜单，Ctrl+D 切换图钉——都不进底部快捷键
		// 提示条（保持底部简洁），只在这份速查浮层里能查到。两个下拉菜单互斥：
		// 开一个就关另一个。
		if (e.ctrlKey && e.key.toLowerCase() === 'p') {
			e.preventDefault();
			openTypeMenu();
			return;
		}
		if (e.ctrlKey && e.key.toLowerCase() === 's') {
			e.preventDefault();
			openSortMenu();
			return;
		}
		if (e.ctrlKey && e.key.toLowerCase() === 'd') {
			e.preventDefault();
			togglePinned();
			return;
		}
		// 菜单打开时，↑↓/Enter/Esc 转去控制菜单本身，不透传给下面的结果列表
		// 导航——避免同一次按键既翻结果又翻菜单项。
		if (typeMenuOpen || sortMenuOpen) {
			const options = typeMenuOpen ? TYPE_OPTIONS : SORT_OPTIONS;
			let index = typeMenuOpen ? typeMenuIndex : sortMenuIndex;
			if (e.key === 'ArrowDown') {
				e.preventDefault();
				index = Math.min(index + 1, options.length - 1);
			} else if (e.key === 'ArrowUp') {
				e.preventDefault();
				index = Math.max(index - 1, 0);
			} else if (e.key === 'Enter') {
				e.preventDefault();
				const picked = options[index].value;
				if (typeMenuOpen) extGroup = picked as ExtGroup;
				else sortOption = picked as SortOption;
				closeMenus();
				return;
			} else if (e.key === 'Escape') {
				e.preventDefault();
				closeMenus();
				return;
			} else {
				return;
			}
			if (typeMenuOpen) typeMenuIndex = index;
			else sortMenuIndex = index;
			return;
		}

		// 历史条目导航：只在输入框为空且有历史时生效（historyMode）。查询非空
		// 时 hits 才可能非空，两套 ↑↓/Enter 天然互斥，不会抢键。Delete 删除
		// 选中条目——不影响 Backspace，输入框这时本来就是空的，Backspace
		// 依旧是正常的编辑行为。
		if (historyMode) {
			if (e.key === 'ArrowDown') {
				e.preventDefault();
				historyIndex = Math.min(historyIndex + 1, history.length - 1);
				return;
			}
			if (e.key === 'ArrowUp') {
				e.preventDefault();
				historyIndex = Math.max(historyIndex - 1, 0);
				return;
			}
			if (e.key === 'Enter') {
				e.preventDefault();
				selectHistoryEntry(history[historyIndex]);
				return;
			}
			if (e.key === 'Delete') {
				e.preventDefault();
				removeHistoryAt(historyIndex);
				return;
			}
		}

		if (e.key === 'Escape') {
			e.preventDefault();
			api.hideWindow().catch((err) => console.error('hideWindow failed', err));
			return;
		}
		if (e.altKey && !e.ctrlKey && !e.metaKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
			e.preventDefault();
			stepPreviewWindow(e.key === 'ArrowDown' ? 1 : -1);
			return;
		}
		if (e.key === 'ArrowDown') {
			e.preventDefault();
			if (hits.length > 0 && selectedIndex === hits.length - 1 && pageIndex + 1 < totalPages) {
				goToPage(pageIndex + 1);
			} else if (hits.length > 0) {
				selectedIndex = Math.min(selectedIndex + 1, hits.length - 1);
			}
			return;
		}
		if (e.key === 'ArrowUp') {
			e.preventDefault();
			if (hits.length > 0 && selectedIndex === 0 && pageIndex > 0) {
				goToPage(pageIndex - 1, 'last');
			} else if (hits.length > 0) {
				selectedIndex = Math.max(selectedIndex - 1, 0);
			}
			return;
		}
		if (e.key === 'Enter') {
			e.preventDefault();
			if (e.ctrlKey && e.shiftKey) {
				flashShortcutKey('open');
				if (selectedHit) {
					void openSelectedAtLine();
				}
			} else if (e.ctrlKey) {
				flashShortcutKey('reveal');
				revealSelected();
			} else {
				flashShortcutKey('open');
				openSelected();
			}
			return;
		}
		if (e.key.toLowerCase() === 'c' && e.ctrlKey) {
			// 输入框里有正在编辑的文本选区时，让浏览器按正常复制处理，
			// 不要抢用户的编辑操作。
			const hasTextSelection =
				inputEl && inputEl.selectionStart !== null && inputEl.selectionStart !== inputEl.selectionEnd;
			if (!hasTextSelection && selectedHit) {
				e.preventDefault();
				flashShortcutKey('copy');
				copySelectedPath();
			}
		}
	}

	function focusAndSelectAll() {
		inputEl?.focus();
		inputEl?.select();
	}

	// 呼出瞬间的光标手感：一根装饰性的竖条从 0 高度弹到全高，跟输入框呼出
	// 动画同一时刻起播。呼出时上次查询词会被全选（focusAndSelectAll），
	// 原生光标本来就被选区盖住看不见，这根竖条负责传达"已经就绪、可以打字
	// 了"的瞬时反馈；短暂停留后自己收回去，交回给原生光标，不留一根常驻的
	// 假光标在那里。
	function playCaretFlourish() {
		if (!caretFlourishEl) return;
		animate(
			caretFlourishEl,
			{ height: ['0px', '20px'] },
			{ type: 'spring', bounce: 0.15, duration: 0.1 }
		).then(() => {
			if (!caretFlourishEl) return;
			animate(caretFlourishEl, { height: '0px' }, { duration: 0.08, ease: 'easeIn', delay: 0.1 });
		});
	}

	/// 呼出延迟性能埋点：`dowse://shown` 事件到这里只说明 Rust 侧调用过
	/// `window.show()`，不代表前端这一帧已经真正绘制上屏——用双重
	/// requestAnimationFrame 确认至少完成一次绘制之后再回报给 Rust 侧，
	/// Rust 那边拿热键回调进入的单调时钟算差值打日志（见 perf.rs）。非
	/// 热键触发的显示（托盘点击等）Rust 侧没有起始时刻可算，命令内部会
	/// 静默跳过，这里不需要关心那个区分。
	function reportShownPerf() {
		requestAnimationFrame(() => {
			requestAnimationFrame(() => {
				api.reportShownPerf().catch(() => {
					// 失败安全：埋点不能影响呼出主流程。
				});
			});
		});
	}

	// 鼠标点了 .controls（两个下拉 + 图钉）以外的地方就收起菜单——两个下拉
	// 平时几乎不占视觉存在感，不能指望用户记得回来点一下 trigger 才能关掉。
	function handleDocumentClick(e: MouseEvent) {
		if (!typeMenuOpen && !sortMenuOpen) return;
		if (controlsEl && e.target instanceof Node && controlsEl.contains(e.target)) return;
		closeMenus();
	}

	// 无边框窗口没有系统标题栏。搜索行的空白处充当拖动区域，但输入框、按钮
	// 和菜单保留原本的点击行为，避免用户选文字或点筛选器时把窗口拖走。
	function handleWindowDrag(e: MouseEvent) {
		if (e.button !== 0 || e.detail > 1 || maximized) return;
		const target = e.target;
		if (!(target instanceof Element)) return;
		if (target.closest('input, button, [role="button"], [role="menu"], [data-no-window-drag]')) return;
		getCurrentWindow()
			.startDragging()
			.catch((err) => console.error('startDragging failed', err));
	}

	function handleWindowTitleDblClick(e: MouseEvent) {
		const target = e.target;
		if (!(target instanceof Element)) return;
		if (target.closest('input, button, [role="button"], [role="menu"], [data-no-window-drag]')) return;
		void toggleMaximized();
	}

	type ResizeDirection =
		| 'North'
		| 'NorthEast'
		| 'East'
		| 'SouthEast'
		| 'South'
		| 'SouthWest'
		| 'West'
		| 'NorthWest';

	// 无边框窗口也没有系统边框命中区。四边和四角各放一个透明热区，交给
	// Tauri 启动原生窗口缩放；这样鼠标离开 WebView 后仍由 Windows 接管拖动。
	function handleWindowResize(e: MouseEvent, direction: ResizeDirection) {
		if (e.button !== 0) return;
		e.preventDefault();
		e.stopPropagation();
		getCurrentWindow()
			.startResizeDragging(direction)
			.catch((err) => console.error('startResizeDragging failed', err));
	}

	function syncResultsWidth() {
		if (!bodyEl) return;
		resultsWidth = splitWidthFromRatio(bodyEl.clientWidth, splitRatio);
	}

	function updateSplitFromPointer(clientX: number) {
		if (!bodyEl) return;
		const rect = bodyEl.getBoundingClientRect();
		const desired = clientX - rect.left - SPLIT_DIVIDER_WIDTH / 2;
		resultsWidth = clampSplitWidth(rect.width, desired);
		splitRatio = splitRatioFromWidth(rect.width, resultsWidth);
	}

	function persistSplitRatio() {
		try {
			localStorage.setItem(SPLIT_RATIO_KEY, String(splitRatio));
		} catch {
			// localStorage 不可用时只保留本次会话宽度，拖动本身仍然可用。
		}
	}

	function handleDividerPointerDown(e: PointerEvent) {
		if (e.button !== 0) return;
		e.preventDefault();
		const divider = e.currentTarget as HTMLInputElement;
		divider.setPointerCapture(e.pointerId);
		splitResizing = true;
		document.body.classList.add('split-resizing');
		updateSplitFromPointer(e.clientX);
	}

	function handleDividerPointerMove(e: PointerEvent) {
		if (!splitResizing) return;
		updateSplitFromPointer(e.clientX);
	}

	function finishDividerResize(e: PointerEvent) {
		if (!splitResizing) return;
		const divider = e.currentTarget as HTMLInputElement;
		if (divider.hasPointerCapture(e.pointerId)) divider.releasePointerCapture(e.pointerId);
		splitResizing = false;
		document.body.classList.remove('split-resizing');
		persistSplitRatio();
	}

	function handleDividerKeydown(e: KeyboardEvent) {
		if (!bodyEl) return;
		let nextWidth = resultsWidth;
		if (e.key === 'ArrowLeft') nextWidth -= 20;
		else if (e.key === 'ArrowRight') nextWidth += 20;
		else if (e.key === 'Home') nextWidth = 0;
		else if (e.key === 'End') nextWidth = bodyEl.clientWidth;
		else return;

		e.preventDefault();
		resultsWidth = clampSplitWidth(bodyEl.clientWidth, nextWidth);
		splitRatio = splitRatioFromWidth(bodyEl.clientWidth, resultsWidth);
		persistSplitRatio();
	}

	onMount(() => {
		try {
			splitRatio = normalizeSplitRatio(localStorage.getItem(SPLIT_RATIO_KEY));
		} catch {
			splitRatio = DEFAULT_SPLIT_RATIO;
		}
		syncResultsWidth();
		const splitResizeObserver = new ResizeObserver(syncResultsWidth);
		if (bodyEl) splitResizeObserver.observe(bodyEl);

		const historyBootRev = historyRevision;
		api
			.getSearchHistory()
			.then((backend) => {
				if (historyRevision !== historyBootRev) return;
				if (Array.isArray(backend)) {
					history = backend;
					saveLocalHistory(backend);
				} else {
					history = loadLocalHistory();
				}
			})
			.catch(() => {
				if (historyRevision === historyBootRev) {
					history = loadLocalHistory();
				}
			});
		refreshIndexStatus();
		// 窗口挂载时也拉一次进度快照——覆盖"托盘触发的建索引正在跑，浮窗这时
		// 才第一次打开"的场景，不用等下一条事件才能看到活的进度。
		refreshIndexingStatus();
		focusAndSelectAll();

		api
			.getConfig()
			.then((cfg) => {
				setLayoutLabels(cfg?.key_labels);
				if (cfg?.hotkey) hotkeyLabel = formatHotkey(cfg.hotkey);
				if (typeof cfg?.pinned === 'boolean') pinned = cfg.pinned;
				if (typeof cfg?.ui_scale === 'number') uiScale = normalizeUiScale(cfg.ui_scale);
			})
			.catch(() => {
				api.getHotkey().then((raw) => {
					hotkeyLabel = formatHotkey(raw);
				});
			});
		api
			.getRecommendedDirs()
			.then((dirs) => {
				if (Array.isArray(dirs)) recommendedDirs = dirs;
			})
			.catch(() => {});
		api
			.detectLineEditor()
			.then((name) => {
				lineEditor = name ?? null;
			})
			.catch(() => {});
		api
			.isMaximized()
			.then((val) => {
				maximized = Boolean(val);
			})
			.catch(() => {});

		let saveSizeTimer: ReturnType<typeof setTimeout> | null = null;
		const handleWindowSizeChange = () => {
			if (saveSizeTimer !== null) clearTimeout(saveSizeTimer);
			saveSizeTimer = setTimeout(() => {
				saveSizeTimer = null;
				api
					.isMaximized()
					.then((isMax) => {
						maximized = Boolean(isMax);
						if (!maximized) return api.saveWindowSize();
					})
					.catch(() => {});
			}, 350);
		};
		window.addEventListener('resize', handleWindowSizeChange);

		document.addEventListener('click', handleDocumentClick);

		const unlistenShown = listen('dowse://shown', () => {
			refreshIndexStatus();
			api
				.isMaximized()
				.then((val) => {
					maximized = Boolean(val);
				})
				.catch(() => {});
			// 窗口重新唤出时必须能看到活的进度，不能是呼出前那一刻的旧快照，
			// 更不能是空白——建索引期间反复隐藏/唤出窗口是这套进度视图的
			// 核心验收场景（症状 2/3）。
			refreshIndexingStatus();
			focusAndSelectAll();
			playCaretFlourish();
			closeMenus();
			reportShownPerf();
		});
		const unlistenOpenSettings = listen<string | null>('dowse://open-settings', (evt) => {
			const next: SettingsTab =
				evt.payload === 'rules' || evt.payload === 'mcp' ? evt.payload : 'general';
			openSettingsPanel(next);
		});
		const unlistenRebuildDone = listen<number>('dowse://rebuild-done', (evt) => {
			if (rebuildState === 'error') {
				rebuildState = 'idle';
				rebuildError = '';
				failedAction = null;
			}
			void refreshIndexAndActiveSearch();
			// 托盘触发的重建（"重建索引"/"更改索引文件夹…"）没有走本地的
			// pickDirectoryAndRebuild，指望这里补一次快照拉取，好在窗口这时
			// 恰好开着的话立刻接上 OCR 阶段的进度条，不用等下一条事件。
			refreshIndexingStatus();
			showToast(t.toastRebuildDone(evt.payload));
		});
		const unlistenRebuildError = listen<string>('dowse://rebuild-error', (evt) => {
			refreshIndexingStatus();
			showToast(t.toastRebuildFailed(evt.payload));
		});
		// 托盘"移除"文件夹的成功回执——移除没有"收录数"可言，走独立事件而不是
		// 复用 dowse://rebuild-done（那个的 toast 文案是"收录 N 个文件"，套用
		// 到移除操作上语义是反的）。
		const unlistenRootRemoved = listen<number>('dowse://root-removed', (evt) => {
			if (rebuildState === 'error') {
				rebuildState = 'idle';
				rebuildError = '';
				failedAction = null;
			}
			void refreshIndexAndActiveSearch();
			showToast(t.toastFolderRemoved(evt.payload));
		});
		// 建索引"实时直播"：全程监听，不只在 rebuildState === 'rebuilding' 时才挂——
		// 事件只在 rebuild_index 命令执行期间才会发出，不重建时这个监听器闲置无害。
		const unlistenRebuildProgress = listen<IndexProgress>('dowse://rebuild-progress', (evt) => {
			applyIndexingEvent({ type: 'text-progress', progress: evt.payload });
		});
		// 终态跟 progress 走同一条 Tauri 事件通道，必定排在本轮最后一条进度之后。
		// 这层兜底覆盖 invoke 已返回、迟到 progress 又把界面写回 text 的竞争，
		// 避免完成报告永久遮住后台已经拿到的搜索结果（Issue #28）。
		const unlistenIndexingSettled = listen<IndexingSnapshot>(
			'dowse://indexing-settled',
			(evt) => applyIndexingEvent({ type: 'snapshot', snapshot: evt.payload })
		);
		// OCR 队列消化进度：payload 是这一刻队列里还剩多少张待处理——
		// 症状 3 的修复核心，v0.6.1 之前这行字是重建完成那一刻的静态快照，
		// 从不刷新；现在跟着 OCR worker 每个 flush 批次持续推送、持续下降。
		const unlistenOcrProgress = listen<number>('dowse://ocr-progress', (evt) => {
			applyOcrPending(evt.payload);
		});
		const unlistenSyncProgress = listen<SyncProgress | null>('dowse://sync-progress', (evt) => {
			syncProgress = evt.payload;
		});

		return () => {
			if (saveSizeTimer !== null) clearTimeout(saveSizeTimer);
			if (pressedActionTimer !== null) clearTimeout(pressedActionTimer);
			if (toastTimer !== null) clearTimeout(toastTimer);
			window.removeEventListener('resize', handleWindowSizeChange);
			splitResizeObserver.disconnect();
			document.body.classList.remove('split-resizing');
			document.removeEventListener('click', handleDocumentClick);
			unlistenShown.then((f) => f());
			unlistenOpenSettings.then((f) => f());
			unlistenRebuildDone.then((f) => f());
			unlistenRebuildError.then((f) => f());
			unlistenRootRemoved.then((f) => f());
			unlistenRebuildProgress.then((f) => f());
			unlistenIndexingSettled.then((f) => f());
			unlistenOcrProgress.then((f) => f());
			unlistenSyncProgress.then((f) => f());
		};
	});
</script>

<svelte:window onkeydown={handleWindowKeydown} />

<div class="panel" class:maximized>
	{#if !maximized}
		{#each [
			['North', 'n'],
			['NorthEast', 'ne'],
			['East', 'e'],
			['SouthEast', 'se'],
			['South', 's'],
			['SouthWest', 'sw'],
			['West', 'w'],
			['NorthWest', 'nw']
		] as resizeHandle}
			<!-- svelte-ignore a11y_no_static_element_interactions: these transparent edges expose the native OS resize gesture for a frameless window -->
			<div
				class="window-resize-handle window-resize-{resizeHandle[1]}"
				onmousedown={(e) => handleWindowResize(e, resizeHandle[0] as ResizeDirection)}
				aria-hidden="true"
			></div>
		{/each}
	{/if}
	<!-- svelte-ignore a11y_no_static_element_interactions: the blank title area maps to the native OS window-drag gesture; interactive descendants are excluded in handleWindowDrag -->
	<div class="search-row" onmousedown={handleWindowDrag} ondblclick={handleWindowTitleDblClick}>
		<svg class="search-icon" width="18" height="18" viewBox="0 0 18 18" fill="none" aria-hidden="true">
			<circle cx="8" cy="8" r="5.4" stroke="currentColor" stroke-width="1.4" />
			<path d="M12.2 12.2 16 16" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" />
		</svg>
		<div class="input-wrap">
			<input
				bind:this={inputEl}
				type="text"
				class="search-input"
				placeholder={t.searchPlaceholder}
				bind:value={query}
				onkeydown={handleKeydown}
				autocomplete="off"
				spellcheck="false"
			/>
			<span class="caret-flourish" bind:this={caretFlourishEl} aria-hidden="true"></span>
		</div>
		<div class="controls" bind:this={controlsEl}>
			<GhostDropdown
				idleLabel={t.filterIdleLabel}
				options={TYPE_OPTIONS}
				value={extGroup}
				defaultValue="all"
				open={typeMenuOpen}
				bind:activeIndex={typeMenuIndex}
				onselect={(v) => {
					extGroup = v as ExtGroup;
					closeMenus();
				}}
				ontoggle={openTypeMenu}
			/>
			<GhostDropdown
				idleLabel={t.sortIdleLabel}
				options={SORT_OPTIONS}
				value={sortOption}
				defaultValue="relevance"
				open={sortMenuOpen}
				bind:activeIndex={sortMenuIndex}
				onselect={(v) => {
					sortOption = v as SortOption;
					closeMenus();
				}}
				ontoggle={openSortMenu}
			/>
			<PinButton {pinned} onclick={togglePinned} />
			<MaximizeButton {maximized} onclick={toggleMaximized} />
			<SettingsButton onclick={() => openSettingsPanel('general')} />
		</div>
	</div>

	<div
		class="body"
		class:has-results={!showGuidance}
		bind:this={bodyEl}
		style={`--results-width: ${resultsWidth > 0 ? `${resultsWidth}px` : '58%'}`}
	>
		{#if showGuidance}
			<EmptyState
				kind={guidanceKind}
				{query}
				{numDocs}
				errorMessage={rebuildError}
				errorPrimaryAction={errorRecovery.primary}
				canDismissError={errorRecovery.canDismiss}
				{indexingStage}
				{indexingProcessed}
				{indexingTotal}
				{indexingCurrentFile}
				{indexingReport}
				{indexingPhase}
				ocrPending={ocrRemaining}
				{extGroup}
				{roots}
				{recommendedDirs}
				{history}
				{historyIndex}
				onpick={pickDirectoryAndRebuild}
				onpickrecommended={(dir) => {
					inspectModal = { dir, mode: 'rebuild' };
				}}
				onaddfolder={pickDirectoryAndAddRoot}
				onretryrebuild={rebuildCurrentIndex}
				ondismisserror={dismissRebuildError}
				onselecthistory={selectHistoryEntry}
				onhoverhistory={(i) => (historyIndex = i)}
				onclearhistory={clearAllHistory}
				onselectroot={selectRootScope}
				oninsertquery={insertQuerySnippet}
				onresetextgroup={() => {
					extGroup = 'all';
					inputEl?.focus();
				}}
				onopensettings={(tab) => openSettingsPanel(tab ?? 'general')}
			/>
		{:else}
			<div class="results">
				<div class="results-heading">
					<span class="results-meta">
						<span>{t.resultsPrefix}<AnimatedNumber value={totalHits} />{t.resultsSuffix}</span>
						{#if lastSearchMs !== null}
							<span class="search-ms">· {Math.round(lastSearchMs)}ms</span>
						{/if}
					</span>
					{#if totalPages > 1}
						<nav class="pagination" class:pending={searchPending} aria-label={t.pageStatus(pageIndex + 1, totalPages)}>
							<button
								type="button"
								aria-label={t.previousPage}
								disabled={pageIndex === 0 || searchPending}
								onclick={() => goToPage(pageIndex - 1)}
							>
								<svg viewBox="0 0 16 16" aria-hidden="true"><path d="m10 3-5 5 5 5" /></svg>
								<span class="tooltip" aria-hidden="true">{t.previousPage}</span>
							</button>
							<span class="page-number" aria-live="polite">{pageIndex + 1} / {totalPages}</span>
							<button
								type="button"
								aria-label={t.nextPage}
								disabled={pageIndex + 1 >= totalPages || searchPending}
								onclick={() => goToPage(pageIndex + 1)}
							>
								<svg viewBox="0 0 16 16" aria-hidden="true"><path d="m6 3 5 5-5 5" /></svg>
								<span class="tooltip" aria-hidden="true">{t.nextPage}</span>
							</button>
						</nav>
					{/if}
				</div>
				<ResultList
					{hits}
					{selectedIndex}
					{roots}
					onhover={(i) => (selectedIndex = i)}
					onselect={(i) => {
						selectedIndex = i;
						openSelected();
					}}
					oncontextmenu={showContextMenu}
				/>
			</div>
			<input
				type="range"
				class="divider-v"
				class:resizing={splitResizing}
				aria-label={t.resizePreviewPane}
				aria-orientation="vertical"
				min="0"
				max="100"
				value={Math.round(splitRatio * 100)}
				onpointerdown={handleDividerPointerDown}
				onpointermove={handleDividerPointerMove}
				onpointerup={finishDividerResize}
				onpointercancel={finishDividerResize}
				onkeydown={handleDividerKeydown}
			/>
			<div class="preview-col">
				<PreviewPane
					hit={selectedHit}
					segments={isPreviewForSelected ? previewSegments : null}
					windows={isPreviewForSelected ? previewWindows : []}
					activeWindowIdx={isPreviewForSelected ? activePreviewWindowIdx : 0}
					{lineEditor}
					loading={previewLoading || (selectedHit !== null && !isPreviewForSelected)}
					ocrRunning={indexingPhase === 'ocr'}
					onselectwindow={(idx) => (activePreviewWindowIdx = idx)}
					onopenatline={(path, line) => openAtLine(path, line)}
				/>
			</div>
		{/if}
	</div>

	<!-- OCR 回填阶段的常驻进度条：跟 showGuidance 的分支是平级关系，不遮挡
	     搜索结果——文本已经 commit 的内容立刻可搜，图片在后台慢慢识别，
	     这条状态是独立叠加在结果视图之上的，不是替换（症状 4 的验收场景：
	     建索引期间反复搜索必须可用）。 -->
	{#if syncProgress && indexingPhase !== 'text'}
		<IndexingStrip
			badge={t.syncBadge}
			label={syncProgress.root}
			processed={syncProgress.processed}
			total={syncProgress.total}
			suffix={syncProgress.total === null ? t.syncScanned : t.syncWritten}
			hint={syncProgress.stage === 'committing' ? t.syncSaving : ''}
		/>
	{/if}
	{#if indexingPhase === 'ocr'}
		<IndexingStrip
			badge={t.ocrStepBadge}
			label={t.ocrProgressLabel}
			processed={indexingOcrProcessed}
			total={indexingOcrTotal}
			hint={t.ocrBackgroundHint}
		/>
	{/if}

	<ShortcutBar hasSelection={selectedHit !== null} {pressedAction} />

	{#if toast}
		<div
			class="toast"
			in:fly={{ y: 8, duration: 220, easing: easeOutExpo }}
			out:fade={{ duration: 140, easing: easeOutCubic }}
		>{toast}</div>
	{/if}

	{#if shortcutOverlayOpen}
		<ShortcutOverlay hotkey={hotkeyLabel} onclose={() => (shortcutOverlayOpen = false)} />
	{/if}

	{#if settingsPanelOpen}
		<SettingsPanel
			{roots}
			{uiScale}
			initialTab={settingsInitialTab}
			onclose={closeSettingsPanel}
			onuiscalechange={(next) => {
				void applyUiScale(next, false);
			}}
			onrebuild={() => {
				closeSettingsPanel();
				void rebuildCurrentIndex();
			}}
			onrootschanged={(ocrPending) => {
				void refreshIndexAndActiveSearch();
				if (typeof ocrPending === 'number') {
					applyOcrPending(ocrPending);
				}
			}}
			onstoragechanged={() => {
				void refreshIndexAndActiveSearch();
			}}
			onlineeditorchanged={(name) => {
				lineEditor = name;
			}}
		/>
	{/if}

	{#if inspectModal}
		<FolderInspectModal
			dir={inspectModal.dir}
			mode={inspectModal.mode}
			onconfirm={(targetDir, options) => {
				const mode = inspectModal?.mode ?? 'rebuild';
				inspectModal = null;
				if (mode === 'add') {
					void addRootWithDir(targetDir, options);
				} else {
					void rebuildWithDir(targetDir, options);
				}
			}}
			oncancel={() => {
				inspectModal = null;
				inputEl?.focus();
			}}
			onstoragechanged={() => {
				void refreshIndexAndActiveSearch();
			}}
		/>
	{/if}
</div>

<style>
	/* 不透明面板满铺窗口，圆角与原生窗口裁切对齐，顶棱叠 1px 镜面内高光。 */
	.panel {
		position: absolute;
		inset: 0;
		display: flex;
		flex-direction: column;
		background: var(--panel-bg);
		border-radius: var(--radius-window);
		border: 1px solid var(--panel-border);
		box-shadow: var(--panel-inner-rim);
		overflow: hidden;
	}

	.panel.maximized {
		border-radius: 0;
		border: none;
	}

	/* 无边框窗口的原生缩放热区。边 6px、角 12px，角层级更高，既容易命中
	   又只覆盖最外圈；Windows 接管后可持续拖出 WebView 边界。 */
	.window-resize-handle {
		position: absolute;
		z-index: 1000;
	}

	.window-resize-n,
	.window-resize-s {
		left: 12px;
		right: 12px;
		height: 6px;
	}

	.window-resize-e,
	.window-resize-w {
		top: 12px;
		bottom: 12px;
		width: 6px;
	}

	.window-resize-n { top: 0; cursor: n-resize; }
	.window-resize-ne { top: 0; right: 0; cursor: ne-resize; }
	.window-resize-e { right: 0; cursor: e-resize; }
	.window-resize-se { right: 0; bottom: 0; cursor: se-resize; }
	.window-resize-s { bottom: 0; cursor: s-resize; }
	.window-resize-sw { bottom: 0; left: 0; cursor: sw-resize; }
	.window-resize-w { left: 0; cursor: w-resize; }
	.window-resize-nw { top: 0; left: 0; cursor: nw-resize; }

	.window-resize-ne,
	.window-resize-se,
	.window-resize-sw,
	.window-resize-nw {
		width: 12px;
		height: 12px;
	}

	/* 输入区刻意不做"框"——没有边框、没有底色块，大字号裸排；下面这条
	   1px 低对比发丝线才是分隔输入区和结果区的唯一视觉边界，Raycast 同款。 */
	.search-row {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 15px 24px;
		border-bottom: 1px solid var(--search-border);
		flex-shrink: 0;
	}

	.search-icon {
		color: var(--fg-tertiary);
		flex-shrink: 0;
		transition: color 140ms ease-out;
	}

	.search-row:focus-within .search-icon {
		color: var(--accent-strong);
	}

	.input-wrap {
		position: relative;
		flex: 1;
		min-width: 0;
		display: flex;
		align-items: center;
	}

	.search-input {
		flex: 1;
		min-width: 0;
		border: none;
		outline: none;
		background: transparent;
		font-size: 18px;
		font-weight: 400;
		caret-color: var(--accent-caret);
	}

	/* 类型筛选 / 排序器 / 图钉——三个都是默认态"几乎不存在"的幽灵控件，
	   紧贴输入区右侧，跟输入框之间留一点呼吸但不占视觉重量。 */
	.controls {
		display: flex;
		align-items: center;
		gap: 2px;
		flex-shrink: 0;
	}

	.search-input::placeholder {
		color: var(--fg-placeholder);
	}

	/* 装饰性光标：呼出瞬间从 0 高度弹到全高的那一下手感，见 playCaretFlourish。
	   平时高度是 0（不可见），不跟原生光标打架。 */
	.caret-flourish {
		position: absolute;
		left: 0;
		top: 50%;
		width: 2px;
		height: 0px;
		transform: translateY(-50%);
		background: var(--accent-caret);
		border-radius: 1px;
		pointer-events: none;
	}

	.body {
		flex: 1;
		display: flex;
		min-height: 0;
		margin: var(--workspace-inset);
		background: var(--workspace-bg);
		border: var(--workspace-border);
		border-radius: var(--workspace-radius);
		overflow: hidden;
	}

	.body.has-results {
		display: grid;
		grid-template-columns: var(--results-width) 9px minmax(0, 1fr);
	}

	.results {
		min-width: 0;
		display: flex;
		flex-direction: column;
		overflow: hidden;
	}

	/* 区分小标题：只在真的有结果时出现（showGuidance 为假意味着 hits 非空，
	   见 +page.svelte 顶部的 guidanceKind 推导），空态/建索引态走 EmptyState
	   分支，不会渲染到这里。 */
	.results-heading {
		position: relative;
		z-index: 10;
		flex-shrink: 0;
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding: 12px 16px 8px;
		font-size: 11px;
		letter-spacing: 0.04em;
		color: var(--fg-tertiary);
	}

	.results-meta {
		display: inline-flex;
		align-items: baseline;
		gap: 5px;
		min-width: 0;
		white-space: nowrap;
	}

	/* 标题栏毫秒数：不解释、不加图标，比小标题本身再淡一档，等宽数字继承
	   全局 body 的 tabular-nums。刻意不做滚动动画（AnimatedNumber）——
	   每次搜索都变，滚一下反而晃眼，见 +page.svelte 顶部 lastSearchMs 的注释。 */
	.search-ms {
		flex-shrink: 0;
		opacity: 0.7;
		letter-spacing: 0;
	}

	.pagination {
		display: inline-flex;
		align-items: center;
		gap: 1px;
		height: 24px;
		margin: -4px -5px -4px auto;
		letter-spacing: 0;
		transition: opacity 90ms ease-out;
	}

	.pagination.pending {
		opacity: 0.55;
	}

	.pagination button {
		position: relative;
		display: grid;
		place-items: center;
		width: 24px;
		height: 24px;
		padding: 0;
		border: 0;
		border-radius: var(--radius-chip);
		background: transparent;
		color: var(--fg-secondary);
		cursor: default;
		transition:
			background 90ms ease-out,
			color 90ms ease-out,
			opacity 90ms ease-out;
	}

	.pagination button:hover:not(:disabled) {
		background: var(--row-hover);
		color: var(--fg-primary);
	}

	.pagination button:focus-visible {
		outline: 1px solid var(--accent-border);
		outline-offset: -1px;
	}

	.pagination button:disabled {
		opacity: 0.24;
	}

	.pagination .tooltip {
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
		letter-spacing: 0;
		white-space: nowrap;
		opacity: 0;
		transform: translateY(-2px);
		pointer-events: none;
		transition:
			opacity 0.12s ease-out,
			transform 0.12s ease-out;
	}

	.pagination button:hover:not(:disabled) .tooltip,
	.pagination button:focus-visible:not(:disabled) .tooltip {
		opacity: 1;
		transform: translateY(0);
	}

	.pagination svg {
		width: 12px;
		height: 12px;
		fill: none;
		stroke: currentColor;
		stroke-width: 1.5;
		stroke-linecap: round;
		stroke-linejoin: round;
	}

	.page-number {
		min-width: 42px;
		text-align: center;
		font-variant-numeric: tabular-nums;
		color: var(--fg-secondary);
	}

	.divider-v {
		appearance: none;
		position: relative;
		width: 9px;
		min-width: 9px;
		height: 100%;
		padding: 0;
		border: 0;
		background: linear-gradient(
			to right,
			transparent 4px,
			var(--divider) 4px,
			var(--divider) 5px,
			transparent 5px
		);
		cursor: col-resize;
		touch-action: none;
		outline: none;
	}

	.divider-v::-webkit-slider-thumb {
		appearance: none;
		width: 9px;
		height: 100%;
		background: transparent;
		cursor: col-resize;
	}

	.divider-v::after {
		content: '';
		position: absolute;
		left: 3px;
		top: 50%;
		width: 3px;
		height: 26px;
		border-radius: 999px;
		transform: translateY(-50%) scaleY(0.75);
		background: var(--accent-strong);
		opacity: 0;
		pointer-events: none;
		transition:
			opacity 130ms ease-out,
			transform 150ms var(--ease-spring);
	}

	.divider-v:hover::after,
	.divider-v:focus-visible::after,
	.divider-v.resizing::after {
		opacity: 0.75;
		transform: translateY(-50%) scaleY(1);
	}

	.divider-v:hover,
	.divider-v:focus-visible,
	.divider-v.resizing {
		background: linear-gradient(
			to right,
			transparent 4px,
			color-mix(in srgb, var(--accent-strong) 34%, transparent) 4px,
			color-mix(in srgb, var(--accent-strong) 34%, transparent) 5px,
			transparent 5px
		);
	}

	:global(body.split-resizing),
	:global(body.split-resizing *) {
		cursor: col-resize !important;
		user-select: none !important;
	}

	.preview-col {
		flex: 1;
		min-width: 0;
		background: var(--preview-bg);
		overflow: hidden;
	}

	@media (max-width: 560px) {
		.search-row {
			padding: 12px 14px;
			gap: 8px;
		}

		.search-input {
			font-size: 16px;
		}
	}

	.toast {
		position: absolute;
		bottom: 52px;
		left: 50%;
		transform: translateX(-50%);
		background: var(--toast-bg);
		color: var(--toast-fg);
		border: 1px solid var(--toast-border);
		box-shadow: var(--toast-shadow);
		font-size: 12px;
		font-weight: 500;
		padding: 7px 15px;
		border-radius: 999px;
		pointer-events: none;
		z-index: 60;
	}
</style>
