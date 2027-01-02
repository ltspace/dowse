<script lang="ts">
	// 设置面板：Ctrl+, 打开，Esc/点击遮罩关闭。跟主搜索面板同一视觉语言
	// （--panel-bg / --panel-border / --radius-row），不透明卡片，见
	// ShortcutOverlay 同款做法。分两个分区：「通用」（默认停在这里）+「索引规则」
	// （原索引规则三项原样迁入）。
	//
	// 焦点/键盘约定（跟老索引规则面板一致，扩成设置面板后必须继续成立）：
	// 面板里有真实的表单控件（文本框/按钮），用户要能实际打字/按键，所以 DOM
	// 焦点必须真的移进面板——onMount 先聚焦卡片本身（tabindex="-1"，任何时候都
	// 可聚焦），焦点一旦离开搜索框，绑在 `.search-input` 上的全局快捷键处理器
	// 天然就不会再触发，"面板打开期间吞掉其余全局快捷键"是焦点转移的自然结果，
	// 不需要额外拦截逻辑。这里只需自己处理 Esc（面板内按下要能关闭），因为 Esc
	// 不会冒泡到已经失焦的搜索框上。
	//
	// 一个新增的例外是"改键捕获态"：捕获期间 Esc 只退出捕获、不关面板（捕获态
	// 优先），并且捕获处理器 stopPropagation，避免 Esc/组合键冒泡到卡片的关闭
	// 处理器上——详见下面 captureKeydown 的注释。
	//
	// +page.svelte 的 handleKeydown 还留了一条 settingsPanelOpen 保险丝分支：正常
	// 情况下焦点在面板内、那个处理器根本不触发，但万一焦点转移落空，保险丝保证
	// 按键不会漏进面板背后的搜索 UI。扩成设置面板后这套约定原样保留。

	import { onMount, tick } from 'svelte';
	import { open } from '@tauri-apps/plugin-dialog';
	import * as api from '../api';
	import type {
		FolderOptions,
		IndexedRoot,
		IndexRules,
		LangOption,
		LineEditorSettings,
		McpInfo,
		StorageInfo,
		ThemeOption
	} from '../types';
	import { t, LANG_OVERRIDE_KEY } from '../i18n';
	import { applyThemePreference, getThemePreference } from '../theme';
	import { formatHotkey, setLayoutLabels } from '../hotkey';
	import { middleEllipsis } from '../pathTruncate';
	import { buildRootLabels } from '../rootDisplay';
	import { scrollFade } from '../scrollFade';
	import { panelPop, scrimFade, tabSwap } from '../transitions';
	import FolderInspectModal from './FolderInspectModal.svelte';
	import {
		DEFAULT_UI_SCALE,
		MAX_UI_SCALE,
		MIN_UI_SCALE,
		formatUiScalePercent,
		normalizeUiScale,
		stepUiScale
	} from '../uiScale.js';

	const RELEASES_URL = 'https://github.com/ltspace/dowse/releases/latest';

	type SettingsTab = 'general' | 'rules' | 'mcp';

	let {
		roots,
		uiScale = DEFAULT_UI_SCALE,
		initialTab = 'general',
		onclose,
		onuiscalechange,
		onrebuild,
		onrootschanged,
		onstoragechanged,
		onlineeditorchanged
	}: {
		/** 父组件当前已知的已注册索引根列表（初始兜底展示用，挂载后会拉取带文档计数的权威列表）。 */
		roots: string[];
		uiScale?: number;
		initialTab?: SettingsTab;
		onclose: () => void;
		onuiscalechange?: (scale: number) => void;
		/** 保存规则后触发全部已注册目录重建——父组件负责关闭面板并展示全屏实时进度引导层。 */
		onrebuild: () => void;
		/** 面板内增删或单根重建完成后通知父组件刷新索引状态与当前搜索结果。 */
		onrootschanged?: (ocrPending?: number) => void;
		/** 存储位置迁移完成后通知父组件刷新索引状态（根目录/文档数/可用性）。 */
		onstoragechanged?: () => void;
		/** 切换直达行号编辑器后实时通知父组件更新预览区行号跳转胶囊。 */
		onlineeditorchanged?: (activeName: string | null) => void;
	} = $props();

	// 当前分区，默认跟随 initialTab。
	let tab = $state<SettingsTab>('general');
	let tabDir = $state<1 | -1>(1);
	let scrolledTop = $state(false);
	let panelBodyEl: HTMLDivElement | undefined = $state();
	$effect(() => {
		tab = initialTab;
	});
	let tabIndex = $derived(tab === 'general' ? 0 : tab === 'rules' ? 1 : 2);

	let cardEl: HTMLDivElement | undefined = $state();

	// ── 通用区状态（初值从 get_config 拉一次） ──────────────────────────────
	let hotkeyLabel = $state(''); // 展示用（formatHotkey 之后）
	let autostartEnabled = $state(false);
	let theme = $state<ThemeOption>(getThemePreference());
	let lang = $state<LangOption>('auto');
	let langChanged = $state(false); // 改过语言 → 显示"重启后生效"
	let hasCustomWindowPosition = $state(false);
	let windowPosMsg = $state('');

	let normalizedUiScale = $derived(normalizeUiScale(uiScale));
	let uiScaleLabel = $derived(formatUiScalePercent(normalizedUiScale));
	let canZoomOut = $derived(normalizedUiScale > MIN_UI_SCALE + 1e-6);
	let canZoomIn = $derived(normalizedUiScale < MAX_UI_SCALE - 1e-6);
	let isCustomUiScale = $derived(Math.abs(normalizedUiScale - DEFAULT_UI_SCALE) > 1e-6);

	function changeUiScale(next: number) {
		onuiscalechange?.(normalizeUiScale(next));
	}

	// ── 直达行号编辑器状态 ──────────────────────────────────────────────────
	let editorSettings = $state<LineEditorSettings | null>(null);
	let editorSelected = $state('auto');
	let editorCustomPath = $state('');
	let editorMissing = $state(false);
	let editorError = $state('');
	let editorSaving = $state(false);

	let autoDetectedName = $derived(editorSettings?.detected[0]?.name ?? null);
	let detectedMatchesSelection = $derived(
		Boolean(editorSettings?.detected.some((ed) => ed.id === editorSelected))
	);
	let showMissingPresetOption = $derived(
		editorSelected !== 'auto' &&
			editorSelected !== 'system' &&
			editorSelected !== 'custom' &&
			!detectedMatchesSelection
	);

	function customEditorStem(path: string): string {
		const name = path.split(/[\\/]/).pop() ?? path;
		return name.replace(/\.(exe|cmd|bat)$/i, '') || name;
	}

	let customOptionLabel = $derived(
		editorCustomPath
			? t.setEditorCustomNamed(
					editorSelected === 'custom' && editorSettings?.active_name
						? editorSettings.active_name
						: customEditorStem(editorCustomPath)
				)
			: t.setEditorCustom
	);

	function applyEditorSettings(dto: LineEditorSettings | null) {
		editorSettings = dto;
		if (!dto) return;
		editorSelected = dto.selected;
		editorCustomPath = dto.custom_path ?? '';
		editorMissing = dto.selected_missing;
	}

	async function saveLineEditor(
		nextEditor: string,
		customPath: string | null = null,
		prevSelected = editorSelected
	): Promise<boolean> {
		editorSaving = true;
		editorError = '';
		try {
			const res = await api.setLineEditor(nextEditor, customPath);
			applyEditorSettings(res);
			onlineeditorchanged?.(res.active_name ?? null);
			return true;
		} catch (err) {
			editorSelected = prevSelected;
			editorError = t.setEditorSaveFailed(String(err));
			return false;
		} finally {
			editorSaving = false;
		}
	}

	async function pickCustomEditor(prevSelected = editorSelected) {
		if (editorSaving) return;
		const picked = await open({
			directory: false,
			multiple: false,
			title: t.dialogPickEditorExe,
			filters: [{ name: t.dialogEditorFilterName, extensions: ['exe', 'cmd', 'bat'] }]
		});
		if (!picked || Array.isArray(picked)) {
			editorSelected = prevSelected;
			tick().then(() => cardEl?.focus());
			return;
		}
		await saveLineEditor('custom', picked, prevSelected);
		tick().then(() => cardEl?.focus());
	}

	async function handleEditorSelect(e: Event) {
		const selectEl = e.currentTarget as HTMLSelectElement;
		const next = selectEl.value;
		const prev = editorSelected;
		if (next === prev && next !== 'custom') return;
		editorError = '';
		if (next === 'custom') {
			if (!editorCustomPath) {
				editorSelected = next;
				await pickCustomEditor(prev);
				if (editorSelected !== 'custom') {
					selectEl.value = editorSelected;
				}
				return;
			}
			editorSelected = next;
			const ok = await saveLineEditor('custom', null, prev);
			if (!ok) {
				editorError = '';
				await pickCustomEditor(prev);
			}
			if (editorSelected !== 'custom') {
				selectEl.value = editorSelected;
			}
			return;
		}
		editorSelected = next;
		const ok = await saveLineEditor(next, null, prev);
		if (!ok) {
			selectEl.value = editorSelected;
		}
	}

	// ── AI / MCP 与应用版本信息 ─────────────────────────────────────────────
	const MCP_TOOLS = [
		'multi_search',
		'recent_files',
		'search',
		'preview',
		'read_file_chunk',
		'index_status'
	] as const;
	const MCP_PROMPTS = [
		'inspect-latest-screenshot',
		'weekly-work-digest',
		'deep-doc-research'
	] as const;

	let mcpInfo = $state<McpInfo | null>(null);
	let copiedTarget = $state<'claude' | 'json' | 'toml' | null>(null);
	let copyFeedbackTimer: ReturnType<typeof setTimeout> | null = null;

	// ── 多根索引目录管理状态（「索引与规则」顶部） ──────────────────────────
	let indexedRoots = $state<IndexedRoot[]>([]);
	let rootsLoaded = $state(false);
	let rootsLoading = $state(true);
	let rootsBusy = $state(false);
	let rootsMsg = $state('');
	let rootsMsgKind = $state<'info' | 'success' | 'error'>('info');
	let rootFilter = $state('');
	let pendingAddDir = $state<string | null>(null);

	let labeledIndexedRoots = $derived.by(() => {
		const labels = buildRootLabels(indexedRoots.map((r) => r.display_path));
		return indexedRoots.map((root, i) => ({
			...root,
			label: labels[i]?.label ?? root.display_path,
			parent: labels[i]?.parent ?? ''
		}));
	});
	let rootFilterNormalized = $derived(rootFilter.trim().toLowerCase());
	let filteredRoots = $derived(
		rootFilterNormalized === ''
			? labeledIndexedRoots
			: labeledIndexedRoots.filter(
					(r) =>
						r.label.toLowerCase().includes(rootFilterNormalized) ||
						r.display_path.toLowerCase().includes(rootFilterNormalized)
				)
	);

	// ── 索引存储位置状态（Issue #71） ───────────────────────────────────────
	let storageInfo = $state<StorageInfo | null>(null);
	let storageLoading = $state(true);
	let storageMigrating = $state(false);
	let storageMsg = $state('');
	let storageMsgKind = $state<'info' | 'success' | 'error'>('info');

	// ── 改键捕获态 ──────────────────────────────────────────────────────────
	let capturing = $state(false); // 正在等用户按下新组合键
	let pendingCombo = $state<string | null>(null); // 捕到、待确认的组合键（Tauri 格式）
	let pendingLabel = $state(''); // 上面那个的展示形式
	let hotkeyMsg = $state(''); // 提示/错误文案（need-modifier / saved / failed）
	let hotkeyBtnEl: HTMLButtonElement | undefined = $state();
	let confirmBtnEl: HTMLButtonElement | undefined = $state();

	// 只按了修饰键（还没按主键）时的 e.code 集合——捕获时要跳过，继续等主键。
	const MODIFIER_CODES = new Set([
		'ControlLeft',
		'ControlRight',
		'AltLeft',
		'AltRight',
		'ShiftLeft',
		'ShiftRight',
		'MetaLeft',
		'MetaRight',
		'OSLeft',
		'OSRight'
	]);

	// 主题/自启/语言分段控件的选项表。
	const THEME_OPTIONS: { value: ThemeOption; label: string }[] = [
		{ value: 'auto', label: t.setThemeAuto },
		{ value: 'light', label: t.setThemeLight },
		{ value: 'dark', label: t.setThemeDark }
	];
	const LANG_OPTIONS: { value: LangOption; label: string }[] = [
		{ value: 'auto', label: t.setLangAuto },
		{ value: 'zh', label: t.setLangZh },
		{ value: 'en', label: t.setLangEn }
	];
	const ONOFF_OPTIONS = [
		{ value: 'off', label: t.setOff },
		{ value: 'on', label: t.setOn }
	];

	// ── 索引规则区状态（原样迁入） ──────────────────────────────────────────
	function splitList(text: string): string[] {
		return text
			.split(/[,\n]/)
			.map((s) => s.trim())
			.filter(Boolean);
	}

	let excludeDirsText = $state('');
	let excludeExtsText = $state('');
	let extraExtsText = $state('');
	let maxFileMbText = $state<string | number>('20');
	let maxTextFileMbText = $state<string | number | null>('');
	let skipCloudPlaceholders = $state(true);
	let respectGitignore = $state(true);
	let saveEveryMinText = $state<string | number | null>('5');
	/// 空着表示自动（后端存 0）。
	let readThreadsText = $state<string | number | null>('');

	let loading = $state(true);
	let loadError = $state('');
	let saving = $state(false);
	let saved = $state(false);
	let saveError = $state('');

	let effectiveRootCount = $derived(rootsLoaded ? indexedRoots.length : roots.length);
	let canRebuild = $derived(effectiveRootCount >= 1 && !rootsBusy);
	let excludeDirsEl: HTMLTextAreaElement | undefined = $state();

	function applyRules(rules: IndexRules) {
		excludeDirsText = rules.exclude_dirs.join('\n');
		excludeExtsText = (rules.exclude_exts ?? []).join(', ');
		extraExtsText = rules.extra_text_exts.join(', ');
		maxFileMbText = String(rules.max_file_mb);
		maxTextFileMbText =
			rules.max_text_file_mb !== null && rules.max_text_file_mb !== undefined
				? String(rules.max_text_file_mb)
				: '';
		skipCloudPlaceholders = rules.skip_cloud_placeholders ?? true;
		respectGitignore = rules.respect_gitignore ?? true;
		saveEveryMinText = String(rules.save_every_min ?? 5);
		readThreadsText = rules.read_threads ? String(rules.read_threads) : '';
	}

	async function save(): Promise<boolean> {
		saving = true;
		saved = false;
		saveError = '';
		try {
			const raw = Number(maxFileMbText);
			const mb = Number.isFinite(raw) && raw >= 1 ? Math.floor(raw) : 1;
			const trimmedTextMb =
				maxTextFileMbText === null || maxTextFileMbText === undefined
					? ''
					: String(maxTextFileMbText).trim();
			let textMb: number | null = null;
			if (trimmedTextMb !== '') {
				const parsedTextMb = Number(trimmedTextMb);
				if (Number.isFinite(parsedTextMb) && Math.floor(parsedTextMb) > 0) {
					textMb = Math.floor(parsedTextMb);
				}
			}
			// 清空输入框等于恢复默认值；0 是有效值，表示只在最后保存。
			const trimmedSaveMin = String(saveEveryMinText ?? '').trim();
			const parsedSaveMin = Number(trimmedSaveMin);
			const saveMin =
				trimmedSaveMin !== '' && Number.isFinite(parsedSaveMin) && parsedSaveMin >= 0
					? Math.floor(parsedSaveMin)
					: 5;
			const parsedThreads = Math.floor(Number(readThreadsText ?? 0));
			const readThreads = parsedThreads > 0 ? parsedThreads : 0;
			const rules = await api.setRules(
				splitList(excludeDirsText),
				splitList(excludeExtsText),
				splitList(extraExtsText),
				mb,
				textMb,
				skipCloudPlaceholders,
				respectGitignore,
				saveMin,
				readThreads
			);
			applyRules(rules);
			saved = true;
			return true;
		} catch (err) {
			saveError = t.rpSaveFailed(String(err));
			return false;
		} finally {
			saving = false;
		}
	}

	function handleSave() {
		save();
	}

	/// "立即重建"：先保存表单当前值再触发重建——不然点下去重建的还是
	/// 上一次保存的旧规则，跟按钮字面意思（重建"现在看到的"这份规则）不符。
	async function handleSaveAndRebuild() {
		if (!canRebuild) return;
		const ok = await save();
		if (ok) onrebuild();
	}

	// ── 分区切换 ────────────────────────────────────────────────────────────
	function setTab(next: SettingsTab) {
		if (next === tab) return;
		const order = { general: 0, rules: 1, mcp: 2 };
		tabDir = order[next] >= order[tab] ? 1 : -1;
		tab = next;
		scrolledTop = false;
		if (panelBodyEl) panelBodyEl.scrollTop = 0;
		// 切到索引与规则区、且字段已解禁时，保持卡片焦点以吞掉全局快捷键。
		if (next === 'rules' && !loading && effectiveRootCount === 0) {
			tick().then(() => excludeDirsEl?.focus());
		} else {
			tick().then(() => cardEl?.focus());
		}
	}

	// ── 多根索引目录管理 ────────────────────────────────────────────────────
	async function refreshIndexedRoots() {
		rootsLoading = true;
		try {
			const list = await api.listIndexedRoots();
			if (Array.isArray(list)) {
				indexedRoots = list;
				rootsLoaded = true;
			}
		} catch {
			// 保底回退父组件传入的 roots 字符串数组（例如部分单测或旧 mock 环境）。
			if (!rootsLoaded) {
				indexedRoots = roots.map((r) => ({ path: r, display_path: r, doc_count: 0 }));
			}
		} finally {
			rootsLoading = false;
		}
	}

	async function handleAddFolder() {
		if (rootsBusy || storageMigrating) return;
		const dir = await open({ directory: true, multiple: false, title: t.dialogAddFolder });
		if (!dir || Array.isArray(dir)) return;
		if (!(await api.confirmDriveRootIfNeeded(dir))) {
			tick().then(() => cardEl?.focus());
			return;
		}
		pendingAddDir = dir;
	}

	async function confirmAddFolder(
		dir: string,
		options: FolderOptions
	) {
		pendingAddDir = null;
		rootsBusy = true;
		rootsMsg = t.setFolderAdding;
		rootsMsgKind = 'info';
		try {
			const stats = await api.addRoot(dir, options);
			await refreshIndexedRoots();
			void refreshStorageInfo();
			rootsMsg = t.setFolderAdded(stats.indexed.toLocaleString('en-US'));
			rootsMsgKind = 'success';
			onrootschanged?.(stats.ocr_pending);
		} catch (err) {
			rootsMsg = t.toastRebuildFailed(String(err));
			rootsMsgKind = 'error';
		} finally {
			rootsBusy = false;
			tick().then(() => cardEl?.focus());
		}
	}

	async function toggleRootOption(
		root: IndexedRoot,
		field: 'ocr' | 'media_text' | 'gitignore'
	) {
		if (rootsBusy || storageMigrating) return;
		rootsBusy = true;
		rootsMsgKind = 'info';
		try {
			await api.setIndexedRootOptions(root.path, {
				respectGitignore: field === 'gitignore' ? !(root.respect_gitignore ?? true) : null,
				ocrEnabled: field === 'ocr' ? !(root.ocr_enabled ?? true) : null,
				mediaTextEnabled: field === 'media_text' ? !(root.media_text_enabled ?? false) : null
			});
			await refreshIndexedRoots();
			void refreshStorageInfo();
			rootsMsg = field === 'media_text' ? t.setFolderOptSyncing : t.setFolderOptUpdated;
			rootsMsgKind = 'success';
			onrootschanged?.();
		} catch (err) {
			rootsMsg = String(err);
			rootsMsgKind = 'error';
		} finally {
			rootsBusy = false;
			tick().then(() => cardEl?.focus());
		}
	}

	async function handleRebuildSingleRoot(dir: string) {
		if (rootsBusy || storageMigrating) return;
		rootsBusy = true;
		rootsMsg = t.setFolderRebuilding;
		rootsMsgKind = 'info';
		try {
			const stats = await api.rebuildSingleRoot(dir);
			await refreshIndexedRoots();
			void refreshStorageInfo();
			rootsMsg = t.setFolderRebuilt(stats.indexed.toLocaleString('en-US'));
			rootsMsgKind = 'success';
			onrootschanged?.(stats.ocr_pending);
		} catch (err) {
			rootsMsg = t.toastRebuildFailed(String(err));
			rootsMsgKind = 'error';
		} finally {
			rootsBusy = false;
			tick().then(() => cardEl?.focus());
		}
	}

	async function handleRemoveRoot(dir: string) {
		if (rootsBusy || storageMigrating) return;
		rootsBusy = true;
		rootsMsg = t.setFolderRemoving;
		rootsMsgKind = 'info';
		try {
			const stats = await api.removeIndexedRoot(dir);
			await refreshIndexedRoots();
			void refreshStorageInfo();
			rootsMsg = t.setFolderRemoved(stats.removed.toLocaleString('en-US'));
			rootsMsgKind = 'success';
			onrootschanged?.();
		} catch (err) {
			rootsMsg = String(err);
			rootsMsgKind = 'error';
		} finally {
			rootsBusy = false;
			tick().then(() => cardEl?.focus());
		}
	}

	// ── 窗口位置重置与 AI / MCP 操作 ────────────────────────────────────────
	async function handleResetWindowPosition() {
		try {
			await api.resetWindowPosition();
			hasCustomWindowPosition = false;
			windowPosMsg = t.setWindowPosResetDone;
		} catch (err) {
			console.error('resetWindowPosition failed', err);
		} finally {
			tick().then(() => cardEl?.focus());
		}
	}

	async function openReleasesPage() {
		try {
			await api.openExternalUrl(RELEASES_URL);
		} catch (err) {
			console.error('openExternalUrl failed', err);
		}
	}

	async function copyMcpSnippet(target: 'claude' | 'json' | 'toml', text: string) {
		if (!text) return;
		try {
			await api.copyText(text);
			copiedTarget = target;
			if (copyFeedbackTimer !== null) clearTimeout(copyFeedbackTimer);
			copyFeedbackTimer = setTimeout(() => {
				copiedTarget = null;
				copyFeedbackTimer = null;
			}, 1800);
		} catch (err) {
			console.error('copyText failed', err);
		}
	}

	// ── 改键 ────────────────────────────────────────────────────────────────
	function startCapture() {
		hotkeyMsg = '';
		pendingCombo = null;
		pendingLabel = '';
		capturing = true;
		// 聚焦捕获按钮，键盘事件落在它上面。切到捕获态后按钮元素会被替换成
		// 另一个（文案不同），所以等 DOM 更新后再抢焦点。
		tick().then(() => hotkeyBtnEl?.focus());
	}

	function captureKeydown(e: KeyboardEvent) {
		if (!capturing) return;
		e.preventDefault();
		// 关键：stopPropagation 别让 Esc/按键冒泡到卡片的 onkeydown（那个会关
		// 面板）。捕获态下 Esc 只退捕获、不关面板（捕获态优先）。
		e.stopPropagation();
		if (e.key === 'Escape') {
			capturing = false;
			tick().then(() => cardEl?.focus());
			return;
		}
		const code = e.code;
		// 只按了修饰键、或拿不到 code：继续等一个主键。
		if (!code || MODIFIER_CODES.has(code)) return;
		const mods: string[] = [];
		if (e.ctrlKey) mods.push('Ctrl');
		if (e.altKey) mods.push('Alt');
		if (e.shiftKey) mods.push('Shift');
		if (e.metaKey) mods.push('Super'); // Windows 键，Tauri 解析认 SUPER
		if (mods.length === 0) {
			// 主键没配修饰键——不接受，提示后继续捕获（任务要求"须含至少一个
			// 修饰键 + 一个主键"才预览）。
			hotkeyMsg = t.setHotkeyNeedModifier;
			return;
		}
		// 组合键用 e.code 名（KeyK / Backquote / Digit1 …）拼——既是 Tauri 的
		// Shortcut 解析认的 token，也是 formatHotkey 认的输入。进入"预览待确认"态。
		pendingCombo = [...mods, code].join('+');
		pendingLabel = formatHotkey(pendingCombo);
		hotkeyMsg = '';
		capturing = false;
		tick().then(() => confirmBtnEl?.focus());
	}

	function captureBlur() {
		// 焦点离开捕获按钮（还没捕到组合键）就退出捕获态，别留一个"还在捕获
		// 但用户已走开"的幽灵态。已经预览出 pendingCombo 的分支不受影响。
		if (capturing) capturing = false;
	}

	async function confirmHotkey() {
		if (!pendingCombo) return;
		const combo = pendingCombo;
		try {
			await api.setHotkey(combo);
			hotkeyLabel = formatHotkey(combo);
			hotkeyMsg = t.setHotkeySaved;
		} catch (err) {
			// 注册失败（多半被占用）——Rust 侧已回滚到旧键，这里保持旧的
			// hotkeyLabel 不动，只报错。
			hotkeyMsg = t.setHotkeyFailed(String(err));
		} finally {
			pendingCombo = null;
			pendingLabel = '';
			// 确认/取消的按钮消失后焦点会掉到 body，把它收回卡片，保证面板继续
			// 吞掉全局快捷键、Esc 仍能关面板。
			tick().then(() => cardEl?.focus());
		}
	}

	function cancelHotkey() {
		pendingCombo = null;
		pendingLabel = '';
		hotkeyMsg = '';
		capturing = false;
		tick().then(() => cardEl?.focus());
	}

	// ── 自启 / 语言：即存即生效，无"保存"按钮 ────────────────────────
	function pickAutostart(on: boolean) {
		autostartEnabled = on;
		api.setAutostart(on).catch((e) => {
			// 系统拒绝写自启项等——回滚 UI 勾选态，别让面板显示成功了实则没生效。
			autostartEnabled = !on;
			console.error('setAutostart failed', e);
		});
	}

	function pickTheme(next: ThemeOption) {
		if (next === theme) return;
		theme = next;
		applyThemePreference(next);
		api.setTheme(next).catch((e) => console.error('setTheme failed', e));
	}

	function pickLang(next: LangOption) {
		if (next === lang) return;
		lang = next;
		langChanged = true; // 显示"重启后生效"
		api
			.setLang(next)
			.then(() => {
				// 更新启动兜底缓存；重启时根布局仍以 config.lang 为准。
				try {
					localStorage.setItem(LANG_OVERRIDE_KEY, next);
				} catch {
					// localStorage 不可用就算了，config 已经落盘，重启读 config 兜底。
				}
			})
			.catch((e) => console.error('setLang failed', e));
	}

	// ── 索引存储位置迁移与打开 ──────────────────────────────────────────────
	async function refreshStorageInfo() {
		storageLoading = true;
		try {
			storageInfo = await api.getStorageInfo();
		} catch {
			storageInfo = null;
			storageMsg = t.setStorageLoadFailed;
			storageMsgKind = 'error';
		} finally {
			storageLoading = false;
		}
	}

	async function runStorageMigration(targetDir: string | null) {
		if (storageMigrating) return;
		storageMigrating = true;
		storageMsg = t.setStorageMigrating;
		storageMsgKind = 'info';
		try {
			const res = await api.migrateStorage(targetDir);
			storageInfo = res.info;
			if (res.cleanup_warning) {
				storageMsg = t.setStorageMigratedWithWarning(res.cleanup_warning);
				storageMsgKind = 'info';
			} else {
				storageMsg = t.setStorageMigrated(
					t.formatBytes(res.copied_bytes),
					res.had_existing_index
				);
				storageMsgKind = 'success';
			}
			onstoragechanged?.();
			void refreshIndexedRoots();
		} catch (err) {
			storageMsg = t.setStorageMigrateFailed(String(err));
			storageMsgKind = 'error';
		} finally {
			storageMigrating = false;
			tick().then(() => cardEl?.focus());
		}
	}

	async function pickStorageDir() {
		if (storageMigrating) return;
		const dir = await open({ directory: true, multiple: false, title: t.dialogPickStorageFolder });
		if (!dir || Array.isArray(dir)) return;
		await runStorageMigration(dir);
	}

	async function resetStorageDir() {
		if (storageMigrating || !storageInfo?.is_custom) return;
		await runStorageMigration(null);
	}

	async function openCurrentStorageDir() {
		try {
			await api.openStorageDir();
		} catch (err) {
			storageMsg = String(err);
			storageMsgKind = 'error';
		}
	}

	function requestClose() {
		if (storageMigrating || rootsBusy) return;
		onclose();
	}

	// ── 键盘：Esc 关面板（捕获态例外，已在 captureKeydown 里先行拦截） ──────
	function handleKeydown(e: KeyboardEvent) {
		if (e.key === 'Escape') {
			e.preventDefault();
			e.stopPropagation();
			requestClose();
		}
	}

	onMount(() => {
		// 数据回来之前先把焦点占住（卡片 tabindex="-1" 任何时候都可聚焦）——
		// 不能先聚焦文本框：字段 loading 期间 disabled，对 disabled 元素 focus 是
		// no-op，焦点会滞留在背后搜索框上，导致"焦点进面板吞掉全局快捷键"的前提
		// 落空（Esc 甚至会把整个窗口藏掉）。默认停在通用区，本来也不聚焦文本框。
		cardEl?.focus();

		// 通用区初值：拿不到就用默认展示值，不阻塞面板可用。
		api
			.getConfig()
			.then((cfg) => {
				setLayoutLabels(cfg.key_labels);
				hotkeyLabel = formatHotkey(cfg.hotkey);
				autostartEnabled = cfg.autostart_enabled;
				lang = cfg.lang;
				hasCustomWindowPosition = Array.isArray(cfg.window_position);
				if (cfg.theme) {
					theme = cfg.theme;
					applyThemePreference(cfg.theme);
				}
			})
			.catch(() => {
				// 静默：通用区退回默认展示值即可。
			});

		void refreshStorageInfo();
		void refreshIndexedRoots();

		api
			.getLineEditorSettings()
			.then((dto) => {
				applyEditorSettings(dto ?? null);
			})
			.catch(() => {});

		api
			.getMcpInfo()
			.then((info) => {
				if (info) mcpInfo = info;
			})
			.catch(() => {});

		// 索引规则初值（原逻辑）。
		api
			.getRules()
			.then(applyRules)
			.catch(() => {
				loadError = t.rpLoadFailed;
			})
			.finally(() => {
				loading = false;
			});

		return () => {
			if (copyFeedbackTimer !== null) clearTimeout(copyFeedbackTimer);
		};
	});
