import { invoke } from '@tauri-apps/api/core';
import { confirm } from '@tauri-apps/plugin-dialog';
import { formatDriveRootLabel, isBareDriveRoot } from './driveRootGuard.js';
import { t } from './i18n';
import type {
	AppSettings,
	ExtGroup,
	FolderOptions,
	IndexedRoot,
	IndexingSnapshot,
	IndexRules,
	IndexStats,
	IndexStatus,
	InspectFolderResult,
	LangOption,
	LineEditorSettings,
	McpInfo,
	MigrateStorageResult,
	PreviewResult,
	RecommendedDir,
	RemoveRootStats,
	SearchPage,
	SortOption,
	StorageInfo,
	ThemeOption,
} from './types';

export function indexStatus(): Promise<IndexStatus> {
	return invoke('index_status');
}

/// 建索引进度的当前快照——窗口每次呼出都应该拉一次，跟事件流（
/// `dowse://rebuild-progress`/`dowse://ocr-progress`）接续起来，见 +page.svelte
/// 的 `dowse://shown` 处理。
export function indexingStatus(): Promise<IndexingSnapshot> {
	return invoke('indexing_status');
}

export function search(
	query: string,
	limit = 50,
	offset = 0,
	extGroup: ExtGroup = 'all',
	sort: SortOption = 'relevance'
): Promise<SearchPage> {
	return invoke('search', { query, limit, offset, extGroup, sort });
}

export function preview(path: string, query: string): Promise<PreviewResult | null> {
	return invoke('preview', { path, query });
}

export function detectLineEditor(): Promise<string | null> {
	return invoke('detect_line_editor');
}

/// 读取当前行号跳转编辑器配置与本机探测到的编辑器列表。
export function getLineEditorSettings(): Promise<LineEditorSettings | null> {
	return invoke('get_line_editor_settings');
}

/// 保存并生效行号跳转编辑器选择（'auto' / 'system' / 'custom' / 预设 ID）。
export function setLineEditor(
	editor: string,
	customPath: string | null = null
): Promise<LineEditorSettings> {
	return invoke('set_line_editor', { editor, customPath });
}

export function openFileAtLine(path: string, line: number | null): Promise<void> {
	return invoke('open_file_at_line', { path, line });
}

export function openFile(path: string): Promise<void> {
	return invoke('open_file', { path });
}

export function revealInFolder(path: string): Promise<void> {
	return invoke('reveal_in_folder', { path });
}

export function inspectFolder(
	dir: string,
	respectGitignore: boolean | null = null,
	ocrEnabled: boolean | null = null
): Promise<InspectFolderResult> {
	return invoke('inspect_folder', { dir, respectGitignore, ocrEnabled });
}

export function rebuildIndex(
	dir: string,
	options?: FolderOptions
): Promise<IndexStats> {
	return invoke('rebuild_index', {
		dir,
		respectGitignore: options?.respectGitignore ?? null,
		ocrEnabled: options?.ocrEnabled ?? null,
		mediaTextEnabled: options?.mediaTextEnabled ?? null
	});
}

/// 添加一个索引根（多根索引）：不动现有内容，只对新目录做一次收录。
/// 空态"添加文件夹"链接走这个，跟 rebuildIndex 是姊妹命令，返回同一套统计。
export function addRoot(
	dir: string,
	options?: FolderOptions
): Promise<IndexStats> {
	return invoke('add_root', {
		dir,
		respectGitignore: options?.respectGitignore ?? null,
		ocrEnabled: options?.ocrEnabled ?? null,
		mediaTextEnabled: options?.mediaTextEnabled ?? null
	});
}

/// 更新已注册根目录的 `.gitignore` / OCR / 媒体文字开关并立即做单根增量对账。
export function setIndexedRootOptions(
	dir: string,
	options: FolderOptions
): Promise<IndexedRoot> {
	return invoke('set_indexed_root_options', {
		dir,
		respectGitignore: options.respectGitignore ?? null,
		ocrEnabled: options.ocrEnabled ?? null,
		mediaTextEnabled: options.mediaTextEnabled ?? null
	});
}

/// 当前生效的全局呼出快捷键，`tauri-plugin-global-shortcut` 的原始格式
/// （如 "Alt+Backquote"）——快捷键速查浮层拿去做人类可读的转换再显示。
export function getHotkey(): Promise<string> {
	return invoke('get_hotkey');
}

/// 按扩展名（不带点，小写与否都行）取系统关联图标的 PNG data URI，
/// 取不到返回 null——由调用方（FileIcon 组件）回落到手绘图标。
export function fileIcon(ext: string): Promise<string | null> {
	return invoke('file_icon', { ext });
}

