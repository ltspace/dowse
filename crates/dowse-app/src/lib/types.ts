// 跟 Rust 侧 crates/dowse-app/src-tauri/src/commands.rs 与 window_fx.rs 的
// DTO 一一对应。命中区间在 Rust 侧已经切成 TextSegment 数组——这里不做任何
// 字节偏移换算，前端只管按顺序渲染 segments。

export interface TextSegment {
	text: string;
	highlighted: boolean;
}

export interface SearchHit {
	/** 打开文件、跳转文件夹用这个——可能带 Windows 扩展长度路径的 `\\?\` 前缀，别拿去展示。 */
	path: string;
	/** 结果行、预览区展示路径文本用这个——`\\?\` 前缀已经剥掉。 */
	display_path: string;
	name: string;
	name_segments: TextSegment[];
	snippet_segments: TextSegment[];
	score: number;
	/** 文本/代码文件的 1-based 首处正文命中行号（可选，供预览加载完成前行号直跳兜底）。 */
	first_line?: number | null;
}

export interface SearchPage {
	hits: SearchHit[];
	total: number;
}

export interface PreviewWindow {
	segments: TextSegment[];
	line: number | null;
	page: number | null;
}

export interface PreviewResult {
	segments: TextSegment[];
	windows?: PreviewWindow[];
	match_count?: number;
}

export interface IndexStats {
	indexed: number;
	skipped: number;
	seconds: number;
	/** 建索引结束时 OCR 队列里还没识别完的图片数，0 表示没有存量。 */
	ocr_pending: number;
	/** `skipped` 里因单文件体积超过规则里 `max_file_mb` 上限而被跳过的那一部分。
	 * `null` 表示这次操作拿不到这份明细（`add_root`/托盘单根重建走的是没有
	 * 这个细分字段的统计结构），不是"这次没有文件超限"。 */
	skipped_oversize: number | null;
}

/// 索引规则面板的读/写对象，跟 Rust 侧 `dowse::IndexRules` 一一对应——
/// 字段名保持 snake_case（不转 camelCase），跟这个代码库其它 DTO
/// （`IndexStatus`/`IndexStats` 等）的惯例一致。
export interface IndexRules {
	/** 整棵跳过的目录名列表（精确名匹配）。 */
	exclude_dirs: string[];
	/** 明确排除的扩展名列表（不含点，优先级高于内置/追加白名单）。 */
	exclude_exts: string[];
	/** 在内建文本扩展名白名单之外追加认定为纯文本的扩展名（不含点）。 */
	extra_text_exts: string[];
	/** 单文件体积上限（MB），超过则不抽取、跳过。 */
	max_file_mb: number;
	/** 纯文本/代码/数据文件的独立体积上限（MB）；为 null 表示跟随 max_file_mb。 */
	max_text_file_mb: number | null;
	/** 是否跳过未下载到本地的云盘占位文件/目录（默认开启，防止触发云盘自动下载）。 */
	skip_cloud_placeholders: boolean;
	/** 是否尊重 .gitignore 规则（.dowseignore 始终生效）。 */
	respect_gitignore: boolean;
	/** 同步目录时每隔多少分钟保存一次；0 表示只在最后保存。 */
	save_every_min: number;
	/** 同时读几个文件；0 表示自动。 */
	read_threads: number;
}

/** 文本建索引期间的细分阶段，跟 Rust 侧 `dowse::IndexStage::as_str()` 一一对应。 */
export type IndexingStage = 'scanning' | 'indexing' | 'committing' | 'merging';

/** `dowse://rebuild-progress` 事件载荷——建索引期间按阶段与处理节奏推送。 */
export interface IndexProgress {
	stage?: IndexingStage;
	processed: number;
	total?: number | null;
	path: string;
}

export interface IndexStatus {
	has_index: boolean;
	num_docs: number;
	/** 已注册的全部索引根，已经过 display_path 清洗（不带 `\\?\` 前缀），可直接渲染。 */
	roots: string[];
}

/// 建索引进度阶段——跟 Rust 侧 `indexing_status.rs::IndexingPhase` 一一对应。
export type IndexingPhase = 'idle' | 'text' | 'ocr';

/// `indexing_status` 查询命令的返回值，也是窗口每次呼出时用来"续播"进度视图
/// 的快照：事件流只在窗口开着时有意义，重新唤出窗口必须能补一次这份快照，
/// 不能是一片空白或者停在呼出前那一刻的旧状态。
export interface IndexingSnapshot {
	phase: IndexingPhase;
	text_stage?: IndexingStage | '';
	text_processed: number;
	text_total?: number | null;
	text_current_file: string;
	ocr_processed: number;
	ocr_total: number;
	sync?: SyncProgress | null;
}

/// 一个目录的同步进度，`dowse://sync-progress` 的载荷（没有同步时是 null）。
export interface SyncProgress {
	root: string;
	stage: IndexingStage;
	processed: number;
	/** 扫描时还不知道总数。 */
	total: number | null;
}

/// 类型筛选下拉的取值，跟 Rust 侧 dowse-core::ext_groups::by_name 认的字符串一一对应。
export type ExtGroup = 'all' | 'doc' | 'code' | 'image' | 'video' | 'audio';

