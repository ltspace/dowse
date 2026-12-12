import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';

test('theme manager resolves auto/light/dark and reacts to system color-scheme changes', async () => {
	const source = readFileSync(new URL('../src/lib/theme.ts', import.meta.url), 'utf8');
	const { outputText } = ts.transpileModule(source, {
		compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 }
	});

	const savedWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
	const savedDocument = Object.getOwnPropertyDescriptor(globalThis, 'document');
	const savedStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');

	let stored = null;
	let osDark = false;
	const listeners = new Set();
	const rootEl = { dataset: {}, style: {} };

	Object.defineProperty(globalThis, 'localStorage', {
		configurable: true,
		value: {
			getItem() {
				return stored;
			},
			setItem(_k, v) {
				stored = v;
			}
		}
	});
	Object.defineProperty(globalThis, 'document', {
		configurable: true,
		value: { documentElement: rootEl }
	});
	Object.defineProperty(globalThis, 'window', {
		configurable: true,
		value: {
			matchMedia() {
				return {
					get matches() {
						return osDark;
					},
					addEventListener(_evt, fn) {
						listeners.add(fn);
					},
					removeEventListener(_evt, fn) {
						listeners.delete(fn);
					}
				};
			}
		}
	});

	try {
		const mod = await import(
			`data:text/javascript;base64,${Buffer.from(outputText).toString('base64')}`
		);

		const cleanup = mod.initializeTheme('auto');
		assert.equal(rootEl.dataset.theme, 'framed-sheet');
		assert.equal(rootEl.style.colorScheme, 'light');
		assert.equal(stored, 'auto');

		osDark = true;
		for (const fn of listeners) fn();
		assert.equal(rootEl.dataset.theme, 'smoked-mica');
		assert.equal(rootEl.style.colorScheme, 'dark');

		mod.applyThemePreference('light');
		assert.equal(rootEl.dataset.theme, 'framed-sheet');
		assert.equal(stored, 'light');

		// Manual 'light' ignores OS dark mode
		osDark = true;
		for (const fn of listeners) fn();
		assert.equal(rootEl.dataset.theme, 'framed-sheet');

		mod.applyThemePreference('dark');
		assert.equal(rootEl.dataset.theme, 'smoked-mica');
		assert.equal(stored, 'dark');

		cleanup();
		assert.equal(listeners.size, 0);
	} finally {
		if (savedWindow) Object.defineProperty(globalThis, 'window', savedWindow);
		else delete globalThis.window;
		if (savedDocument) Object.defineProperty(globalThis, 'document', savedDocument);
		else delete globalThis.document;
		if (savedStorage) Object.defineProperty(globalThis, 'localStorage', savedStorage);
		else delete globalThis.localStorage;
	}
});
