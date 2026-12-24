// 界面中英双语字典。根布局先读取 config.lang，再挂载页面；设置修改仍在重启后生效。
// localStorage 仅作为读取配置失败时的启动兜底，不覆盖后端的权威设置。
import type { LangOption } from './types';

export const LANG_OVERRIDE_KEY = 'dowse.lang-override';

function resolveIsZh(): boolean {
	let override: string | null = null;
	try {
		override = localStorage.getItem(LANG_OVERRIDE_KEY);
	} catch {
		// localStorage 不可用（隐私模式等）就当没有覆盖，回落系统语言。
	}
	if (override === 'zh') return true;
	if (override === 'en') return false;
	return navigator.language.toLowerCase().startsWith('zh');
}

export let isZh = resolveIsZh();

interface Strings {
	// 类型筛选下拉
	filterAll: string;
	filterDoc: string;
	filterCode: string;
	filterImage: string;
	filterIdleLabel: string;
	// 排序下拉
	sortRelevance: string;
	sortNewest: string;
	sortOldest: string;
	sortLargest: string;
	sortIdleLabel: string;
	// 搜索框
	searchPlaceholder: string;
	// 结果计数分成前后缀，中间夹一个带滚动动画的数字组件
	resultsPrefix: string;
	resultsSuffix: string;
	previousPage: string;
	nextPage: string;
	pageStatus: (page: number, total: number) => string;
	// 目录选择对话框标题
	dialogPickIndexFolder: string;
	dialogAddFolder: string;
	dialogPickStorageFolder: string;
	dialogPickEditorExe: string;
	dialogEditorFilterName: string;
	// toast
	toastOpenFailed: (err: string) => string;
	toastRevealFailed: (err: string) => string;
	toastPathCopied: string;
	toastCopyFailed: string;
	toastRebuildDone: (n: number) => string;
	toastRebuildFailed: (err: string) => string;
	toastFolderRemoved: (n: number) => string;
	toastUiScale: (percent: string) => string;
	// OCR 进度条
	ocrProgressLabel: string;
	// 预览区
	previewSelectHint: string;
	ocrLoading: string;
	ocrCaption: string;
	imageViewer: string;
	closeImageViewer: string;
	imageFit: string;
	imageFitWidth: string;
	imageZoomIn: string;
	imageZoomOut: string;
	imageLoadFailed: string;
	imageEnlarge: string;

