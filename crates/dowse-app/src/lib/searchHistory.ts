// 搜索历史的读写与纯内存转换层：桌面端权威存储已迁移至 Rust `config.json`
// 原子落盘，避免异常退出/强杀时 WebView2 localStorage LevelDB 校验块损坏
// 导致历史回滚；localStorage 仅保留为无后端环境（单测/浏览器预览）的兜底。

const STORAGE_KEY = 'dowse:search-history';
const MAX_ENTRIES = 10;

export function loadLocalHistory(): string[] {
	try {
		const raw = localStorage.getItem(STORAGE_KEY);
		if (!raw) return [];
		const parsed = JSON.parse(raw);
		if (!Array.isArray(parsed)) return [];
		return parsed
			.filter((x): x is string => typeof x === 'string')
			.map((x) => x.trim())
			.filter(Boolean)
			.slice(0, MAX_ENTRIES);
	} catch {
		// localStorage 不可用（隐私/受限环境）或存的 JSON 损坏时退化成空历史。
		return [];
	}
}

export function saveLocalHistory(entries: readonly string[]): void {
	try {
		localStorage.setItem(STORAGE_KEY, JSON.stringify(entries.slice(0, MAX_ENTRIES)));
	} catch {
		// 同上，写入失败静默忽略。
	}
}

/// 纯函数：记录一次"打开"——去空白、同词去重并提到最前、截断到 10 条。
export function applyRecordHistory(current: readonly string[], query: string): string[] {
	const trimmed = query.trim();
	if (!trimmed) return [...current];
	const existing = current.filter((q) => q !== trimmed);
	return [trimmed, ...existing].slice(0, MAX_ENTRIES);
}

/// 纯函数：按词移除一条历史。
export function applyRemoveHistoryEntry(current: readonly string[], query: string): string[] {
	return current.filter((q) => q !== query);
}

export function loadHistory(): string[] {
	return loadLocalHistory();
}

export function recordHistory(query: string): string[] {
	const next = applyRecordHistory(loadLocalHistory(), query);
	saveLocalHistory(next);
	return next;
}

export function removeHistoryEntry(query: string): string[] {
	const next = applyRemoveHistoryEntry(loadLocalHistory(), query);
	saveLocalHistory(next);
	return next;
}

export function clearHistory(): string[] {
	saveLocalHistory([]);
	return [];
}
