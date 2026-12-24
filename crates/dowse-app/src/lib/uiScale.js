export const DEFAULT_UI_SCALE = 1.0;
export const MIN_UI_SCALE = 0.8;
export const MAX_UI_SCALE = 1.5;
export const UI_SCALE_STEP = 0.1;

/**
 * 规范化界面缩放比例：非有限数或非正值回退 1.0，其余夹紧到 `[0.8, 1.5]` 并保留两位小数。
 * @param {unknown} value
 * @returns {number}
 */
export function normalizeUiScale(value) {
	const n = Number(value);
	if (!Number.isFinite(n) || n <= 0) return DEFAULT_UI_SCALE;
	const clamped = Math.min(MAX_UI_SCALE, Math.max(MIN_UI_SCALE, n));
	return Math.round(clamped * 100) / 100;
}

/**
 * 按 0.1 步长递增或递减界面缩放比例（从非整数十分位出发时对齐到相邻 0.1 档位）。
 * @param {unknown} current
 * @param {number} delta
 * @returns {number}
 */
export function stepUiScale(current, delta) {
	const cur = normalizeUiScale(current);
	if (delta > 0) {
		return normalizeUiScale(Math.floor(cur * 10 + 1e-6 + 1) / 10);
	}
	if (delta < 0) {
		return normalizeUiScale(Math.ceil(cur * 10 - 1e-6 - 1) / 10);
	}
	return cur;
}

/**
 * 格式化界面缩放百分比标签（如 `1.2` -> `'120%'`）。
 * @param {unknown} scale
 * @returns {string}
 */
export function formatUiScalePercent(scale) {
	return `${Math.round(normalizeUiScale(scale) * 100)}%`;
}

/**
 * @typedef {{
 *   ctrlKey?: boolean;
 *   metaKey?: boolean;
 *   altKey?: boolean;
 *   shiftKey?: boolean;
 *   key?: string;
 *   code?: string;
 * }} ZoomShortcutEvent
 */

/**
 * 解析界面缩放快捷键（`Ctrl+=` / `Ctrl+Shift+=` / `Ctrl+NumpadAdd`、`Ctrl+-` / `Ctrl+NumpadSubtract`、`Ctrl+0` / `Ctrl+Numpad0`）。
 * 跳过含 `Alt` 的组合键以免误拦 `AltGr`。
 * @param {ZoomShortcutEvent} e
 * @returns {'in' | 'out' | 'reset' | null}
 */
export function resolveZoomShortcutAction(e) {
	if (!(e.ctrlKey || e.metaKey) || e.altKey) return null;
	if (e.code === 'Equal' || e.code === 'NumpadAdd' || e.key === '+' || e.key === '=') {
		return 'in';
	}
	if (!e.shiftKey && (e.code === 'Minus' || e.code === 'NumpadSubtract' || e.key === '-')) {
		return 'out';
	}
	if (!e.shiftKey && (e.code === 'Digit0' || e.code === 'Numpad0' || e.key === '0')) {
		return 'reset';
	}
	return null;
}