	ocrEmpty: string;
	previewLoading: string;
	previewEmpty: string;
	previewPageBadge: (page: number) => string;
	previewLineBadge: (line: number) => string;
	previewLineJumpBadge: (line: number, editor: string) => string;
	previewOpenAtLineHint: (editor: string, line: number) => string;
	previewPrevMatch: string;
	previewNextMatch: string;
	previewPrevMatchHint: string;
	previewNextMatchHint: string;
	previewMatchNavLabel: (current: number, total: number) => string;
	resizePreviewPane: string;
	// 结果列表 aria
	resultListLabel: string;
	// 图钉与窗口最大化
	pinUnpin: string;
	pin: string;
	windowMaximize: string;
	windowRestore: string;
	// 底部快捷键条
	scHide: string;
	scCopyPath: string;
	scReveal: string;
	scOpen: string;
	// 空态
	esTypeToSearch: string;
	esSearchHelp: string;
	esIndexSummary: (docs: string, folders: number) => string;
	esIndexedFoldersLabel: string;
	esScopeToFolderHint: (path: string) => string;
	esShowAllFolders: (count: number) => string;
	esCollapseFolders: string;
	esManageFolders: string;
	esAddFolder: string;
	esNoIndexTitle: string;
	esNoIndexSub: string;
	esPickAndIndex: string;
	esCountUnit: string;
	esStageScanning: string;
	esStageIndexing: string;
	esStageCommitting: string;
	esStageMerging: string;
	esScannedUnit: string;
	esProgressOfTotal: (total: string, percent: number) => string;
	esCommittingHint: string;
	esMergingHint: string;
	esErrorTitle: string;
	esUnknownError: string;
	esRepick: string;
	esRetryAddFolder: string;
	esRetryRebuild: string;
	esBackToSearch: string;
	esNoMatch: (numDocs: number) => string;
	esNoMatchSub: string;
	// 建索引报告里"因体积超限跳过"的补充说明（有才展示）
	esSkippedOversize: (n: number) => string;
	// 搜索历史（空态区域上方，输入框为空时展示）
	historyTitle: string;
	historyClear: string;
	historyLabel: string;
	// 建索引完成冷报告 + 秒数格式
	formatSeconds: (seconds: number) => string;
	indexReport: (indexed: string, seconds: string) => string;
	// 快捷键速查浮层
	soCardTitle: string;
	soScrimLabel: string;
	soDialogLabel: string;
	soShow: string;
	soHide: string;
	soMaximize: string;
	soNavigate: string;
	soPreviewMatches: string;
	soOpen: string;
	soOpenAtLine: string;
	soRevealFolder: string;
	soCopyPath: string;
	soFilterType: string;
	soSort: string;
	soPin: string;
	soUiZoom: string;
	soCheatSheet: string;
	soSettings: string;
	// 设置面板（Ctrl+, 打开）：分区标题 + 通用区各项
	setTitle: string;
	setCloseLabel: string;
	setTabGeneral: string;
	setTabRules: string;
	// 通用区 - 呼出快捷键改键
	setHotkeyLabel: string;
	setHotkeyHint: string;
	setHotkeyChange: string;
	setHotkeyCapturing: string;
	setHotkeyConfirm: string;
	setHotkeyCancel: string;
	setHotkeyNeedModifier: string;
	setHotkeySaved: string;
	setHotkeyFailed: (err: string) => string;
	// 通用区 - 开机自启
	setAutostartLabel: string;
	// 通用区 - 外观主题
	setThemeLabel: string;
	setThemeAuto: string;
	setThemeLight: string;
	setThemeDark: string;
	// 通用区 - 界面缩放
	setUiScaleLabel: string;
	setUiScaleDecrease: string;
	setUiScaleIncrease: string;
	setUiScaleReset: string;
	setUiScaleResetHint: string;
	setUiScaleHint: string;
	// 通用区 - 界面语言
	setLangLabel: string;
	setLangAuto: string;
	setLangZh: string;
	setLangEn: string;
	setLangRestartHint: string;
	// 通用区 - 直达行号编辑器
	setEditorLabel: string;
	setEditorAuto: (name: string | null) => string;
	setEditorSystem: string;
	setEditorCustom: string;
	setEditorCustomNamed: (name: string) => string;
	setEditorMissingOption: (id: string) => string;
	setEditorChooseApp: string;
	setEditorHint: string;
	setEditorMissingHint: string;
	setEditorSaveFailed: (err: string) => string;
	// 通用区 - 开/关两态（开机自启）
	setOn: string;
	setOff: string;
	// 通用区 - 索引存储位置（Issue #71）
	setStorageLabel: string;
	setStorageUsage: (used: string, free: string | null) => string;
	setStorageChange: string;
	setStorageOpen: string;
	setStorageReset: string;
	setStorageMigrating: string;
	setStorageMigrated: (copied: string, hadIndex: boolean) => string;
	setStorageMigratedWithWarning: (warning: string) => string;
	setStorageMigrateFailed: (err: string) => string;
	setStorageUnavailable: string;
	setStorageHint: string;
	setStorageLoadFailed: string;
	formatBytes: (bytes: number) => string;
	// 索引规则面板（Ctrl+, 打开）
	rpTitle: string;
	rpCloseLabel: string;
	rpExcludeDirsLabel: string;
	rpExcludeDirsHint: string;
	rpExcludeExtsLabel: string;
	rpExcludeExtsHint: string;
	rpExtraExtsLabel: string;
	rpExtraExtsHint: string;
	rpMaxFileMbLabel: string;
	rpMaxTextFileMbLabel: string;
	rpMaxTextFileMbHint: string;
	rpSkipCloudLabel: string;
	rpSkipCloudHint: string;
	rpRespectGitignoreLabel: string;
	rpRespectGitignoreHint: string;
	rpSave: string;
	rpSaving: string;
	rpSaved: string;
	rpSaveFailed: (err: string) => string;
	rpLoadFailed: string;
	rpRebuildNow: string;
	rpRebuildMultiRootHint: string;
	rpRebuildNoIndexHint: string;
	// 多根目录管理 / 冷启动快捷目录 / 窗口位置 / AI·MCP 与版本信息
	setTabMcp: string;
	esNoIndexQuickHint: string;
	esQuickDesktop: string;
	esQuickDocuments: string;
	esQuickDownloads: string;
	esChooseOtherFolder: string;
	driveRootConfirmTitle: string;
	driveRootConfirmBody: (drive: string) => string;
	driveRootConfirmOk: string;
	driveRootConfirmCancel: string;
	setFoldersLabel: string;
	setFoldersAdd: string;
	setFoldersEmpty: string;
	setFoldersFilterPlaceholder: string;
	setFoldersFilterCount: (shown: number, total: number) => string;
	setFoldersNoMatch: string;
	setFolderDocs: (count: string) => string;
	setFolderRebuild: string;
	setFolderRemove: string;
	setFolderRebuilding: string;
	setFolderAdding: string;
	setFolderRemoving: string;
	setFolderRebuilt: (count: string) => string;
	setFolderAdded: (count: string) => string;
	setFolderRemoved: (count: string) => string;
	rpSaveAndRebuild: string;
	setWindowPosLabel: string;
	setWindowPosReset: string;
	setWindowPosResetDone: string;
	setVersionLabel: (version: string) => string;
	setCheckUpdates: string;
	mcpIntroTitle: string;
	mcpIntroDesc: string;
	mcpPillSecurity: string;
	mcpPillArch: string;
	mcpToolsLabel: string;
	mcpPromptsLabel: string;
	mcpBinaryLabel: string;
	mcpClaudeCodeLabel: string;
	mcpJsonLabel: string;
	mcpCodexLabel: string;
	mcpCopy: string;
	mcpCopyJson: string;
	mcpCopyToml: string;
	mcpCopied: string;
}