/// 图钉固定开关：会话级，不落盘。固定期间失焦不再自动隐藏浮窗
/// （见 Rust 侧 autohide.rs 的 AutoHideSuppressor）。
export function setPinned(pinned: boolean): Promise<void> {
	return invoke('set_pinned', { pinned });
}

/// 结果行右键：在给定路径上弹出 Win32 原生上下文菜单（打开/打开所在
/// 文件夹/复制路径/复制文件名），菜单本身由 Rust 侧构造和处理，这里只是
/// 触发弹出，不需要等待用户选了哪一项。
export function showResultContextMenu(path: string): Promise<void> {
	return invoke('show_result_context_menu', { path });
}

/// 呼出延迟性能埋点：窗口 `dowse://shown` 之后确认首帧真正绘制完成（双重
/// requestAnimationFrame）才调这个，让 Rust 侧拿热键回调进入的单调时钟算
/// 差值打日志。非热键触发的显示（比如托盘点击）Rust 侧没有起始时刻，
/// 命令内部会静默跳过，前端不需要关心这个区分。
export function reportShownPerf(): Promise<void> {
	return invoke('report_shown_perf');
}

/// 击键到渲染性能埋点：搜索防抖触发、拿到结果、DOM 渲染完成后调一次。
/// `e2eMs` 含防抖等待（触发输入事件到渲染完成），`netMs` 不含（发起后端
/// 调用到渲染完成），`debounceMs` 是当前防抖窗口，一并打进日志避免端到端
/// 数字被误读。
export function reportSearchPerf(e2eMs: number, netMs: number, debounceMs: number): Promise<void> {
	return invoke('report_search_perf', { e2eMs, netMs, debounceMs });
}

/// Esc 收起浮窗。不用 `@tauri-apps/api/window` 的 `getCurrentWindow().hide()`——
/// 那走的是 Tauri core 插件的 `window|hide` 权限点，默认 capability 没放开，
/// 真机上会被 ACL 拒绝。这里走自定义命令，复用全局呼出快捷键同一条隐藏路径，
/// 自定义命令不受 ACL 权限点约束。
export function hideWindow(): Promise<void> {
	return invoke('hide_window');
}

/// 索引规则面板 Ctrl+, 打开时拉一次当前规则填表单初值。
export function getRules(): Promise<IndexRules> {
	return invoke('get_rules');
}

/// 索引规则面板"保存"：`maxFileMb` 必须是非负整数（Rust 侧是 u64，负数/小数
/// 会在反序列化阶段直接报错，调用方要先归一；0 会被 Rust 侧兜底成 1）；
/// 列表项的 trim/去空/大小写/去重由 Rust 侧统一处理，前端不用重复一遍
/// 规范化逻辑。返回规范化之后的最终值，用来回填表单，让展示的就是落盘的样子。
export function setRules(
	excludeDirs: string[],
	excludeExts: string[],
	extraTextExts: string[],
	maxFileMb: number,
	maxTextFileMb: number | null,
	skipCloudPlaceholders: boolean,
	respectGitignore: boolean,
	saveEveryMin: number,
	readThreads: number
): Promise<IndexRules> {
	return invoke('set_rules', {
		excludeDirs,
		excludeExts,
		extraTextExts,
		maxFileMb,
		maxTextFileMb,
		skipCloudPlaceholders,
		respectGitignore,
		saveEveryMin,
		readThreads
	});
}

/// 设置面板打开时拉一次通用区（改键/自启/语言）的全部初值。
export function getConfig(): Promise<AppSettings> {
	return invoke('get_config');
}

/// 读取后端 `config.json` 中原子持久化的最近搜索历史（最新在前）。
export function getSearchHistory(): Promise<string[]> {
	return invoke('get_search_history');
}

/// 将最近搜索历史原子落盘到后端 `config.json`。
export function setSearchHistory(entries: string[]): Promise<string[]> {
	return invoke('set_search_history', { entries });
}

/// 设置面板"改键"：`hotkey` 是 `tauri-plugin-global-shortcut` 认的格式
/// （如 "Ctrl+Alt+KeyK"，修饰键在前、一个主键在后）。注册失败（多半被别的
/// 程序占用）时 Promise reject，错误文案里说清楚——Rust 侧已回滚到旧键。
export function setHotkey(hotkey: string): Promise<void> {
	return invoke('set_hotkey', { hotkey });
}

