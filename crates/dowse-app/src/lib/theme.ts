import type { ThemeOption } from './types';

export const THEME_STORAGE_KEY = 'dowse.theme';
export type ResolvedTheme = 'framed-sheet' | 'smoked-mica';

let currentPreference: ThemeOption = readCachedTheme();
let mediaCleanup: (() => void) | null = null;

function normalizeThemeOption(raw: unknown): ThemeOption {
	if (raw === 'light' || raw === 'dark' || raw === 'auto') return raw;
	return 'auto';
}

export function readCachedTheme(): ThemeOption {
	if (typeof localStorage === 'undefined') return 'auto';
	try {
		return normalizeThemeOption(localStorage.getItem(THEME_STORAGE_KEY));
	} catch {
		return 'auto';
	}
}

export function resolveTheme(pref: ThemeOption): ResolvedTheme {
	if (pref === 'light') return 'framed-sheet';
	if (pref === 'dark') return 'smoked-mica';
	if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
		return window.matchMedia('(prefers-color-scheme: dark)').matches
			? 'smoked-mica'
			: 'framed-sheet';
	}
	return 'framed-sheet';
}

function writeDomTheme(resolved: ResolvedTheme): void {
	if (typeof document === 'undefined') return;
	const root = document.documentElement;
	root.dataset.theme = resolved;
	root.style.colorScheme = resolved === 'smoked-mica' ? 'dark' : 'light';
}

export function getThemePreference(): ThemeOption {
	return currentPreference;
}

export function applyThemePreference(next: ThemeOption): ResolvedTheme {
	currentPreference = normalizeThemeOption(next);
	try {
		localStorage.setItem(THEME_STORAGE_KEY, currentPreference);
	} catch {
		// 忽略隐私模式或只读环境下的 localStorage 写入失败。
	}
	const resolved = resolveTheme(currentPreference);
	writeDomTheme(resolved);
	return resolved;
}

export function initializeTheme(fromConfig?: ThemeOption): () => void {
	applyThemePreference(fromConfig ?? readCachedTheme());

	if (mediaCleanup) {
		mediaCleanup();
		mediaCleanup = null;
	}

	if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
		const mql = window.matchMedia('(prefers-color-scheme: dark)');
		const onChange = () => {
			if (currentPreference === 'auto') {
				writeDomTheme(mql.matches ? 'smoked-mica' : 'framed-sheet');
			}
		};
		mql.addEventListener('change', onChange);
		mediaCleanup = () => mql.removeEventListener('change', onChange);
	}

	return () => {
		if (mediaCleanup) {
			mediaCleanup();
			mediaCleanup = null;
		}
	};
}