</script>

<!-- 分段控件片段：开机自启/界面语言共用，避免为
     单处逻辑各写一遍，也不值得拆成独立组件。disabled 时整组置灰。 -->
{#snippet segmented(
	options: { value: string; label: string }[],
	current: string,
	onpick: (v: string) => void,
	disabled: boolean
)}
	{@const activeIdx = Math.max(0, options.findIndex((o) => o.value === current))}
	<div
		class="seg"
		role="group"
		style="--seg-count: {options.length}; --seg-idx: {activeIdx};"
	>
		<span class="seg-pill" aria-hidden="true"></span>
		{#each options as opt (opt.value)}
			<button
				type="button"
				class="seg-btn"
				class:active={opt.value === current}
				{disabled}
				onclick={() => onpick(opt.value)}
			>
				{opt.label}
			</button>
		{/each}
	</div>
{/snippet}

<!-- 遮罩点击关闭，卡片上 stopPropagation 挡住冒泡，交互上等价于"点卡片外面
     才关"。遮罩用 div 而不是 <button> 包一切——面板里是真实表单控件，不能被
     外层按钮抢走点击事件。 -->
<div
	class="scrim"
	role="presentation"
	onclick={requestClose}
	onkeydown={handleKeydown}
	in:scrimFade={{ duration: 200 }}
	out:scrimFade={{ duration: 140 }}
>
	<div
		bind:this={cardEl}
		class="card"
		role="dialog"
		aria-modal="true"
		aria-label={t.setTitle}
		tabindex="-1"
		onclick={(e) => e.stopPropagation()}
		onkeydown={handleKeydown}
		in:panelPop={{ duration: 250, y: 10, start: 0.968 }}
		out:panelPop={{ duration: 150, y: 6, start: 0.978, out: true }}
	>
		<div class="head" class:scrolled={scrolledTop}>
			<div class="tabs" role="tablist" style="--tab-idx: {tabIndex};">
				<span class="tab-pill tab-glider" aria-hidden="true"></span>
				<button
					type="button"
					class="tab"
					class:active={tab === 'general'}
					role="tab"
					aria-selected={tab === 'general'}
					onclick={() => setTab('general')}
				>
					{t.setTabGeneral}
				</button>
				<button
					type="button"
					class="tab"
					class:active={tab === 'rules'}
					role="tab"
					aria-selected={tab === 'rules'}
					onclick={() => setTab('rules')}
				>
					{t.setTabRules}
				</button>
				<button
					type="button"
					class="tab"
					class:active={tab === 'mcp'}
					role="tab"
					aria-selected={tab === 'mcp'}
					onclick={() => setTab('mcp')}
				>
					{t.setTabMcp}
				</button>
			</div>
			<button
				type="button"
				class="close"
				onclick={requestClose}
				disabled={storageMigrating || rootsBusy}
				aria-label={t.setCloseLabel}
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

		<div
			bind:this={panelBodyEl}
			class="panel-body"
			use:scrollFade={{
				topSize: 22,
				bottomSize: 44,
				key: tab,
				onstate: (s) => {
					scrolledTop = s.canScrollTop;
				}
			}}
		>
		{#key tab}
		<div class="tab-pane" in:tabSwap={{ duration: 210, x: tabDir * 10 }}>
		{#if tab === 'general'}
			<!-- 呼出快捷键改键 -->
			<div class="field">
				<span class="field-label">{t.setHotkeyLabel}</span>
				{#if capturing}
					<button
						bind:this={hotkeyBtnEl}
						type="button"
						class="hotkey-btn capturing"
						onkeydown={captureKeydown}
						onblur={captureBlur}
					>
						{t.setHotkeyCapturing}
					</button>
				{:else if pendingCombo}
					<div class="hotkey-row">
						<kbd class="hotkey-chip">{pendingLabel}</kbd>
						<button
							bind:this={confirmBtnEl}
							type="button"
							class="mini-btn primary"
							onclick={confirmHotkey}
						>
							{t.setHotkeyConfirm}
						</button>
						<button type="button" class="mini-btn" onclick={cancelHotkey}>
							{t.setHotkeyCancel}
						</button>
					</div>
				{:else}
					<div class="hotkey-row">
						<kbd class="hotkey-chip">{hotkeyLabel || '—'}</kbd>
						<button type="button" class="mini-btn" onclick={startCapture}>
							{t.setHotkeyChange}
						</button>
					</div>
				{/if}
				<p class="field-hint">{t.setHotkeyHint}</p>
				{#if hotkeyMsg}
					<p class="status">{hotkeyMsg}</p>
				{/if}
			</div>


			<!-- 外观主题（实时热切换：跟随系统 / 白昼画纸 / 烟熏云母） -->
			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.setThemeLabel}</span>
					{@render segmented(THEME_OPTIONS, theme, (v) => pickTheme(v as ThemeOption), false)}
				</div>
			</div>

			<!-- 界面缩放（Issue #120：即时生效并持久化到 config.json） -->
			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.setUiScaleLabel}</span>
					<div class="scale-actions">
						<div class="scale-stepper" role="group" aria-label={t.setUiScaleLabel}>
							<button
								type="button"
								class="scale-btn"
								aria-label={t.setUiScaleDecrease}
								disabled={!canZoomOut}
								onclick={() => changeUiScale(stepUiScale(normalizedUiScale, -1))}
							>−</button>
							<output class="scale-value">{uiScaleLabel}</output>
							<button
								type="button"
								class="scale-btn"
								aria-label={t.setUiScaleIncrease}
								disabled={!canZoomIn}
								onclick={() => changeUiScale(stepUiScale(normalizedUiScale, 1))}
							>+</button>
						</div>
						{#if isCustomUiScale}
							<button
								type="button"
								class="mini-btn"
								title={t.setUiScaleResetHint}
								onclick={() => changeUiScale(DEFAULT_UI_SCALE)}
							>
								{t.setUiScaleReset}
							</button>
						{/if}
					</div>
				</div>
				<p class="field-hint">{t.setUiScaleHint}</p>
			</div>

			<!-- 开机自启 -->
			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.setAutostartLabel}</span>
					{@render segmented(
						ONOFF_OPTIONS,
						autostartEnabled ? 'on' : 'off',
						(v) => pickAutostart(v === 'on'),
						false
					)}
				</div>
			</div>

			<!-- 界面语言 -->
			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.setLangLabel}</span>
					{@render segmented(LANG_OPTIONS, lang, (v) => pickLang(v as LangOption), false)}
				</div>
				{#if langChanged}
					<p class="field-hint restart">{t.setLangRestartHint}</p>
				{/if}
			</div>

			<!-- 直达行号编辑器 -->
			<div class="field">
				<div class="field-inline">
					<label class="field-label" for="set-line-editor">{t.setEditorLabel}</label>
					<select
						id="set-line-editor"
						class="editor-select"
						value={editorSelected}
						disabled={editorSaving}
						onchange={handleEditorSelect}
					>
						<option value="auto">{t.setEditorAuto(autoDetectedName)}</option>
						{#each editorSettings?.detected ?? [] as ed (ed.id)}
							<option value={ed.id}>{ed.name}</option>
						{/each}
						{#if showMissingPresetOption}
							<option value={editorSelected}>{t.setEditorMissingOption(editorSelected)}</option>
						{/if}
						<option value="custom">{customOptionLabel}</option>
						<option value="system">{t.setEditorSystem}</option>
					</select>
				</div>
				{#if editorSelected === 'custom'}
					<div class="hotkey-row">
						<div
							class="storage-path mono editor-custom-path"
							class:unavailable={editorMissing || !editorCustomPath}
							title={editorCustomPath}
						>
							{editorCustomPath ? middleEllipsis(editorCustomPath, 38) : '—'}
						</div>
						<button
							type="button"
							class="mini-btn"
							onclick={() => pickCustomEditor(editorSelected)}
							disabled={editorSaving}
						>
							{t.setEditorChooseApp}
						</button>
					</div>
				{/if}
				{#if editorMissing}
					<p class="field-hint restart">{t.setEditorMissingHint}</p>
				{:else}
					<p class="field-hint">{t.setEditorHint}</p>
				{/if}
				{#if editorError}
					<p class="status error">{editorError}</p>
				{/if}
			</div>

			<!-- 自定义窗口位置重置（Issue #41：仅在记住了用户拖拽坐标时展示） -->
			{#if hasCustomWindowPosition || windowPosMsg}
				<div class="field">
					<div class="field-inline">
						<span class="field-label">{t.setWindowPosLabel}</span>
						{#if hasCustomWindowPosition}
							<button
								type="button"
								class="mini-btn"
								onclick={handleResetWindowPosition}
							>
								{t.setWindowPosReset}
							</button>
						{/if}
					</div>
					{#if windowPosMsg}
						<p class="status success">{windowPosMsg}</p>
					{/if}
				</div>
			{/if}

			<!-- 索引存储位置（Issue #71） -->
			<div class="field storage-field">
				<div class="field-inline">
					<span class="field-label">{t.setStorageLabel}</span>
					{#if storageInfo && storageInfo.is_available}
						<span class="storage-usage mono">
							{t.setStorageUsage(
								t.formatBytes(storageInfo.total_bytes),
								storageInfo.available_disk_bytes !== null
									? t.formatBytes(storageInfo.available_disk_bytes)
									: null
							)}
						</span>
					{/if}
				</div>
				<div
					class="storage-path mono"
					class:unavailable={storageInfo !== null && !storageInfo.is_available}
					title={storageInfo?.storage_dir ?? ''}
				>
					{#if storageLoading && !storageInfo}
						…
					{:else if storageInfo}
						{middleEllipsis(storageInfo.storage_dir)}
					{:else}
						—
					{/if}
				</div>
				<div class="hotkey-row">
					<button
						type="button"
						class="mini-btn"
						onclick={pickStorageDir}
						disabled={storageLoading || storageMigrating}
					>
						{t.setStorageChange}
					</button>
					<button
						type="button"
						class="mini-btn"
						onclick={openCurrentStorageDir}
						disabled={storageLoading || storageMigrating || !storageInfo?.is_available}
					>
						{t.setStorageOpen}
					</button>
					{#if storageInfo?.is_custom}
						<button
							type="button"
							class="mini-btn"
							onclick={resetStorageDir}
							disabled={storageLoading || storageMigrating}
						>
							{t.setStorageReset}
						</button>
					{/if}
				</div>
				{#if storageInfo && !storageInfo.is_available}
					<p class="field-hint restart">{t.setStorageUnavailable}</p>
				{:else}
					<p class="field-hint">{t.setStorageHint}</p>
				{/if}
				{#if storageMsg}
					<p
						class="status"
						class:success={storageMsgKind === 'success'}
						class:error={storageMsgKind === 'error'}
					>
						{storageMsg}
					</p>
				{/if}
			</div>

			<!-- 版本号与发布页检查更新 -->
			<div class="about-row">
				<span class="version-label mono">{t.setVersionLabel(mcpInfo?.version ?? '1.6.0')}</span>
				<button type="button" class="mini-btn" onclick={openReleasesPage}>
					{t.setCheckUpdates}
				</button>
			</div>
		{:else if tab === 'rules'}
			<!-- 多根索引目录管理 -->
			<div class="field folders-field">
				<div class="field-inline">
					<span class="field-label-wrap">
						<span class="field-label">{t.setFoldersLabel}</span>
						{#if effectiveRootCount > 0}
							<span class="roots-count-badge mono">{effectiveRootCount}</span>
						{/if}
					</span>
					<button
						type="button"
						class="mini-btn primary"
						onclick={handleAddFolder}
						disabled={rootsBusy || saving || storageMigrating}
					>
						{t.setFoldersAdd}
					</button>
				</div>
				{#if indexedRoots.length > 5}
					<div class="roots-filter">
						<svg class="roots-filter-icon" width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
							<circle cx="7.2" cy="7.2" r="4.6" stroke="currentColor" stroke-width="1.35" />
							<path d="M10.7 10.7 14 14" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" />
						</svg>
						<input
							type="text"
							class="roots-filter-input"
							placeholder={t.setFoldersFilterPlaceholder}
							bind:value={rootFilter}
							aria-label={t.setFoldersFilterPlaceholder}
						/>
						{#if rootFilterNormalized !== ''}
							<span class="roots-filter-count mono">
								{t.setFoldersFilterCount(filteredRoots.length, indexedRoots.length)}
							</span>
							<button
								type="button"
								class="roots-filter-clear"
								aria-label={t.historyClear}
								onclick={() => (rootFilter = '')}
							>
								×
							</button>
						{/if}
					</div>
				{/if}
				<div class="roots-list" role="list" use:scrollFade={{ topSize: 12, bottomSize: 22, key: filteredRoots.length }}>
					{#if rootsLoading && !rootsLoaded && roots.length === 0}
						<div class="roots-empty">…</div>
					{:else if indexedRoots.length === 0 && (!rootsLoading || rootsLoaded)}
						<div class="roots-empty">{t.setFoldersEmpty}</div>
					{:else if filteredRoots.length === 0}
						<div class="roots-empty">{t.setFoldersNoMatch}</div>
					{:else}
						{#each filteredRoots as root (root.path)}
							<div class="root-row" role="listitem" title={root.display_path}>
								<span class="root-row-main">
									<span class="root-row-name">{root.label}</span>
									{#if root.parent}
										<span class="root-row-parent mono">{middleEllipsis(root.parent, 28)}</span>
									{/if}
								</span>
								<span class="root-doc-badge mono">
									{t.setFolderDocs(root.doc_count.toLocaleString('en-US'))}
								</span>
								<div class="root-row-actions">
									<button
										type="button"
										class="opt-pill"
										class:on={root.ocr_enabled ?? true}
										title={t.setFolderOcrHint}
										disabled={rootsBusy || saving}
										onclick={() => toggleRootOption(root, 'ocr')}
									>
										OCR
									</button>
									<button
										type="button"
										class="opt-pill"
										class:on={root.media_text_enabled ?? false}
										title={t.setFolderMediaTextHint}
										disabled={rootsBusy || saving}
										onclick={() => toggleRootOption(root, 'media_text')}
									>
										{t.setFolderMediaText}
									</button>
									<button
										type="button"
										class="opt-pill"
										class:on={root.respect_gitignore ?? true}
										title={t.setFolderGitignoreHint}
										disabled={rootsBusy || saving}
										onclick={() => toggleRootOption(root, 'gitignore')}
									>
										.gitignore
									</button>
									<button
										type="button"
										class="ghost-action"
										onclick={() => handleRebuildSingleRoot(root.path)}
										disabled={rootsBusy || saving}
									>
										{t.setFolderRebuild}
									</button>
									<button
										type="button"
										class="ghost-action danger"
										onclick={() => handleRemoveRoot(root.path)}
										disabled={rootsBusy || saving}
									>
										{t.setFolderRemove}
									</button>
								</div>
							</div>
						{/each}
					{/if}
				</div>
				{#if rootsMsg}
					<p
						class="status"
						class:success={rootsMsgKind === 'success'}
						class:error={rootsMsgKind === 'error'}
					>
						{rootsMsg}
					</p>
				{/if}
			</div>

			<!-- 索引规则（分两章清晰分组：过滤规则 / 体积与同步） -->
			<p class="rules-section-label">{t.rpGroupFilters}</p>

			<div class="field">
				<label class="field-label" for="rp-exclude-dirs">{t.rpExcludeDirsLabel}</label>
				<textarea
					bind:this={excludeDirsEl}
					id="rp-exclude-dirs"
					rows="3"
					bind:value={excludeDirsText}
					disabled={loading}
				></textarea>
				<p class="field-hint">{t.rpExcludeDirsHint}</p>
			</div>

			<div class="field">
				<label class="field-label" for="rp-exclude-exts">{t.rpExcludeExtsLabel}</label>
				<input id="rp-exclude-exts" type="text" bind:value={excludeExtsText} disabled={loading} />
				<p class="field-hint">{t.rpExcludeExtsHint}</p>
			</div>

			<div class="field">
				<label class="field-label" for="rp-extra-exts">{t.rpExtraExtsLabel}</label>
				<input id="rp-extra-exts" type="text" bind:value={extraExtsText} disabled={loading} />
				<p class="field-hint">{t.rpExtraExtsHint}</p>
			</div>

			<div class="rules-divider" aria-hidden="true"></div>
			<p class="rules-section-label">{t.rpGroupLimits}</p>

			<div class="mb-grid">
				<div class="field">
					<label class="field-label" for="rp-max-file-mb">{t.rpMaxFileMbLabel}</label>
					<input
						id="rp-max-file-mb"
						class="mb-input"
						type="number"
						min="1"
						step="1"
						bind:value={maxFileMbText}
						disabled={loading}
					/>
				</div>

				<div class="field">
					<label class="field-label" for="rp-max-text-file-mb">{t.rpMaxTextFileMbLabel}</label>
					<input
						id="rp-max-text-file-mb"
						class="mb-input"
						type="number"
						min="1"
						step="1"
						placeholder={String(maxFileMbText ?? '')}
						bind:value={maxTextFileMbText}
						disabled={loading}
					/>
				</div>
			</div>
			<p class="field-hint mb-hint">{t.rpMaxTextFileMbHint}</p>

			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.rpSkipCloudLabel}</span>
					{@render segmented(
						ONOFF_OPTIONS,
						skipCloudPlaceholders ? 'on' : 'off',
						(v) => {
							skipCloudPlaceholders = v === 'on';
							saved = false;
						},
						loading
					)}
				</div>
				<p class="field-hint">{t.rpSkipCloudHint}</p>
			</div>

			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.rpRespectGitignoreLabel}</span>
					{@render segmented(
						ONOFF_OPTIONS,
						respectGitignore ? 'on' : 'off',
						(v) => {
							respectGitignore = v === 'on';
							saved = false;
						},
						loading
					)}
				</div>
				<p class="field-hint">{t.rpRespectGitignoreHint}</p>
			</div>

			<div class="field">
				<label class="field-label" for="rp-save-every-min">{t.rpSaveEveryMinLabel}</label>
				<input
					id="rp-save-every-min"
					class="mb-input"
					type="number"
					min="0"
					max="1440"
					step="1"
					bind:value={saveEveryMinText}
					disabled={loading}
				/>
				<p class="field-hint">{t.rpSaveEveryMinHint}</p>
			</div>

			<div class="field">
				<label class="field-label" for="rp-read-threads">{t.rpReadThreadsLabel}</label>
				<input
					id="rp-read-threads"
					class="mb-input"
					type="number"
					min="1"
					max="64"
					step="1"
					placeholder={t.rpReadThreadsAuto}
					bind:value={readThreadsText}
					disabled={loading}
				/>
				<p class="field-hint">{t.rpReadThreadsHint}</p>
			</div>

			{#if loadError}
				<p class="status error">{loadError}</p>
			{/if}

			<div class="actions">
				<button type="button" class="save" onclick={handleSave} disabled={loading || saving || rootsBusy}>
					{saving ? t.rpSaving : t.rpSave}
				</button>
				<button
					type="button"
					class="rebuild"
					onclick={handleSaveAndRebuild}
					disabled={loading || saving || !canRebuild}
				>
					{t.rpSaveAndRebuild}
				</button>
			</div>

			{#if saved}
				<p class="status success">{t.rpSaved}</p>
			{/if}
			{#if saveError}
				<p class="status error">{saveError}</p>
			{/if}
			{#if effectiveRootCount === 0}
				<p class="field-hint">{t.rpRebuildNoIndexHint}</p>
			{/if}
		{:else}
			<!-- AI / MCP 一键接入只读卡片 -->
			<div class="mcp-intro">
				<div class="mcp-head">
					<span class="mcp-badge mono">stdio · MCP</span>
					<span class="mcp-title">{t.mcpIntroTitle}</span>
				</div>
				<p class="field-hint">{t.mcpBeginnerNote}</p>
				<p class="field-hint">{t.mcpIntroDesc}</p>
				<div class="mcp-pills">
					<span class="mcp-pill security">
						<svg width="11" height="11" viewBox="0 0 12 12" fill="none" aria-hidden="true">
							<path
								d="M6 1.25L2.25 2.75v2.9c0 2.42 1.6 4.58 3.75 5.1 2.15-.52 3.75-2.68 3.75-5.1v-2.9L6 1.25z"
								stroke="currentColor"
								stroke-width="1.25"
								stroke-linejoin="round"
							/>
							<path
								d="M4.45 6.05l1.1 1.1 2.05-2.15"
								stroke="currentColor"
								stroke-width="1.25"
								stroke-linecap="round"
								stroke-linejoin="round"
							/>
						</svg>
						<span>{t.mcpPillSecurity}</span>
					</span>
					<span class="mcp-pill">
						<span class="pill-dot" aria-hidden="true"></span>
						<span>{t.mcpPillArch}</span>
					</span>
				</div>
			</div>

			<!-- 暴露的只读 MCP 工具与内置 Slash Prompts 能力速览 -->
			<div class="mcp-caps">
				<div class="mcp-cap-row">
					<span class="mcp-cap-label">{t.mcpToolsLabel}</span>
					<div class="mcp-cap-tags">
						{#each MCP_TOOLS as tool (tool)}
							<code class="cap-chip mono">{tool}</code>
						{/each}
					</div>
				</div>
				<div class="mcp-cap-row">
					<span class="mcp-cap-label">{t.mcpPromptsLabel}</span>
					<div class="mcp-cap-tags">
						{#each MCP_PROMPTS as prompt (prompt)}
							<code class="cap-chip prompt mono"><span class="cap-slash">/</span>{prompt}</code>
						{/each}
					</div>
				</div>
			</div>

			<div class="field">
				<span class="field-label">{t.mcpBinaryLabel}</span>
				<div class="storage-path mono selectable" title={mcpInfo?.binary_path ?? 'dowse'}>
					{middleEllipsis(mcpInfo?.binary_path ?? 'dowse', 52)}
				</div>
			</div>

			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.mcpClaudeCodeLabel}</span>
					<button
						type="button"
						class="mini-btn"
						class:primary={copiedTarget === 'claude'}
						onclick={() =>
							copyMcpSnippet(
								'claude',
								mcpInfo?.claude_code_command ??
									'claude mcp add --transport stdio dowse -- dowse mcp'
							)}
					>
						{copiedTarget === 'claude' ? t.mcpCopied : t.mcpCopy}
					</button>
				</div>
				<div class="code-well mono selectable" use:scrollFade={{ axis: 'x', leftSize: 12, rightSize: 28, key: mcpInfo?.claude_code_command }}>
					<code>{mcpInfo?.claude_code_command ?? 'claude mcp add --transport stdio dowse -- dowse mcp'}</code>
				</div>
			</div>

			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.mcpJsonLabel}</span>
					<button
						type="button"
						class="mini-btn"
						class:primary={copiedTarget === 'json'}
						onclick={() =>
							copyMcpSnippet(
								'json',
								mcpInfo?.mcp_json ??
									'{\n  "mcpServers": {\n    "dowse": {\n      "command": "dowse",\n      "args": ["mcp"]\n    }\n  }\n}'
							)}
					>
						{copiedTarget === 'json' ? t.mcpCopied : t.mcpCopyJson}
					</button>
				</div>
				<pre class="code-well json-well mono selectable" use:scrollFade={{ axis: 'both', topSize: 12, bottomSize: 22, leftSize: 12, rightSize: 26, key: mcpInfo?.mcp_json }}>{mcpInfo?.mcp_json ??
						'{\n  "mcpServers": {\n    "dowse": {\n      "command": "dowse",\n      "args": [\n        "mcp"\n      ]\n    }\n  }\n}'}</pre>
			</div>

			<div class="field">
				<div class="field-inline">
					<span class="field-label">{t.mcpCodexLabel}</span>
					<button
						type="button"
						class="mini-btn"
						class:primary={copiedTarget === 'toml'}
						onclick={() =>
							copyMcpSnippet(
								'toml',
								mcpInfo?.codex_toml ??
									'[mcp_servers.dowse]\ncommand = "dowse"\nargs = ["mcp"]'
							)}
					>
						{copiedTarget === 'toml' ? t.mcpCopied : t.mcpCopyToml}
					</button>
				</div>
				<pre class="code-well toml-well mono selectable" use:scrollFade={{ axis: 'both', topSize: 12, bottomSize: 22, leftSize: 12, rightSize: 26, key: mcpInfo?.codex_toml }}>{mcpInfo?.codex_toml ??
						'[mcp_servers.dowse]\ncommand = "dowse"\nargs = ["mcp"]'}</pre>
			</div>
		{/if}
		</div>
		{/key}
		</div>
	</div>
</div>

{#if pendingAddDir}
	<FolderInspectModal
		dir={pendingAddDir}
		mode="add"
		onconfirm={confirmAddFolder}
		oncancel={() => {
			pendingAddDir = null;
			tick().then(() => cardEl?.focus());
		}}
		onstoragechanged={() => {
			void refreshStorageInfo();
			onstoragechanged?.();
		}}
	/>
{/if}

<style>
	.scrim {
		position: absolute;
		inset: 0;
		z-index: 50;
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
		width: min(460px, calc(100% - 28px));
		max-height: calc(100% - 28px);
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

	.head {
		flex-shrink: 0;
		display: flex;
		align-items: center;
		justify-content: space-between;
		padding: 16px 22px 12px;
		border-bottom: 1px solid transparent;
		transition: border-color 180ms var(--ease-out);
	}

	.head.scrolled {
		border-bottom-color: var(--divider);
	}

	.panel-body {
		flex: 1;
		min-height: 0;
		overflow-y: auto;
		overflow-x: hidden;
		padding: 6px 22px 26px;
	}

	.tab-pane {
		display: flex;
		flex-direction: column;
		gap: 15px;
	}

	/* 分区切换：带物理弹簧滑块的凹槽三联 Tab。 */
	.tabs {
		position: relative;
		display: inline-grid;
		grid-template-columns: repeat(3, minmax(0, 1fr));
		padding: 2px;
		background: var(--seg-track-bg);
		border: 1px solid var(--panel-border);
		border-radius: 7px;
	}

	.tab-pill {
		position: absolute;
		top: 2px;
		bottom: 2px;
		left: 2px;
		width: calc((100% - 4px) / 3);
		border-radius: 5px;
		background: var(--seg-pill-bg);
		box-shadow: var(--seg-pill-shadow);
		transform: translate3d(calc(var(--tab-idx, 0) * 100%), 0, 0);
		transition: transform 230ms var(--ease-out);
		pointer-events: none;
	}

	.tab {
		position: relative;
		z-index: 1;
		font: inherit;
		font-size: 12px;
		font-weight: 500;
		letter-spacing: 0.02em;
		padding: 4px 11px;
		border: none;
		background: transparent;
		border-radius: 5px;
		color: var(--fg-tertiary);
		cursor: default;
		white-space: nowrap;
		text-align: center;
		transition: color 130ms ease-out;
	}

	.tab:hover {
		color: var(--fg-secondary);
	}

	.tab.active {
		color: var(--seg-pill-fg);
	}

	/* 关闭按钮：跟标题同一档淡，只有 hover 才提亮——Esc/点遮罩才是关闭主路径，
	   这颗按钮只为鼠标用户兜底。 */
	.close {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 20px;
		height: 20px;
		border: none;
		background: transparent;
		border-radius: var(--radius-chip);
		color: var(--fg-tertiary);
		cursor: default;
	}

	.close:hover {
		color: var(--fg-primary);
		background: var(--row-hover);
	}

	.field {
		display: flex;
		flex-direction: column;
		gap: 6px;
	}

	/* 通用区多数项是"标签 + 右侧控件"的横排；纵排的（改键、索引规则文本框）
	   直接靠 .field 的 column 布局。 */
	.field-inline {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 12px;
		row-gap: 6px;
	}

	.field-label {
		font-size: 11px;
		letter-spacing: 0.02em;
		color: var(--fg-secondary);
	}


	.field-hint {
		margin: 0;
		font-size: 10.5px;
		color: var(--fg-tertiary);
		opacity: 0.8;
		line-height: 1.5;
		text-wrap: pretty;
	}

	.field-hint.restart {
		color: var(--accent-strong);
		opacity: 1;
	}

	/* 分段控件：凹槽导轨 + 等宽物理弹簧滑块胶囊。 */
	.seg {
		position: relative;
		display: inline-grid;
		grid-template-columns: repeat(var(--seg-count, 2), minmax(0, 1fr));
		padding: 2px;
		background: var(--seg-track-bg);
		border: 1px solid var(--panel-border);
		border-radius: 7px;
	}

	.seg-pill {
		position: absolute;
		top: 2px;
		bottom: 2px;
		left: 2px;
		width: calc((100% - 4px) / var(--seg-count, 2));
		border-radius: 5px;
		background: var(--seg-pill-bg);
		box-shadow: var(--seg-pill-shadow);
		transform: translate3d(calc(var(--seg-idx, 0) * 100%), 0, 0);
		transition: transform 220ms var(--ease-out);
		pointer-events: none;
	}

	.seg-btn {
		position: relative;
		z-index: 1;
		font: inherit;
		font-size: 11.5px;
		font-weight: 500;
		padding: 4px 10px;
		border: none;
		background: transparent;
		color: var(--fg-secondary);
		cursor: default;
		white-space: nowrap;
		transition: color 130ms ease-out;
	}

	.seg-btn:hover:not(:disabled):not(.active) {
		color: var(--fg-primary);
	}

	.seg-btn.active {
		color: var(--seg-pill-fg);
	}

	.seg-btn:disabled {
		opacity: 0.45;
	}

	.scale-actions {
		display: inline-flex;
		align-items: center;
		gap: 8px;
	}

	.scale-stepper {
		display: inline-flex;
		align-items: center;
		padding: 2px;
		background: var(--seg-track-bg);
		border: 1px solid var(--panel-border);
		border-radius: 7px;
	}

	.scale-btn {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		width: 26px;
		height: 24px;
		padding: 0;
		border: none;
		border-radius: 5px;
		background: transparent;
		color: var(--fg-secondary);
		font: inherit;
		font-size: 13px;
		line-height: 1;
		cursor: default;
		transition:
			background-color 120ms ease-out,
			color 120ms ease-out;
	}

	.scale-btn:hover:not(:disabled) {
		background: var(--row-hover);
		color: var(--fg-primary);
	}

	.scale-btn:disabled {
		opacity: 0.38;
	}

	.scale-value {
		min-width: 44px;
		text-align: center;
		font-size: 11.5px;
		font-weight: 500;
		font-variant-numeric: tabular-nums;
		color: var(--fg-primary);
	}

	/* 改键：当前键 chip + 改键/确认/取消 迷你按钮；捕获态是一颗占满的按钮。 */
	.hotkey-row {
		display: flex;
		align-items: center;
		gap: 8px;
	}

	.hotkey-chip {
		font-family: inherit;
		font-size: 11.5px;
		line-height: 1;
		padding: 5px 10px;
		border-radius: var(--radius-chip);
		background: var(--shortcut-chip-bg);
		color: var(--shortcut-chip-fg);
	}

	.hotkey-btn {
		font: inherit;
		font-size: 12px;
		text-align: left;
		padding: 7px 10px;
		border-radius: var(--radius-chip);
		border: 1px solid var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
		cursor: default;
	}

	.mini-btn {
		font: inherit;
		font-size: 11.5px;
		padding: 4px 11px;
		border-radius: var(--radius-chip);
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
		transform: scale(0.96);
	}

	.mini-btn.primary {
		border-color: var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
	}

	.mini-btn.primary:hover {
		filter: brightness(1.05);
		background: var(--accent-soft);
		color: var(--accent-strong);
	}

	textarea,
	input[type='text'],
	input[type='number'] {
		font: inherit;
		font-size: 12.5px;
		color: var(--fg-primary);
		background: var(--input-bg);
		border: 1px solid var(--input-border);
		border-radius: var(--radius-chip);
		padding: 7px 9px;
		outline: none;
		resize: none;
		transition: border-color 120ms ease-out;
	}

	textarea:focus,
	input:focus {
		border-color: var(--accent-border);
	}

	textarea:disabled,
	input:disabled {
		opacity: 0.6;
	}

	.mb-input {
		width: 100%;
		max-width: 112px;
	}

	.mb-grid {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 14px;
	}

	.mb-hint {
		margin-top: -8px;
	}

	.rules-section-label {
		margin: 0 0 -4px;
		font-size: 11.5px;
		font-weight: 600;
		letter-spacing: -0.01em;
		color: var(--fg-primary);
	}

	.rules-divider {
		height: 1px;
		margin: 2px 0;
		background: var(--divider);
	}

	.actions {
		display: flex;
		gap: 8px;
	}

	.save,
	.rebuild {
		font: inherit;
		font-size: 12px;
		font-weight: 500;
		padding: 7px 14px;
		border-radius: var(--radius-chip);
		cursor: default;
		transition:
			background-color 130ms var(--ease-out),
			border-color 130ms var(--ease-out),
			color 130ms var(--ease-out),
			filter 130ms var(--ease-out),
			transform 90ms var(--ease-spring);
	}

	.save:active:not(:disabled),
	.rebuild:active:not(:disabled) {
		transform: scale(0.97);
	}

	.save {
		border: 1px solid var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
	}

	.save:hover:not(:disabled) {
		filter: brightness(1.05);
	}

	.rebuild {
		border: 1px solid var(--panel-border);
		background: transparent;
		color: var(--fg-secondary);
	}

	.rebuild:hover:not(:disabled) {
		background: var(--row-hover);
		color: var(--fg-primary);
	}

	.save:disabled,
	.rebuild:disabled {
		opacity: 0.5;
	}

	.status {
		margin: 0;
		font-size: 11px;
		color: var(--fg-secondary);
	}

	.status.success {
		color: var(--accent-strong);
	}

	.status.error {
		color: var(--fg-secondary);
	}

	.storage-field {
		padding-top: 10px;
		border-top: 1px solid var(--divider);
	}

	.storage-usage {
		font-size: 11px;
		color: var(--fg-tertiary);
	}

	.storage-path {
		padding: 6px 9px;
		font-size: 11.5px;
		color: var(--fg-primary);
		background: var(--row-hover);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.storage-path.unavailable {
		border-color: var(--accent-border);
		color: var(--fg-secondary);
	}

	.editor-select {
		font: inherit;
		font-size: 11.5px;
		max-width: 228px;
		padding: 4px 8px;
		color: var(--fg-primary);
		background: var(--input-bg);
		border: 1px solid var(--input-border);
		border-radius: var(--radius-chip);
		outline: none;
		cursor: default;
		transition: border-color 120ms ease-out;
	}

	.editor-select:focus {
		border-color: var(--accent-border);
	}

	.editor-select:disabled {
		opacity: 0.55;
	}

	.editor-select option {
		background: var(--surface-elevated);
		color: var(--fg-primary);
	}

	.editor-custom-path {
		flex: 1;
		min-width: 0;
	}

	.mono {
		font-variant-numeric: tabular-nums;
	}

	.mini-btn:disabled,
	.close:disabled,
	.ghost-action:disabled {
		opacity: 0.45;
	}

	.about-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
		padding-top: 10px;
		border-top: 1px solid var(--divider);
	}

	.version-label {
		font-size: 11px;
		color: var(--fg-tertiary);
		letter-spacing: 0.01em;
	}

	/* 多根索引目录列表 */
	.folders-field {
		padding-bottom: 12px;
		border-bottom: 1px solid var(--divider);
	}

	.field-label-wrap {
		display: inline-flex;
		align-items: center;
		gap: 6px;
	}

	.roots-count-badge {
		font-size: 10px;
		font-weight: 500;
		padding: 1px 6px;
		border-radius: 999px;
		background: var(--badge-bg);
		border: 1px solid var(--badge-border);
		color: var(--fg-secondary);
	}

	.roots-filter {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 0 8px;
		background: var(--input-bg);
		border: 1px solid var(--input-border);
		border-radius: var(--radius-chip);
		transition: border-color 120ms ease-out;
	}

	.roots-filter:focus-within {
		border-color: var(--accent-border);
	}

	.roots-filter-icon {
		flex-shrink: 0;
		color: var(--fg-tertiary);
	}

	.roots-filter .roots-filter-input[type='text'] {
		flex: 1;
		min-width: 0;
		border: none;
		border-radius: 0;
		background: transparent;
		padding: 5px 0;
		font-size: 11.5px;
	}

	.roots-filter .roots-filter-input[type='text']:focus {
		border-color: transparent;
	}

	.roots-filter-count {
		flex-shrink: 0;
		font-size: 10.5px;
		color: var(--fg-tertiary);
	}

	.roots-filter-clear {
		flex-shrink: 0;
		border: none;
		background: transparent;
		padding: 0 2px;
		font: inherit;
		font-size: 13px;
		line-height: 1;
		color: var(--fg-tertiary);
		cursor: default;
	}

	.roots-filter-clear:hover {
		color: var(--fg-primary);
	}

	.roots-list {
		display: flex;
		flex-direction: column;
		gap: 4px;
		max-height: 204px;
		overflow-y: auto;
		padding-right: 2px;
	}

	.roots-empty {
		padding: 9px 10px;
		font-size: 11.5px;
		color: var(--fg-tertiary);
		background: var(--input-bg);
		border: 1px dashed var(--panel-border);
		border-radius: var(--radius-chip);
		text-align: center;
	}

	.root-row {
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 6px 8px 6px 10px;
		background: var(--input-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
		transition: border-color 110ms ease-out;
	}

	.root-row:hover {
		border-color: color-mix(in srgb, var(--accent-border) 65%, var(--panel-border));
	}

	.root-row-main {
		flex: 1;
		min-width: 0;
		display: flex;
		align-items: baseline;
		gap: 6px;
		overflow: hidden;
	}

	.root-row-name {
		flex: 0 1 auto;
		min-width: 0;
		font-size: 11.5px;
		font-weight: 500;
		color: var(--fg-primary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	/* 空间不够时先缩路径，再缩名称；完整路径在悬停提示里 */
	.root-row-parent {
		flex: 1 1000 0;
		min-width: 0;
		font-family: var(--font-mono);
		font-size: 10.5px;
		color: var(--fg-tertiary);
		opacity: 0.85;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.root-doc-badge {
		flex-shrink: 0;
		font-size: 10.5px;
		padding: 2px 6px;
		border-radius: 999px;
		background: var(--badge-bg);
		border: 1px solid var(--badge-border);
		color: var(--fg-secondary);
	}

	.root-row-actions {
		flex-shrink: 0;
		display: inline-flex;
		align-items: center;
		gap: 2px;
	}

	.ghost-action {
		font: inherit;
		font-size: 11px;
		padding: 3px 7px;
		border: none;
		border-radius: 4px;
		background: transparent;
		color: var(--fg-secondary);
		cursor: default;
		transition:
			background 95ms ease-out,
			color 95ms ease-out;
	}

	.root-row-actions .ghost-action {
		padding-inline: 4px;
	}

	.ghost-action:hover:not(:disabled) {
		background: var(--row-hover);
		color: var(--fg-primary);
	}

	.ghost-action.danger:hover:not(:disabled) {
		background: color-mix(in srgb, #ef4444 12%, transparent);
		color: color-mix(in srgb, #ef4444 78%, var(--fg-primary));
	}

	.opt-pill {
		font: inherit;
		font-size: 9.5px;
		font-weight: 500;
		padding: 2px 5px;
		border-radius: 4px;
		border: 1px solid var(--panel-border);
		background: transparent;
		color: var(--fg-tertiary);
		cursor: default;
		transition:
			background 130ms var(--ease-out),
			border-color 130ms var(--ease-out),
			color 130ms var(--ease-out),
			transform 90ms var(--ease-spring);
	}

	.opt-pill:active:not(:disabled) {
		transform: scale(0.94);
	}

	.opt-pill.on {
		border-color: var(--accent-border);
		background: var(--accent-soft);
		color: var(--accent-strong);
	}

	.opt-pill:disabled {
		opacity: 0.45;
	}

	/* AI / MCP 只读接入卡片 */
	.mcp-intro {
		display: flex;
		flex-direction: column;
		gap: 6px;
		padding: 11px 13px;
		background: var(--input-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
	}

	.mcp-head {
		display: flex;
		align-items: center;
		gap: 8px;
	}

	.mcp-badge {
		font-family: var(--font-mono);
		font-size: 10px;
		font-weight: 500;
		letter-spacing: 0.02em;
		padding: 2px 6px;
		border-radius: 4px;
		background: var(--accent-soft);
		border: 1px solid var(--accent-border);
		color: var(--accent-strong);
	}

	.mcp-title {
		font-size: 12px;
		font-weight: 500;
		color: var(--fg-primary);
	}

	.mcp-pills {
		display: flex;
		flex-wrap: wrap;
		gap: 5px;
		margin-top: 3px;
	}

	.mcp-pill {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		padding: 3px 8px;
		font-size: 10.5px;
		line-height: 1.35;
		border-radius: 999px;
		background: var(--badge-bg);
		border: 1px solid var(--badge-border);
		color: var(--fg-secondary);
	}

	.mcp-pill.security {
		background: color-mix(in srgb, var(--accent-soft) 62%, var(--badge-bg));
		border-color: color-mix(in srgb, var(--accent-border) 72%, var(--badge-border));
		color: var(--accent-strong);
	}

	.mcp-pill svg {
		flex-shrink: 0;
	}

	.pill-dot {
		width: 5px;
		height: 5px;
		border-radius: 999px;
		background: var(--accent-strong);
		opacity: 0.8;
		flex-shrink: 0;
	}

	.mcp-caps {
		display: flex;
		flex-direction: column;
		gap: 6px;
		padding: 8px 10px;
		background: var(--input-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
	}

	.mcp-cap-row {
		display: flex;
		align-items: baseline;
		gap: 8px;
	}

	.mcp-cap-label {
		flex-shrink: 0;
		min-width: 42px;
		font-size: 10.5px;
		letter-spacing: 0.02em;
		color: var(--fg-tertiary);
	}

	.mcp-cap-tags {
		display: flex;
		flex-wrap: wrap;
		gap: 4px;
	}

	.cap-chip {
		font-family: var(--font-mono);
		font-size: 10px;
		line-height: 1.35;
		padding: 1.5px 6px;
		border-radius: 4px;
		background: var(--badge-bg);
		border: 1px solid var(--badge-border);
		color: var(--fg-primary);
	}

	.cap-chip.prompt {
		color: var(--fg-secondary);
	}

	.cap-slash {
		color: var(--accent-strong);
		margin-right: 1px;
	}

	.selectable {
		user-select: text;
	}

	.code-well {
		margin: 0;
		padding: 8px 10px;
		font-family: var(--font-mono);
		font-size: 11px;
		line-height: 1.5;
		color: var(--fg-primary);
		background: var(--preview-bg);
		border: 1px solid var(--panel-border);
		border-radius: var(--radius-chip);
		overflow-x: auto;
		white-space: nowrap;
	}

	.code-well code {
		font-family: inherit;
	}

	.code-well.json-well,
	.code-well.toml-well {
		white-space: pre;
		max-height: 148px;
		overflow-y: auto;
	}
</style>