const zh: Strings = {
	filterAll: '全部',
	filterDoc: '文档',
	filterCode: '代码',
	filterImage: '图片',
	filterIdleLabel: '全部类型',
	sortRelevance: '相关性',
	sortNewest: '最新优先',
	sortOldest: '最旧优先',
	sortLargest: '最大优先',
	sortIdleLabel: '相关性',
	searchPlaceholder: '搜文件名或内容…',
	resultsPrefix: '结果 · ',
	resultsSuffix: ' 条',
	previousPage: '上一页',
	nextPage: '下一页',
	pageStatus: (page, total) => `第 ${page} 页，共 ${total} 页`,
	dialogPickIndexFolder: '选择要索引的目录',
	dialogAddFolder: '选择要添加的文件夹',
	dialogPickStorageFolder: '选择索引存储目录',
	dialogPickEditorExe: '选择要使用的编辑器程序',
	dialogEditorFilterName: '可执行程序',
	toastOpenFailed: (err) => `文件打开失败：${err}`,
	toastRevealFailed: (err) => `定位文件夹失败：${err}`,
	toastPathCopied: '路径已复制。',
	toastCopyFailed: '复制失败。',
	toastRebuildDone: (n) => `索引重建完成，收录 ${n} 个文件。`,
	toastRebuildFailed: (err) => `索引重建失败：${err}`,
	toastFolderRemoved: (n) => `已移除该文件夹，删除 ${n} 篇文档。`,
	toastUiScale: (percent) => `界面缩放 ${percent}`,
	ocrProgressLabel: '图片识别',
	previewSelectHint: '选中结果后在此查看预览。',
	ocrLoading: '识别文字加载中…',
	ocrCaption: '图中文字（OCR 识别）',
	imageViewer: '图片查看',
	closeImageViewer: '返回预览',
	imageFit: '适应窗口',
	imageFitWidth: '适应宽度',
	imageZoomIn: '放大',
	imageZoomOut: '缩小',
	imageLoadFailed: '图片加载失败',
	imageEnlarge: '放大查看',

	ocrEmpty: '没有识别到文字，或者还在后台排队处理。',
	previewLoading: '加载中…',
	previewEmpty: '没有可预览的文本内容。',
	previewPageBadge: (page) => `第 ${page} 页`,
	previewLineBadge: (line) => `第 ${line} 行`,
	previewLineJumpBadge: (line, editor) => `第 ${line} 行 · ${editor} ↗`,
	previewOpenAtLineHint: (editor, line) =>
		`在 ${editor} 中直达第 ${line} 行 · Ctrl+Shift+Enter`,
	previewPrevMatch: '上一处命中',
	previewNextMatch: '下一处命中',
	previewPrevMatchHint: '上一处命中 · Alt+↑',
	previewNextMatchHint: '下一处命中 · Alt+↓',
	previewMatchNavLabel: (current, total) => `文内命中 ${current} / ${total}`,
	resizePreviewPane: '调整结果与预览区域宽度',
	resultListLabel: '搜索结果',
	pinUnpin: '取消固定（恢复失焦自动隐藏）',
	pin: '固定（失焦不再自动隐藏）',
	windowMaximize: '最大化窗口',
	windowRestore: '还原窗口',
	scHide: '隐藏',
	scCopyPath: '复制路径',
	scReveal: '打开所在文件夹',
	scOpen: '打开',
	esTypeToSearch: '键入即搜。',
	esSearchHelp: '可搜文件名、正文与截图文字，空格或逗号分隔多词取交集，text:词 仅搜正文。',
	esIndexSummary: (docs, folders) => `已索引 ${docs} 篇内容 · ${folders} 个文件夹`,
	esIndexedFoldersLabel: '已索引目录快捷筛选',
	esScopeToFolderHint: (path) => `点击限定在此目录内搜索：${path}`,
	esShowAllFolders: (count) => `展开全部 ${count} 个目录`,
	esCollapseFolders: '收起',
	esManageFolders: '管理目录',
	esAddFolder: '添加文件夹',
	esNoIndexTitle: '尚未建立索引。',
	esNoIndexSub: '选择一个目录开始建索引，之后可在托盘菜单重建。',
	esPickAndIndex: '选择目录并建索引',
	esCountUnit: '篇',
	esStageScanning: '正在扫描文件',
	esStageIndexing: '正在建立索引',
	esStageCommitting: '正在提交索引',
	esStageMerging: '正在优化索引',
	esScannedUnit: '已发现文件',
	esProgressOfTotal: (total, percent) => `共 ${total} 个文件 · ${percent}%`,
	esCommittingHint: '正在将索引写入磁盘，请稍候…',
	esMergingHint: '正在合并索引段，即将完成…',
	esErrorTitle: '索引操作失败。',
	esUnknownError: '未知错误。',
	esRepick: '重新选择目录',
	esRetryAddFolder: '重新添加文件夹',
	esRetryRebuild: '重试重建',
	esBackToSearch: '返回搜索',
	esNoMatch: (numDocs) =>
		`没有匹配的结果。索引包含 ${numDocs.toLocaleString('en-US')} 篇文档。`,
	esNoMatchSub: '换一个查询词，或确认文件在已建索引的目录中。',
	esSkippedOversize: (n) => `其中 ${n} 个因体积超限跳过。`,
	historyTitle: '最近搜索',
	historyClear: '清空',
	historyLabel: '最近搜索列表',
	formatSeconds: (seconds) => (seconds < 10 ? `${seconds.toFixed(1)} 秒` : `${Math.round(seconds)} 秒`),
	indexReport: (indexed, seconds) => `${indexed} 篇，${seconds}。`,
	soCardTitle: '快捷键',
	soScrimLabel: '关闭快捷键速查（按任意键或点击）',
	soDialogLabel: '快捷键速查',
	soShow: '呼出',
	soHide: '隐藏',
	soMaximize: '最大化',
	soNavigate: '导航',
	soPreviewMatches: '文内命中跳转',
	soOpen: '打开',
	soOpenAtLine: '直达命中行',
	soRevealFolder: '跳转文件夹',
	soCopyPath: '复制路径',
	soFilterType: '筛选类型',
	soSort: '排序',
	soPin: '固定',
	soUiZoom: '界面缩放',
	soCheatSheet: '速查',
	soSettings: '设置',
	setTitle: '设置',
	setCloseLabel: '关闭设置面板',
	setTabGeneral: '通用',
	setTabRules: '索引与规则',
	setHotkeyLabel: '呼出快捷键',
	setHotkeyHint: '需包含至少一个修饰键（Ctrl / Alt / Shift / Win）加一个主键。',
	setHotkeyChange: '改键',
	setHotkeyCapturing: '按下新的组合键…（Esc 取消）',
	setHotkeyConfirm: '确认',
	setHotkeyCancel: '取消',
	setHotkeyNeedModifier: '至少需要一个修饰键（Ctrl / Alt / Shift / Win）。',
	setHotkeySaved: '快捷键已更新。',
	setHotkeyFailed: (err) => `改键失败：${err}`,
	setAutostartLabel: '开机自启',
	setThemeLabel: '外观主题',
	setThemeAuto: '跟随系统',
	setThemeLight: '白昼画纸',
	setThemeDark: '烟熏云母',
	setUiScaleLabel: '界面缩放',
	setUiScaleDecrease: '缩小界面',
	setUiScaleIncrease: '放大界面',
	setUiScaleReset: '重置',
	setUiScaleResetHint: '点击重置为 100%（Ctrl+0）',
	setUiScaleHint: '支持 Ctrl+= / Ctrl+- 缩放、Ctrl+0 重置，仅作用于本窗口。',
	setLangLabel: '界面语言',
	setLangAuto: '跟随系统',
	setLangZh: '中文',
	setLangEn: 'English',
	setLangRestartHint: '重启后生效。',
	setEditorLabel: '直达行号编辑器',
	setEditorAuto: (name) => (name ? `自动检测（${name}）` : '自动检测（未找到）'),
	setEditorSystem: '仅用系统默认程序',
	setEditorCustom: '自定义程序…',
	setEditorCustomNamed: (name) => `自定义（${name}）`,
	setEditorMissingOption: (id) => `${id}（未找到）`,
	setEditorChooseApp: '选择程序…',
	setEditorHint:
		'点击预览区行号或按 Ctrl+Shift+Enter 时用所选软件打开；选「仅用系统默认程序」时只显示行号并用系统默认程序打开。',
	setEditorMissingHint: '当前所选程序未找到，暂回退系统默认程序，请重新选择。',
	setEditorSaveFailed: (err) => `设置失败：${err}`,
	setOn: '开',
	setOff: '关',
	setStorageLabel: '索引存储位置',
	setStorageUsage: (used, free) => (free ? `已占 ${used} · 剩余 ${free}` : `已占 ${used}`),
	setStorageChange: '更改位置…',
	setStorageOpen: '打开文件夹',
	setStorageReset: '恢复默认',
	setStorageMigrating: '正在迁移索引数据并校验，请勿关闭程序…',
	setStorageMigrated: (copied, hadIndex) =>
		hadIndex ? `迁移完成（已复制 ${copied}），已自动切换并校验通过。` : '存储位置已更新。',
	setStorageMigratedWithWarning: (warning) =>
		`已切换到新位置，但部分旧文件未能自动清理：${warning}`,
	setStorageMigrateFailed: (err) => `迁移失败（原索引未受影响）：${err}`,
	setStorageUnavailable: '当前自定义存储目录不可访问；不会自动回退到系统盘，请重新连接磁盘或切换到可用目录。',
	setStorageHint: '索引数据、规则与 OCR 缓存会整体迁移，CLI 与 MCP 自动同步。',
	setStorageLoadFailed: '无法读取索引存储信息。',
	formatBytes: (bytes) => {
		if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
		if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
		if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
		return `${bytes} B`;
	},
	rpTitle: '索引规则',
	rpCloseLabel: '关闭索引规则面板',
	rpExcludeDirsLabel: '排除目录',
	rpExcludeDirsHint: '目录名，逗号或换行分隔（如 node_modules, dist）。以 . 开头的目录始终排除，不用列出来。',
	rpExcludeExtsLabel: '排除扩展名',
	rpExcludeExtsHint: '不含点，逗号分隔（如 csv, tsv, log）。优先级高于内建白名单、文档与图片 OCR。',
	rpExtraExtsLabel: '追加文本扩展名',
	rpExtraExtsHint: '不含点，逗号分隔（如 rst, adoc）。在内建白名单之外追加，不是覆盖。',
	rpMaxFileMbLabel: '单文件体积上限（MB）',
	rpMaxTextFileMbLabel: '纯文本体积上限（MB）',
	rpMaxTextFileMbHint: '留空则跟随上方单文件上限；设为 1–2 MB 可挡住临时大 CSV/JSON/日志，不影响大 PDF 或 Office 文档。',
	rpSkipCloudLabel: '跳过云盘未下载文件',
	rpSkipCloudHint: '跳过 OneDrive、iCloud、群晖 NAS 等云端占位文件，避免建索引或监听时触发自动下载。',
	rpRespectGitignoreLabel: '尊重 .gitignore 规则',
	rpRespectGitignoreHint: '跳过 .gitignore 忽略的构建产物与临时文件；.dowseignore 始终生效且优先级高于 .gitignore。',
	rpSave: '保存',
	rpSaving: '保存中…',
	rpSaved: '已保存，重建索引后完全生效。',
	rpSaveFailed: (err) => `保存失败：${err}`,
	rpLoadFailed: '规则加载失败，已显示默认值。',
	rpRebuildNow: '立即重建',
	rpRebuildMultiRootHint: '已注册多个索引目录，请到托盘菜单里逐个重建。',
	rpRebuildNoIndexHint: '还没有索引目录，先在上方添加一个文件夹。',
	setTabMcp: 'AI / MCP',
	esNoIndexQuickHint: '一键索引常用文件夹，或手动指定任意目录。',
	esQuickDesktop: '桌面',
	esQuickDocuments: '文档',
	esQuickDownloads: '下载',
	esChooseOtherFolder: '选择其他文件夹…',
	driveRootConfirmTitle: '确认索引整个磁盘根目录？',
	driveRootConfirmBody: (drive) =>
		`${drive} 是整个磁盘根目录，直接建索引会扫描大量系统与临时文件，耗时显著增加。通常建议优先选择具体的工作文件夹。\n\n确定仍要索引整个 ${drive} 吗？`,
	driveRootConfirmOk: '继续索引',
	driveRootConfirmCancel: '取消',
	setFoldersLabel: '索引目录',
	setFoldersAdd: '+ 添加文件夹',
	setFoldersEmpty: '尚未添加索引目录。',
	setFoldersFilterPlaceholder: '筛选文件夹名称或路径…',
	setFoldersFilterCount: (shown, total) => `${shown} / ${total}`,
	setFoldersNoMatch: '没有匹配的索引目录。',
	setFolderDocs: (count) => `${count} 篇`,
	setFolderRebuild: '重建',
	setFolderRemove: '移除',
	setFolderRebuilding: '正在重建该目录索引…',
	setFolderAdding: '正在索引新文件夹…',
	setFolderRemoving: '正在移除目录…',
	setFolderRebuilt: (count) => `已重建该目录，收录 ${count} 篇文档。`,
	setFolderAdded: (count) => `已添加文件夹，收录 ${count} 篇文档。`,
	setFolderRemoved: (count) => `已移除该目录，清理 ${count} 篇文档。`,
	rpSaveAndRebuild: '保存并立即重建',
	setWindowPosLabel: '窗口位置',
	setWindowPosReset: '重置位置',
	setWindowPosResetDone: '已恢复默认居中偏上位置。',
	setVersionLabel: (version) => `Dowse v${version}`,
	setCheckUpdates: '检查更新',
	mcpIntroTitle: '本地只读 MCP 检索引擎',
	mcpIntroDesc:
		'通过 stdio 将本地全文与截图 OCR 索引接入 Claude Code、Antigravity、Claude Desktop 与 Codex CLI，全程离线无上传。',
	mcpPillSecurity: '只读快照 · 敏感凭据隔离 (.env / .ssh / 私钥)',
	mcpPillArch: '多路 RRF 融合 · 近期时间线 · 页码/字符锚点直跳',
	mcpToolsLabel: '工具',
	mcpPromptsLabel: '指令',
	mcpBinaryLabel: 'CLI 可执行文件',
	mcpClaudeCodeLabel: 'Claude Code 一键接入',
	mcpJsonLabel: 'Antigravity / Claude Desktop 配置',
	mcpCodexLabel: 'Codex CLI (~/.codex/config.toml)',
	mcpCopy: '复制',
	mcpCopyJson: '复制 JSON',
	mcpCopyToml: '复制 TOML',
	mcpCopied: '已复制 ✓'
};