/// 排序下拉的取值，跟 Rust 侧 dowse-core::SortMode::parse 认的字符串一一对应。
export type SortOption = 'relevance' | 'mtime_desc' | 'mtime_asc' | 'size_desc';

/// 界面语言覆盖，跟 Rust 侧 `config.rs::AppConfig::lang` 一一对应：
/// 'auto' 跟随系统，'zh'/'en' 钉死为中/英。见 i18n.ts 顶部的启动镜像说明。
export type LangOption = 'auto' | 'zh' | 'en';

/// 外观主题设置，跟 Rust 侧 `config.rs::AppConfig::theme` 一一对应：
/// 'auto' 跟随系统深浅色（浅→白昼画纸，深→烟熏云母），'light' 钉死白昼画纸，'dark' 钉死烟熏云母。
export type ThemeOption = 'auto' | 'light' | 'dark';

/// 设置面板通用区一次拉齐的初值，跟 Rust 侧 `commands.rs::SettingsDto`
/// 一一对应。`autostart_enabled` 是自启插件报告的真实系统态（不是 config 里
/// 语义不同的 `autostart_user_disabled`），字段名保持 snake_case 跟其它 DTO 一致。
export interface AppSettings {
	hotkey: string;
	/** 当前键盘布局下各键位的键帽字符（"Backquote" -> "²"）。 */
	key_labels?: Record<string, string>;
	autostart_enabled: boolean;
	lang: LangOption;
	theme: ThemeOption;
	ui_scale?: number;
	pinned?: boolean;
	window_position?: [number, number] | null;
}

/// 索引存储位置概况，跟 Rust 侧 `rebuild.rs::StorageInfoDto` 一一对应。
export interface StorageInfo {
	storage_dir: string;
	default_storage_dir: string;
	is_custom: boolean;
	is_available: boolean;
	total_bytes: number;
	index_bytes: number;
	ocr_queue_bytes: number;
	available_disk_bytes: number | null;
}

/// 一次存储位置迁移的返回结果，跟 Rust 侧 `rebuild.rs::MigrateStorageResultDto` 一一对应。
export interface MigrateStorageResult {
	info: StorageInfo;
	copied_bytes: number;
	had_existing_index: boolean;
	cleanup_warning: string | null;
}

/// 已注册的单个索引根目录概况，跟 Rust 侧 `commands.rs::IndexedRootDto` 一一对应。
export interface IndexedRoot {
	path: string;
	display_path: string;
	doc_count: number;
	respect_gitignore?: boolean;
	ocr_enabled?: boolean;
	media_text_enabled?: boolean;
}

/// 单个文件夹的选项；没给或 `null` 的保持原样。
export interface FolderOptions {
	respectGitignore?: boolean | null;
	ocrEnabled?: boolean | null;
	mediaTextEnabled?: boolean | null;
}

/// 预检报告里的子目录统计摘要。
export interface InspectDirBucket {
	name: string;
	files: number;
	images: number;
	bytes: number;
}

/// 建库/加根前的干跑预检结果，跟 Rust 侧 `commands.rs::InspectFolderDto` 一一对应。
export interface InspectFolderResult {
	path: string;
	drive_kind: string;
	effective_respect_gitignore: boolean;
	effective_ocr_enabled: boolean;
	text_files: number;
	head_only_text_files: number;
	doc_files: number;
	image_files: number;
	total_indexable_files: number;
	total_source_bytes: number;
	media_files: number;
	skipped_total: number;
	skipped_secret: number;
	skipped_oversize: number;
	skipped_ocr_disabled: number;
	estimated_index_bytes: number;
	estimated_text_seconds: number;
	estimated_ocr_seconds: number;
	scan_ms: number;
	top_dirs_by_files: InspectDirBucket[];
	top_dirs_by_images: InspectDirBucket[];
	already_indexed: boolean;
	nesting_conflict: string | null;
	advisories: string[];
	storage: StorageInfo;
}

/// 移除单个索引根目录的结果，跟 Rust 侧 `rebuild.rs::RemoveRootStatsDto` 一一对应。
export interface RemoveRootStats {
	removed: number;
}

export type RecommendedDirKind = 'desktop' | 'documents' | 'downloads' | (string & {});

/// 冷启动推荐的本机常用目录（桌面 / 文档 / 下载）。
export interface RecommendedDir {
	kind: RecommendedDirKind;
	path: string;
}

/// AI / MCP 一键接入信息与当前应用版本号，跟 Rust 侧 `commands.rs::McpInfoDto` 一一对应。
export interface McpInfo {
	version: string;
	binary_path: string;
	claude_code_command: string;
	mcp_json: string;
	codex_toml: string;
}

/// 本机探测到的单个可用编辑器，跟 Rust 侧 `commands.rs::DetectedEditorDto` 一一对应。
export interface DetectedEditor {
	id: string;
	name: string;
	binary: string;
}

/// 行号跳转编辑器设置快照，跟 Rust 侧 `commands.rs::LineEditorSettingsDto` 一一对应。
export interface LineEditorSettings {
	selected: string;
	custom_path: string | null;
	active_name: string | null;
	selected_missing: boolean;
	detected: DetectedEditor[];
}
