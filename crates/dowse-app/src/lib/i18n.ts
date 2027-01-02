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
	filterVideo: string;
	filterAudio: string;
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
	ocrStepBadge: string;
	ocrBackgroundHint: string;
	syncBadge: string;
	syncScanned: string;
	syncWritten: string;
	syncSaving: string;
	// 预览区
	previewSelectHint: string;
	ocrLoading: string;
	ocrCaption: string;
	ocrMatchedBadge: string;
	ocrEmptyQueued: string;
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
	esNeedsRebuildTitle: string;
	esNeedsRebuildSub: (folders: number) => string;
	esRebuildAllFolders: (folders: number) => string;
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
	esNoMatchFilterHint: (filterLabel: string) => string;
	esResetFilter: string;
	esNoMatchOcrRunning: (pending: number) => string;
	// 搜索语法快捷提示
	esTipPdf: string;
	esTipImage: string;
	esTipLarge: string;
	esTipBody: string;
	// 建索引报告里"因体积超限跳过"的补充说明（有才展示）
	esSkippedOversize: (n: number) => string;
	// 阶段 1 / 2 说明
	esPhase1Badge: string;
	esPhase2Badge: string;
	esPhase1Explain: string;
	indexReportOcrContinuing: (pending: number) => string;
	// 预检弹窗（FolderInspectModal）
	fiTitleRebuild: string;
	fiTitleAdd: string;
	fiCloseLabel: string;
	fiScanning: string;
	fiChangeFolder: string;
	fiFilesHeading: string;
	fiFilesUnit: string;
	fiFilesTotal: (n: string) => string;
	fiCatText: (n: string) => string;
	fiCatDoc: (n: string) => string;
	fiCatImage: (n: string) => string;
	fiCatMedia: (n: string) => string;
	fiSkippedNote: (n: string) => string;
	fiSkippedSecretNote: (n: string) => string;
	fiTimeHeading: string;
	fiStage1Label: string;
	fiStage1Desc: string;
	fiStage2Label: string;
	fiStage2Desc: string;
	fiStage2Off: string;
	fiStage2NoImages: string;
	fiBgSuffix: string;
	fiSpaceHeading: string;
	fiApprox: (val: string) => string;
	fiStorageHeading: string;
	fiStorageFree: (val: string) => string;
	fiStorageChange: string;
	fiStorageChanging: string;
	fiOptionsHeading: string;
	fiOptOcrTitle: string;
	fiOptOcrHint: string;
	fiOptMediaTextTitle: string;
	fiOptMediaTextHint: string;
	fiOptGitignoreTitle: string;
	fiOptGitignoreHint: string;
	fiWarnDriveRoot: string;
	fiWarnUserProfile: string;
	fiWarnSystemAppdata: string;
	fiWarnNetwork: string;
	fiWarnLargeOcr: (count: string, topDir: string | null) => string;
	fiWarnLargeFootprint: (size: string, topDir: string | null) => string;
	fiWarnLowDisk: string;
	fiAlreadyIndexed: string;
	fiDetailsToggle: string;
	fiOptionsToggle: string;
	fiMoreWarnings: (n: number) => string;
	fiExpand: string;
	fiCollapse: string;
	fiStage1Short: string;
	fiStage2Summary: (dur: string) => string;
	fiOcrShortOn: string;
	fiOcrShortOff: string;
	fiGitignoreShortOn: string;
	fiGitignoreShortOff: string;
	fiSkippedShort: (n: string) => string;
	fiCancel: string;
	fiConfirmRebuild: string;
	fiConfirmAdd: string;
	fiInspectFailed: (err: string) => string;
	formatDurationEstimate: (seconds: number) => string;
	// 根目录级开关
	setFolderOcrHint: string;
	setFolderMediaText: string;
	setFolderMediaTextHint: string;
	setFolderGitignoreHint: string;
	setFolderOptUpdated: string;
	setFolderOptSyncing: string;
	mcpBeginnerNote: string;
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
	rpGroupFilters: string;
	rpGroupLimits: string;
	rpExcludeDirsLabel: string;
	rpExcludeDirsHint: string;
	rpExcludeExtsLabel: string;
	rpExcludeExtsHint: string;
	rpExtraExtsLabel: string;
	rpExtraExtsHint: string;
	rpMaxFileMbLabel: string;
	rpMaxTextFileMbLabel: string;
	rpMaxTextFileMbHint: string;
	rpSaveEveryMinLabel: string;
	rpSaveEveryMinHint: string;
	rpReadThreadsLabel: string;
	rpReadThreadsAuto: string;
	rpReadThreadsHint: string;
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
	esNoIndexTrustHint: string;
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
	filterVideo: '视频',
	filterAudio: '音频',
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
	ocrProgressLabel: '图片文字识别',
	ocrStepBadge: '阶段 2 / 2',
	syncBadge: '同步',
	syncScanned: '个文件已比对',
	syncWritten: '个文件',
	syncSaving: '正在保存…',
	ocrBackgroundHint: '文档与代码现已可搜 · 识别完即可搜图中文字',
	previewSelectHint: '选中结果后在此查看预览。',
	ocrLoading: '识别文字加载中…',
	ocrCaption: '图中文字（OCR 识别）',
	ocrMatchedBadge: '命中图中文字 · 点击展开',
	ocrEmptyQueued: '阶段 2 后台正在排队识别图片文字，完成后即可在此显示与搜索。',
	imageViewer: '图片查看',
	closeImageViewer: '返回预览',
	imageFit: '适应窗口',
	imageFitWidth: '适应宽度',
	imageZoomIn: '放大',
	imageZoomOut: '缩小',
	imageLoadFailed: '图片加载失败',
	imageEnlarge: '放大查看',

	ocrEmpty: '该图片未识别到可搜索的文字。',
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
	esSearchHelp: '可搜文件名、文档代码正文与截图里的字；输入多个词会同时满足。',
	esIndexSummary: (docs, folders) => `已索引 ${docs} 篇内容 · ${folders} 个文件夹`,
	esIndexedFoldersLabel: '已索引目录快捷筛选',
	esScopeToFolderHint: (path) => `点击限定在此目录内搜索：${path}`,
	esShowAllFolders: (count) => `展开全部 ${count} 个目录`,
	esCollapseFolders: '收起',
	esManageFolders: '管理目录',
	esAddFolder: '添加文件夹',
	esNoIndexTitle: '尚未建立索引。',
	esNoIndexSub: '选择一个目录开始建索引，之后可在托盘菜单重建。',
	esNeedsRebuildTitle: '索引需要重建。',
	esNeedsRebuildSub: (folders) =>
		`检测到已配置的 ${folders} 个文件夹，一键重建即可完整恢复（保留各文件夹独立设置）。`,
	esRebuildAllFolders: (folders) => `恢复并重建全部 ${folders} 个文件夹`,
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
	esNoMatchFilterHint: (filterLabel) => `当前仅在「${filterLabel}」类型中查找。`,
	esResetFilter: '改回全部类型',
	esNoMatchOcrRunning: (pending) =>
		`阶段 2 后台仍在识别剩余 ${pending.toLocaleString('en-US')} 张图片与扫描件的文字，若内容在截图中可稍候再试。`,
	esTipPdf: 'PDF',
	esTipImage: '图片',
	esTipLarge: '大文件',
	esTipBody: '仅搜正文',
	esSkippedOversize: (n) => `其中 ${n} 个因体积超限跳过。`,
	esPhase1Badge: '阶段 1 / 2 · 建立文件名与文档正文索引',
	esPhase2Badge: '阶段 2 / 2 · 后台识别图片文字',
	esPhase1Explain: '阶段 1 完成后即可立即搜索文件名、代码与文档正文；图片与扫描件文字将在阶段 2 后台继续识别。',
	indexReportOcrContinuing: (pending) =>
		`现已可搜索。另有 ${pending.toLocaleString('en-US')} 张图片正在阶段 2 后台识别文字。`,
	fiTitleRebuild: '建库前预估',
	fiTitleAdd: '添加文件夹前预估',
	fiCloseLabel: '关闭预检弹窗',
	fiScanning: '正在快速统计目录结构（不读取文件内容）…',
	fiChangeFolder: '更换目录…',
	fiFilesHeading: '预计收录',
	fiFilesUnit: '个',
	fiFilesTotal: (n) => `${n} 个文件`,
	fiCatText: (n) => `文档与代码 ${n}`,
	fiCatDoc: (n) => `Office / PDF ${n}`,
	fiCatImage: (n) => `图片文字识别 ${n}`,
	fiCatMedia: (n) => `视频 / 音频（仅名称）${n}`,
	fiSkippedNote: (n) => `自动跳过 ${n} 项缓存与无关文件，.env / .ssh / 私钥默认隔离。`,
	fiSkippedSecretNote: (n) => `已拦截 ${n} 项敏感凭据文件。`,
	fiTimeHeading: '预计耗时（共 2 个阶段）',
	fiStage1Label: '阶段 1 · 文件名与正文建库',
	fiStage1Desc: '完成后即可立即搜索文件名、代码与文档正文',
	fiStage2Label: '阶段 2 · 图片与扫描件文字识别',
	fiStage2Desc: '后台安静进行，不耽误阶段 1 搜索；完成后图中文字也可搜到',
	fiStage2Off: '已关闭',
	fiStage2NoImages: '无图片需识别',
	fiBgSuffix: '（后台）',
	fiSpaceHeading: '预计索引占用',
	fiApprox: (val) => `约 ${val}`,
	fiStorageHeading: '索引存放位置',
	fiStorageFree: (val) => `剩余 ${val}`,
	fiStorageChange: '更改位置…',
	fiStorageChanging: '迁移中…',
	fiOptionsHeading: '此文件夹选项',
	fiOptOcrTitle: '识别图片与扫描件文字（OCR）',
	fiOptOcrHint: '开启后可搜截图、照片与扫描 PDF 里的字；纯代码仓库建议关闭以提速',
	fiOptMediaTextTitle: '读取视频字幕和 MP3 标签',
	fiOptMediaTextHint: '开启后可搜台词、歌名、歌手和歌词；机械硬盘上部分 MKV 可能较慢。文件名始终可搜',
	fiOptGitignoreTitle: '跳过 .gitignore 忽略文件',
	fiOptGitignoreHint: '自动忽略 Git 仓库中的构建产物与临时文件',
	fiWarnDriveRoot: '所选为整个磁盘根目录，会扫描大量系统与临时文件，建议改选具体文件夹。',
	fiWarnUserProfile: '所选路径为整个用户主目录（包含 AppData 应用缓存），建议分别添加桌面、文档或代码目录。',
	fiWarnSystemAppdata: '该目录包含系统程序或应用缓存数据，体积庞大且检索价值低，建议改选常用资料文件夹。',
	fiWarnNetwork: '该目录位于网络共享盘，扫描与后台监听会比本地磁盘慢很多。',
	fiWarnLargeOcr: (count, topDir) =>
		topDir
			? `待识别图片较多（${count} 张，其中「${topDir}」最多），阶段 2 后台 OCR 会耗时较长。若主要是聊天缓存，可在下方选项中关闭 OCR。`
			: `待识别图片较多（${count} 张），阶段 2 后台 OCR 会耗时较长。若主要是聊天缓存，可在下方选项中关闭 OCR。`,
	fiWarnLargeFootprint: (size, topDir) =>
		topDir
			? `预计索引占用较大（约 ${size}，主要来自「${topDir}」），可在设置中调低「纯文本体积上限」（如 1–2 MB）以瘦身。`
			: `预计索引占用较大（约 ${size}），可在设置中调低「纯文本体积上限」（如 1–2 MB）以瘦身。`,
	fiWarnLowDisk: '当前索引所在磁盘空间偏紧张，可在下方「更改位置…」迁移。',
	fiAlreadyIndexed: '该文件夹已在索引中，继续将重新扫描并更新。',
	fiDetailsToggle: '明细与阶段说明',
	fiOptionsToggle: '选项与存储位置',
	fiMoreWarnings: (n) => `另有 ${n} 项提醒`,
	fiExpand: '展开',
	fiCollapse: '收起',
	fiStage1Short: '阶段 1 耗时',
	fiStage2Summary: (dur) => `阶段 2 后台 ${dur}`,
	fiOcrShortOn: 'OCR 开',
	fiOcrShortOff: 'OCR 关',
	fiGitignoreShortOn: '.gitignore 开',
	fiGitignoreShortOff: '.gitignore 关',
	fiSkippedShort: (n) => `跳过 ${n} 项`,
	fiCancel: '取消',
	fiConfirmRebuild: '开始建库',
	fiConfirmAdd: '确认添加',
	fiInspectFailed: (err) => `目录预检失败：${err}`,
	formatDurationEstimate: (seconds) => {
		if (seconds <= 0) return '无需耗时';
		if (seconds < 5) return '约数秒';
		if (seconds < 60) return `约 ${Math.round(seconds)} 秒`;
		const mins = Math.ceil(seconds / 60);
		return mins < 60 ? `约 ${mins} 分钟` : `约 ${(seconds / 3600).toFixed(1)} 小时`;
	},
	setFolderOcrHint: '切换此文件夹的图片与扫描件 OCR 开关',
	setFolderMediaText: '媒体',
	setFolderMediaTextHint: '切换是否读取此文件夹中视频的字幕和 MP3 的标签',
	setFolderGitignoreHint: '切换此文件夹是否遵守 .gitignore',
	setFolderOptUpdated: '已更新文件夹选项并完成增量对账。',
	setFolderOptSyncing: '已更新文件夹选项，正在后台同步文件。',
	mcpBeginnerNote:
		'连接后，AI 助手可直接检索文档、代码与截图文字，无需手动翻找。',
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
	rpGroupFilters: '过滤规则',
	rpGroupLimits: '体积与行为',
	rpExcludeDirsLabel: '排除目录',
	rpExcludeDirsHint: '目录名，逗号或换行分隔（如 node_modules, dist）；点号开头的目录默认排除。',
	rpExcludeExtsLabel: '排除扩展名',
	rpExcludeExtsHint: '不含点，逗号分隔（如 csv, tsv, log）。优先级高于内建白名单、文档与图片 OCR。',
	rpExtraExtsLabel: '追加文本扩展名',
	rpExtraExtsHint: '不含点，逗号分隔（如 rst, adoc）。在内建白名单之外追加，不是覆盖。',
	rpMaxFileMbLabel: '单文件体积上限（MB）',
	rpReadThreadsLabel: '同时读取的文件数',
	rpReadThreadsAuto: '自动',
	rpReadThreadsHint: '越多索引越快，CPU 占用也越高。留空则按 CPU 和硬盘类型自动决定；设为 1 则逐个读取。',
	rpSaveEveryMinLabel: '同步时每隔多久保存一次（分钟）',
	rpSaveEveryMinHint: '电脑断电或程序崩溃时，最多丢失这么久的同步进度。设为 0 则只在同步完成时保存。',
	rpMaxTextFileMbLabel: '纯文本体积上限（MB）',
	rpMaxTextFileMbHint: '留空则跟随单文件体积上限；设为 1–2 MB 可挡住临时大 CSV/JSON/日志，不影响大 PDF 或 Office 文档。',
	rpSkipCloudLabel: '跳过云盘未下载文件',
	rpSkipCloudHint: '跳过 OneDrive、iCloud、群晖等云端占位文件，避免触发自动下载。',
	rpRespectGitignoreLabel: '尊重 .gitignore 规则',
	rpRespectGitignoreHint: '跳过 .gitignore 忽略的文件；.dowseignore 始终生效且优先级更高。',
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
	esNoIndexTrustHint: '全程本地索引，.env / .ssh / 私钥默认隔离。',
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
		'通过本地 stdio 协议接入 Claude Code、Antigravity、Claude Desktop 与 Codex CLI，全程离线、零数据上传。',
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
	filterVideo: 'Videos',
	filterAudio: 'Audio',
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
	ocrStepBadge: 'Step 2 / 2',
	syncBadge: 'Syncing',
	syncScanned: 'files compared',
	syncWritten: 'files',
	syncSaving: 'Saving…',
	ocrBackgroundHint: 'Docs & code searchable now · image text added as OCR finishes',
	previewSelectHint: 'Select a result to preview it here.',
	ocrLoading: 'Loading recognized text…',
	ocrCaption: 'Text in image (OCR)',
	ocrMatchedBadge: 'Match inside image · click to expand',
	ocrEmptyQueued: 'Queued for background OCR (Step 2). Recognized text will appear here when ready.',
	imageViewer: 'Image viewer',
	closeImageViewer: 'Back to preview',
	imageFit: 'Fit window',
	imageFitWidth: 'Fit width',
	imageZoomIn: 'Zoom in',
	imageZoomOut: 'Zoom out',
	imageLoadFailed: 'Could not load image',
	imageEnlarge: 'Enlarge image',

	ocrEmpty: 'No searchable text was recognized in this image.',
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
	esSearchHelp: 'Search file names, document contents, and screenshot text. Multiple words must all match.',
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
	esNeedsRebuildTitle: 'Index needs rebuild.',
	esNeedsRebuildSub: (folders) =>
		`Found ${folders} configured ${folders === 1 ? 'folder' : 'folders'}. Rebuild to restore all of them with their folder settings.`,
	esRebuildAllFolders: (folders) =>
		`Rebuild all ${folders} ${folders === 1 ? 'folder' : 'folders'}`,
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
	esNoMatchFilterHint: (filterLabel) => `Currently filtering by "${filterLabel}" only.`,
	esResetFilter: 'Switch to All types',
	esNoMatchOcrRunning: (pending) =>
		`Step 2 OCR is still recognizing ${pending.toLocaleString('en-US')} images & scanned PDFs in the background.`,
	esTipPdf: 'PDFs',
	esTipImage: 'Images',
	esTipLarge: 'Large files',
	esTipBody: 'Body only',
	esSkippedOversize: (n) => `${n} skipped for exceeding the size limit.`,
	esPhase1Badge: 'Step 1 / 2 · Indexing names & document text',
	esPhase2Badge: 'Step 2 / 2 · Background image OCR',
	esPhase1Explain: 'You can search file names, code, and docs right after Step 1 finishes. Image text is added in Step 2.',
	indexReportOcrContinuing: (pending) =>
		`Ready to search. ${pending.toLocaleString('en-US')} images continue OCR in Step 2.`,
	fiTitleRebuild: 'Pre-index estimate',
	fiTitleAdd: 'Pre-add estimate',
	fiCloseLabel: 'Close estimate dialog',
	fiScanning: 'Scanning folder metadata (file contents are not read)…',
	fiChangeFolder: 'Change folder…',
	fiFilesHeading: 'Files to index',
	fiFilesUnit: 'files',
	fiFilesTotal: (n) => `${n} files`,
	fiCatText: (n) => `Docs & code ${n}`,
	fiCatDoc: (n) => `Office / PDF ${n}`,
	fiCatImage: (n) => `Image OCR ${n}`,
	fiCatMedia: (n) => `Video / audio (names) ${n}`,
	fiSkippedNote: (n) => `Automatically skipping ${n} cache or unrelated items. .env / .ssh / keys stay excluded.`,
	fiSkippedSecretNote: (n) => `${n} sensitive credential files blocked.`,
	fiTimeHeading: 'Estimated time (2 steps)',
	fiStage1Label: 'Step 1 · File names & document text',
	fiStage1Desc: 'Searchable immediately once this step finishes',
	fiStage2Label: 'Step 2 · Image & scanned PDF OCR',
	fiStage2Desc: 'Runs quietly in the background without blocking search',
	fiStage2Off: 'Disabled',
	fiStage2NoImages: 'No images',
	fiBgSuffix: ' (background)',
	fiSpaceHeading: 'Estimated index size',
	fiApprox: (val) => `~${val}`,
	fiStorageHeading: 'Index storage location',
	fiStorageFree: (val) => `${val} free`,
	fiStorageChange: 'Change location…',
	fiStorageChanging: 'Moving…',
	fiOptionsHeading: 'Folder options',
	fiOptOcrTitle: 'Recognize text in images & scans (OCR)',
	fiOptOcrHint: 'Search text in screenshots and scanned PDFs; turn off for code-only repos.',
	fiOptMediaTextTitle: 'Read video subtitles & MP3 tags',
	fiOptMediaTextHint: 'Search spoken lines, song titles, artists and lyrics; some MKV files are slow on hard drives. File names are always searchable.',
	fiOptGitignoreTitle: 'Respect .gitignore rules',
	fiOptGitignoreHint: 'Skip build artifacts and temp files ignored by Git.',
	fiWarnDriveRoot: 'Full drive root — scans system and temp files. Pick a specific folder instead.',
	fiWarnUserProfile: 'This is your entire user profile (including AppData cache). Pick Desktop, Documents, or code folders instead.',
	fiWarnSystemAppdata: 'This directory contains system or app cache files that are large and rarely useful to search.',
	fiWarnNetwork: 'This folder is on a network drive. Scanning and live watching will be slower than local disks.',
	fiWarnLargeOcr: (count, topDir) =>
		topDir
			? `Large image queue (${count}, mostly "${topDir}"). Step 2 OCR may be slow — disable OCR below if unneeded.`
			: `Large image queue (${count}). Step 2 OCR may be slow — disable OCR below if unneeded.`,
	fiWarnLargeFootprint: (size, topDir) =>
		topDir
			? `Large index (~${size}, mostly "${topDir}"). Lower "Max plain-text size" (1–2 MB) in Settings.`
			: `Large index (~${size}). Lower "Max plain-text size" (1–2 MB) in Settings.`,
	fiWarnLowDisk: 'Index drive space is low. Change the storage location below if needed.',
	fiAlreadyIndexed: 'This folder is already indexed. Continuing will rescan and refresh it.',
	fiDetailsToggle: 'Details & steps',
	fiOptionsToggle: 'Options & storage',
	fiMoreWarnings: (n) => `${n} more ${n === 1 ? 'warning' : 'warnings'}`,
	fiExpand: 'Show',
	fiCollapse: 'Hide',
	fiStage1Short: 'Step 1 time',
	fiStage2Summary: (dur) => `Step 2 bg ${dur}`,
	fiOcrShortOn: 'OCR on',
	fiOcrShortOff: 'OCR off',
	fiGitignoreShortOn: '.gitignore on',
	fiGitignoreShortOff: '.gitignore off',
	fiSkippedShort: (n) => `${n} skipped`,
	fiCancel: 'Cancel',
	fiConfirmRebuild: 'Start indexing',
	fiConfirmAdd: 'Add folder',
	fiInspectFailed: (err) => `Could not inspect folder: ${err}`,
	formatDurationEstimate: (seconds) => {
		if (seconds <= 0) return 'None';
		if (seconds < 5) return 'A few sec';
		if (seconds < 60) return `~${Math.round(seconds)} sec`;
		const mins = Math.ceil(seconds / 60);
		return mins < 60 ? `~${mins} min` : `~${(seconds / 3600).toFixed(1)} hr`;
	},
	setFolderOcrHint: 'Toggle image & scanned-PDF OCR for this folder',
	setFolderMediaText: 'Media',
	setFolderMediaTextHint: 'Toggle reading video subtitles & MP3 tags in this folder',
	setFolderGitignoreHint: 'Toggle .gitignore respect for this folder',
	setFolderOptUpdated: 'Folder options updated and reconciled.',
	setFolderOptSyncing: 'Folder options updated. Files are syncing in the background.',
	mcpBeginnerNote:
		'Once connected, AI assistants can search your docs, code, and screenshots directly.',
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
	rpGroupFilters: 'Filtering',
	rpGroupLimits: 'Size & behavior',
	rpExcludeDirsLabel: 'Excluded folders',
	rpExcludeDirsHint:
		'Folder names, comma- or newline-separated (e.g. node_modules, dist). Dot-folders are always excluded, no need to list them.',
	rpExcludeExtsLabel: 'Excluded extensions',
	rpExcludeExtsHint:
		'No leading dot, comma-separated (e.g. csv, tsv, log). Overrides built-in text, docs, and image OCR.',
	rpExtraExtsLabel: 'Extra text extensions',
	rpExtraExtsHint: 'No leading dot, comma-separated (e.g. rst, adoc). Adds to the built-in list, does not replace it.',
	rpMaxFileMbLabel: 'Max file size (MB)',
	rpReadThreadsLabel: 'Files read at once',
	rpReadThreadsAuto: 'Auto',
	rpReadThreadsHint:
		'More files index faster but use more CPU. Leave empty to choose from your CPU and disk type; set to 1 to read them one by one.',
	rpSaveEveryMinLabel: 'Save sync progress every (minutes)',
	rpSaveEveryMinHint: 'If the PC loses power or the app crashes, at most this much sync work is lost. Set to 0 to save only when the sync ends.',
	rpMaxTextFileMbLabel: 'Max plain-text size (MB)',
	rpMaxTextFileMbHint:
		'Leave empty to inherit the max file size. A smaller cap (e.g. 1–2 MB) skips bulky CSV/JSON/log dumps without affecting large PDFs or Office docs.',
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
	esNoIndexTrustHint: '100% local index · .env / .ssh / keys stay excluded.',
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
		'Connect Claude Code, Antigravity, Claude Desktop, and Codex CLI over local stdio — 100% offline with zero uploads.',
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