const en: Strings = {
	filterAll: 'All',
	filterDoc: 'Docs',
	filterCode: 'Code',
	filterImage: 'Images',
	filterIdleLabel: 'All types',
	sortRelevance: 'Relevance',
	sortNewest: 'Newest',
	sortOldest: 'Oldest',
	sortLargest: 'Largest',
	sortIdleLabel: 'Relevance',
	searchPlaceholder: 'Search names or contents…',
	resultsPrefix: 'Results · ',
	resultsSuffix: '',
	previousPage: 'Previous page',
	nextPage: 'Next page',
	pageStatus: (page, total) => `Page ${page} of ${total}`,
	dialogPickIndexFolder: 'Choose a folder to index',
	dialogAddFolder: 'Choose a folder to add',
	dialogPickStorageFolder: 'Choose index storage folder',
	dialogPickEditorExe: 'Choose editor executable',
	dialogEditorFilterName: 'Executable',
	toastOpenFailed: (err) => `Could not open file: ${err}`,
	toastRevealFailed: (err) => `Could not reveal folder: ${err}`,
	toastPathCopied: 'Path copied.',
	toastCopyFailed: 'Copy failed.',
	toastRebuildDone: (n) => `Index rebuilt. ${n} files indexed.`,
	toastRebuildFailed: (err) => `Index rebuild failed: ${err}`,
	toastFolderRemoved: (n) => `Folder removed. ${n} documents dropped.`,
	toastUiScale: (percent) => `UI scale ${percent}`,
	ocrProgressLabel: 'Image OCR',
	previewSelectHint: 'Select a result to preview it here.',
	ocrLoading: 'Loading recognized text…',
	ocrCaption: 'Text in image (OCR)',
	imageViewer: 'Image viewer',
	closeImageViewer: 'Back to preview',
	imageFit: 'Fit window',
	imageFitWidth: 'Fit width',
	imageZoomIn: 'Zoom in',
	imageZoomOut: 'Zoom out',
	imageLoadFailed: 'Could not load image',
	imageEnlarge: 'Enlarge image',

	ocrEmpty: 'No text recognized, or still queued in the background.',
	previewLoading: 'Loading…',
	previewEmpty: 'No previewable text content.',
	previewPageBadge: (page) => `Page ${page}`,
	previewLineBadge: (line) => `Line ${line}`,
	previewLineJumpBadge: (line, editor) => `Line ${line} · ${editor} ↗`,
	previewOpenAtLineHint: (editor, line) =>
		`Open at line ${line} in ${editor} · Ctrl+Shift+Enter`,
	previewPrevMatch: 'Previous match',
	previewNextMatch: 'Next match',
	previewPrevMatchHint: 'Previous match · Alt+↑',
	previewNextMatchHint: 'Next match · Alt+↓',
	previewMatchNavLabel: (current, total) => `Match ${current} of ${total} in file`,
	resizePreviewPane: 'Resize results and preview panes',
	resultListLabel: 'Search results',
	pinUnpin: 'Unpin (resume auto-hide on blur)',
	pin: 'Pin (stop auto-hide on blur)',
	windowMaximize: 'Maximize window',
	windowRestore: 'Restore window',
	scHide: 'Hide',
	scCopyPath: 'Copy path',
	scReveal: 'Reveal in File Explorer',
	scOpen: 'Open',
	esTypeToSearch: 'Type to search.',
	esSearchHelp: 'Search file names, document contents, and screenshot text. Separate tags with spaces or commas (AND); use text:word for body-only matches.',
	esIndexSummary: (docs, folders) =>
		`${docs} indexed items · ${folders} ${folders === 1 ? 'folder' : 'folders'}`,
	esIndexedFoldersLabel: 'Indexed folder filters',
	esScopeToFolderHint: (path) => `Click to search within: ${path}`,
	esShowAllFolders: (count) => `Show all ${count} folders`,
	esCollapseFolders: 'Collapse',
	esManageFolders: 'Manage folders',
	esAddFolder: 'Add folder',
	esNoIndexTitle: 'No index yet.',
	esNoIndexSub: 'Pick a folder to start indexing. You can rebuild later from the tray menu.',
	esPickAndIndex: 'Pick a folder and index',
	esCountUnit: 'docs',
	esStageScanning: 'Scanning files',
	esStageIndexing: 'Indexing files',
	esStageCommitting: 'Committing index',
	esStageMerging: 'Optimizing index',
	esScannedUnit: 'files found',
	esProgressOfTotal: (total, percent) => `of ${total} files · ${percent}%`,
	esCommittingHint: 'Writing index to disk…',
	esMergingHint: 'Merging index segments, almost done…',
	esErrorTitle: 'Indexing failed.',
	esUnknownError: 'Unknown error.',
	esRepick: 'Pick another folder',
	esRetryAddFolder: 'Add another folder',
	esRetryRebuild: 'Retry rebuild',
	esBackToSearch: 'Back to search',
	esNoMatch: (numDocs) =>
		`No matches. The index holds ${numDocs.toLocaleString('en-US')} documents.`,
	esNoMatchSub: 'Try another query, or check the file is in an indexed folder.',
	esSkippedOversize: (n) => `${n} skipped for exceeding the size limit.`,
	historyTitle: 'Recent searches',
	historyClear: 'Clear',
	historyLabel: 'Recent searches list',
	formatSeconds: (seconds) => (seconds < 10 ? `${seconds.toFixed(1)} seconds` : `${Math.round(seconds)} seconds`),
	indexReport: (indexed, seconds) => `${indexed} documents, ${seconds}.`,
	soCardTitle: 'Shortcuts',
	soScrimLabel: 'Close shortcut cheat sheet (press any key or click)',
	soDialogLabel: 'Shortcut cheat sheet',
	soShow: 'Show',
	soHide: 'Hide',
	soMaximize: 'Maximize',
	soNavigate: 'Navigate',
	soPreviewMatches: 'Step matches',
	soOpen: 'Open',
	soOpenAtLine: 'Open at line',
	soRevealFolder: 'Reveal folder',
	soCopyPath: 'Copy path',
	soFilterType: 'Filter type',
	soSort: 'Sort',
	soPin: 'Pin',
	soUiZoom: 'UI zoom',
	soCheatSheet: 'Cheat sheet',
	soSettings: 'Settings',
	setTitle: 'Settings',
	setCloseLabel: 'Close settings',
	setTabGeneral: 'General',
	setTabRules: 'Index & Rules',
	setHotkeyLabel: 'Toggle shortcut',
	setHotkeyHint: 'Needs at least one modifier (Ctrl / Alt / Shift / Win) plus a main key.',
	setHotkeyChange: 'Change',
	setHotkeyCapturing: 'Press the new combo… (Esc to cancel)',
	setHotkeyConfirm: 'Confirm',
	setHotkeyCancel: 'Cancel',
	setHotkeyNeedModifier: 'Needs at least one modifier (Ctrl / Alt / Shift / Win).',
	setHotkeySaved: 'Shortcut updated.',
	setHotkeyFailed: (err) => `Rebind failed: ${err}`,
	setAutostartLabel: 'Launch at startup',
	setThemeLabel: 'Appearance',
	setThemeAuto: 'System',
	setThemeLight: 'Framed Sheet',
	setThemeDark: 'Smoked Mica',
	setUiScaleLabel: 'UI scale',
	setUiScaleDecrease: 'Decrease UI scale',
	setUiScaleIncrease: 'Increase UI scale',
	setUiScaleReset: 'Reset',
	setUiScaleResetHint: 'Reset to 100% (Ctrl+0)',
	setUiScaleHint: 'Use Ctrl+= / Ctrl+- to zoom and Ctrl+0 to reset. Affects Dowse only.',
	setLangLabel: 'Language',
	setLangAuto: 'System',
	setLangZh: '中文',
	setLangEn: 'English',
	setLangRestartHint: 'Takes effect after restart.',
	setEditorLabel: 'Line-jump editor',
	setEditorAuto: (name) => (name ? `Auto (${name})` : 'Auto (none found)'),
	setEditorSystem: 'System default (no line jump)',
	setEditorCustom: 'Custom app…',
	setEditorCustomNamed: (name) => `Custom (${name})`,
	setEditorMissingOption: (id) => `${id} (not found)`,
	setEditorChooseApp: 'Choose app…',
	setEditorHint:
		'Used when clicking a line badge or pressing Ctrl+Shift+Enter. Choosing system default hides editor jump and opens with the OS default app.',
	setEditorMissingHint: 'Selected app was not found; falling back to the system default app.',
	setEditorSaveFailed: (err) => `Could not update editor: ${err}`,
	setOn: 'On',
	setOff: 'Off',
	setStorageLabel: 'Index storage',
	setStorageUsage: (used, free) => (free ? `${used} used · ${free} free` : `${used} used`),
	setStorageChange: 'Change…',
	setStorageOpen: 'Open folder',
	setStorageReset: 'Reset default',
	setStorageMigrating: 'Migrating and verifying index data…',
	setStorageMigrated: (copied, hadIndex) =>
		hadIndex ? `Migrated (${copied} copied) and verified.` : 'Storage location updated.',
	setStorageMigratedWithWarning: (warning) =>
		`Switched to the new location, but some old files could not be removed: ${warning}`,
	setStorageMigrateFailed: (err) => `Migration failed (original index untouched): ${err}`,
	setStorageUnavailable:
		'Custom storage folder is currently unreachable. Dowse will not silently fall back to the system drive; reconnect the drive or switch to an available folder.',
	setStorageHint: 'Moves index, rules, and OCR cache together; CLI and MCP follow automatically.',
	setStorageLoadFailed: 'Could not read storage info.',
	formatBytes: (bytes) => {
		if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
		if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
		if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KB`;
		return `${bytes} B`;
	},
	rpTitle: 'Index rules',
	rpCloseLabel: 'Close index rules panel',
	rpExcludeDirsLabel: 'Excluded folders',
	rpExcludeDirsHint:
		'Folder names, comma- or newline-separated (e.g. node_modules, dist). Dot-folders are always excluded, no need to list them.',
	rpExcludeExtsLabel: 'Excluded extensions',
	rpExcludeExtsHint:
		'No leading dot, comma-separated (e.g. csv, tsv, log). Overrides built-in text, docs, and image OCR.',
	rpExtraExtsLabel: 'Extra text extensions',
	rpExtraExtsHint: 'No leading dot, comma-separated (e.g. rst, adoc). Adds to the built-in list, does not replace it.',
	rpMaxFileMbLabel: 'Max file size (MB)',
	rpMaxTextFileMbLabel: 'Max plain-text size (MB)',
	rpMaxTextFileMbHint:
		'Leave empty to inherit the general limit above. A smaller cap (e.g. 1–2 MB) skips bulky CSV/JSON/log dumps without affecting large PDFs or Office docs.',
	rpSkipCloudLabel: 'Skip cloud-only files',
	rpSkipCloudHint: 'Skip online-only placeholders from OneDrive, iCloud, or Synology Drive so indexing does not trigger downloads.',
	rpRespectGitignoreLabel: 'Respect .gitignore rules',
	rpRespectGitignoreHint:
		'Skip build artifacts and temp files matched by .gitignore. .dowseignore is always honored and takes precedence.',
	rpSave: 'Save',
	rpSaving: 'Saving…',
	rpSaved: 'Saved. Rebuild the index for this to fully take effect.',
	rpSaveFailed: (err) => `Save failed: ${err}`,
	rpLoadFailed: 'Could not load rules; showing defaults.',
	rpRebuildNow: 'Rebuild now',
	rpRebuildMultiRootHint: 'Multiple index folders are registered; rebuild each one from the tray menu.',
	rpRebuildNoIndexHint: 'No indexed folder yet — add a folder above first.',
	setTabMcp: 'AI / MCP',
	esNoIndexQuickHint: 'Index a common folder in one click, or choose another folder.',
	esQuickDesktop: 'Desktop',
	esQuickDocuments: 'Documents',
	esQuickDownloads: 'Downloads',
	esChooseOtherFolder: 'Choose folder…',
	driveRootConfirmTitle: 'Index entire drive root?',
	driveRootConfirmBody: (drive) =>
		`${drive} is an entire drive root. Indexing it directly includes system and temporary files and takes much longer. Picking a specific work folder is recommended.\n\nIndex ${drive} anyway?`,
	driveRootConfirmOk: 'Index anyway',
	driveRootConfirmCancel: 'Cancel',
	setFoldersLabel: 'Indexed folders',
	setFoldersAdd: '+ Add folder',
	setFoldersEmpty: 'No indexed folders yet.',
	setFoldersFilterPlaceholder: 'Filter folders by name or path…',
	setFoldersFilterCount: (shown, total) => `${shown} / ${total}`,
	setFoldersNoMatch: 'No matching indexed folders.',
	setFolderDocs: (count) => `${count} docs`,
	setFolderRebuild: 'Rebuild',
	setFolderRemove: 'Remove',
	setFolderRebuilding: 'Rebuilding folder index…',
	setFolderAdding: 'Indexing new folder…',
	setFolderRemoving: 'Removing folder…',
	setFolderRebuilt: (count) => `Folder rebuilt · ${count} documents indexed.`,
	setFolderAdded: (count) => `Folder added · ${count} documents indexed.`,
	setFolderRemoved: (count) => `Folder removed · ${count} documents dropped.`,
	rpSaveAndRebuild: 'Save & rebuild',
	setWindowPosLabel: 'Window position',
	setWindowPosReset: 'Reset position',
	setWindowPosResetDone: 'Window position reset to default.',
	setVersionLabel: (version) => `Dowse v${version}`,
	setCheckUpdates: 'Releases',
	mcpIntroTitle: 'Local Read-Only MCP Search',
	mcpIntroDesc:
		'Connect your local full-text and screenshot OCR index to Claude Code, Antigravity, Claude Desktop, and Codex CLI over stdio — 100% offline.',
	mcpPillSecurity: 'Read-only snapshot · Secret Firewall (.env / .ssh / keys)',
	mcpPillArch: 'RRF Multi-Search · Timeline · Page/Offset Jump',
	mcpToolsLabel: 'Tools',
	mcpPromptsLabel: 'Prompts',
	mcpBinaryLabel: 'CLI binary path',
	mcpClaudeCodeLabel: 'Claude Code CLI',
	mcpJsonLabel: 'Antigravity / Claude Desktop JSON',
	mcpCodexLabel: 'Codex CLI (~/.codex/config.toml)',
	mcpCopy: 'Copy',
	mcpCopyJson: 'Copy JSON',
	mcpCopyToml: 'Copy TOML',
	mcpCopied: 'Copied ✓'
};

export let t: Strings = isZh ? zh : en;

// 必须在页面组件创建前调用，避免组件初始化时捕获旧语言。
export function initializeLanguage(lang: LangOption): void {
	isZh = lang === 'zh' || (lang === 'auto' && navigator.language.toLowerCase().startsWith('zh'));
	t = isZh ? zh : en;
	try {
		localStorage.setItem(LANG_OVERRIDE_KEY, lang);
	} catch {
		// 缓存不可用不影响本次启动使用 config.lang。
	}
}
