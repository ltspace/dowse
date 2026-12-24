import assert from 'node:assert/strict';
import test from 'node:test';

import {
	DEFAULT_UI_SCALE,
	MAX_UI_SCALE,
	MIN_UI_SCALE,
	formatUiScalePercent,
	normalizeUiScale,
	resolveZoomShortcutAction,
	stepUiScale
} from '../src/lib/uiScale.js';

test('normalizeUiScale clamps to [0.8, 1.5] and falls back to 1.0 on invalid values', () => {
	assert.equal(normalizeUiScale(undefined), DEFAULT_UI_SCALE);
	assert.equal(normalizeUiScale(NaN), DEFAULT_UI_SCALE);
	assert.equal(normalizeUiScale(Infinity), DEFAULT_UI_SCALE);
	assert.equal(normalizeUiScale(-0.5), DEFAULT_UI_SCALE);
	assert.equal(normalizeUiScale(0), DEFAULT_UI_SCALE);
	assert.equal(normalizeUiScale(0.5), MIN_UI_SCALE);
	assert.equal(normalizeUiScale(2.0), MAX_UI_SCALE);
	assert.equal(normalizeUiScale(1.2000000000000002), 1.2);
	assert.equal(normalizeUiScale(1.25), 1.25);
});

test('stepUiScale increments, decrements, aligns non-tenths, and clamps at bounds', () => {
	assert.equal(stepUiScale(1.0, 1), 1.1);
	assert.equal(stepUiScale(1.1, 1), 1.2);
	assert.equal(stepUiScale(1.2, 1), 1.3);
	assert.equal(stepUiScale(1.5, 1), 1.5);
	assert.equal(stepUiScale(1.0, -1), 0.9);
	assert.equal(stepUiScale(0.9, -1), 0.8);
	assert.equal(stepUiScale(0.8, -1), 0.8);
	assert.equal(stepUiScale(1.25, 1), 1.3);
	assert.equal(stepUiScale(1.25, -1), 1.2);
	assert.equal(stepUiScale(1.2, 0), 1.2);
});

test('formatUiScalePercent formats rounded percentages', () => {
	assert.equal(formatUiScalePercent(1.0), '100%');
	assert.equal(formatUiScalePercent(1.2), '120%');
	assert.equal(formatUiScalePercent(0.8), '80%');
	assert.equal(formatUiScalePercent(1.5), '150%');
	assert.equal(formatUiScalePercent(NaN), '100%');
});

test('resolveZoomShortcutAction matches Ctrl/Cmd zoom chords and skips AltGr/plain/Ctrl+Shift+-', () => {
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, key: '=', code: 'Equal' }), 'in');
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, shiftKey: true, key: '+', code: 'Equal' }), 'in');
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, key: '+', code: 'NumpadAdd' }), 'in');
	assert.equal(resolveZoomShortcutAction({ metaKey: true, key: '=', code: 'Equal' }), 'in');
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, key: '-', code: 'Minus' }), 'out');
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, key: '-', code: 'NumpadSubtract' }), 'out');
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, key: '0', code: 'Digit0' }), 'reset');
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, key: '0', code: 'Numpad0' }), 'reset');

	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, altKey: true, key: '=', code: 'Equal' }), null);
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, altKey: true, key: '-', code: 'Minus' }), null);
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, shiftKey: true, key: '_', code: 'Minus' }), null);
	assert.equal(resolveZoomShortcutAction({ ctrlKey: true, shiftKey: true, key: ')', code: 'Digit0' }), null);
	assert.equal(resolveZoomShortcutAction({ key: '=', code: 'Equal' }), null);
	assert.equal(resolveZoomShortcutAction({ key: '-', code: 'Minus' }), null);
	assert.equal(resolveZoomShortcutAction({ key: '0', code: 'Digit0' }), null);
});