/// 设置面板"开机自启"——复用托盘同一条命令路径。系统拒绝写自启项时 reject，
/// 调用方据此回滚 UI 勾选态。
export function setAutostart(enabled: boolean): Promise<void> {
	return invoke('set_autostart', { enabled });
}

/// 设置面板"界面语言"：只落盘，重启后生效（不做运行时热切换，见 i18n.ts）。
export function setLang(lang: LangOption): Promise<void> {
	return invoke('set_lang', { lang });
}

/// 设置面板"外观主题"：落盘并同步窗口原生深浅色提示，前端立即热切换。
export function setTheme(theme: ThemeOption): Promise<void> {
	return invoke('set_theme', { theme });
}

/// 界面缩放比例（Issue #120）：通过 WebView 原生 `set_zoom` 即时生效并落盘到 config.json。
export function setUiScale(scale: number): Promise<number> {
	return invoke('set_ui_scale', { scale });
}

/// 查询当前索引存储目录、可用性、落盘占用与磁盘剩余空间。
export function getStorageInfo(): Promise<StorageInfo> {
	return invoke('get_storage_info');
}

/// 将索引及元数据/规则/OCR 缓存安全迁移到目标目录；传入 `null` 表示恢复默认目录。
export function migrateStorage(targetDir: string | null): Promise<MigrateStorageResult> {
	return invoke('migrate_storage', { targetDir });
}

/// 在文件资源管理器中打开当前索引存储目录。
export function openStorageDir(): Promise<void> {
	return invoke('open_storage_dir');
}

/// 切换主窗口最大化/还原，返回切换后的最大化状态（Issue #64）。
export function toggleMaximize(): Promise<boolean> {
	return invoke('toggle_maximize');
}

/// 查询主窗口当前是否处于最大化状态。
export function isMaximized(): Promise<boolean> {
	return invoke('is_maximized');
}

/// 持久化当前普通态（非最大化）窗口逻辑尺寸。
export function saveWindowSize(): Promise<void> {
	return invoke('save_window_size');
}

/// 重置已保存的自定义窗口坐标并回到当前显示器居中偏上位置（Issue #41）。
export function resetWindowPosition(): Promise<void> {
	return invoke('reset_window_position');
}

/// 列出当前已注册的全部索引根目录及各自文档数。
export function listIndexedRoots(): Promise<IndexedRoot[]> {
	return invoke('list_indexed_roots');
}

/// 重建指定的单个索引根目录（不触碰其它已注册根）。
export function rebuildSingleRoot(dir: string): Promise<IndexStats> {
	return invoke('rebuild_single_root', { dir });
}

/// 移除指定的单个索引根目录。
export function removeIndexedRoot(dir: string): Promise<RemoveRootStats> {
	return invoke('remove_indexed_root', { dir });
}

/// 重建当前全部已注册的索引根目录（1 个根走代际全量重建，2+ 个根逐根无损重建）。
export function rebuildAllRoots(): Promise<IndexStats> {
	return invoke('rebuild_all_roots');
}

/// 获取本机真实存在的常用推荐目录（桌面 / 文档 / 下载），供首次冷启动一键建索引。
export function getRecommendedDirs(): Promise<RecommendedDir[]> {
	return invoke('get_recommended_dirs');
}

/// 获取当前版本号、`dowse` CLI 路径及 Claude Code / Antigravity / Claude Desktop MCP 配置。
export function getMcpInfo(): Promise<McpInfo> {
	return invoke('get_mcp_info');
}

/// 打开官方白名单内的外部链接（GitHub Releases / 官方文档）。
export function openExternalUrl(url: string): Promise<void> {
	return invoke('open_external_url', { url });
}

/// 复制文本到系统剪贴板：优先使用 WebView 标准剪贴板 API，受限时回退 Tauri clipboard-manager 插件。
export async function copyText(text: string): Promise<void> {
	if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
		try {
			await navigator.clipboard.writeText(text);
			return;
		} catch {
			// Fall back to Tauri clipboard-manager plugin below.
		}
	}
	await invoke('plugin:clipboard-manager|write_text', { text });
}

/// 当用户手动选择裸盘符根目录（如 `C:\` 或 `D:\`）时弹出温和确认，避免误扫整盘系统与临时文件。
export async function confirmDriveRootIfNeeded(dir: string): Promise<boolean> {
	if (!isBareDriveRoot(dir)) return true;
	const label = formatDriveRootLabel(dir);
	return confirm(t.driveRootConfirmBody(label), {
		title: t.driveRootConfirmTitle,
		kind: 'warning',
		okLabel: t.driveRootConfirmOk,
		cancelLabel: t.driveRootConfirmCancel
	});
}
