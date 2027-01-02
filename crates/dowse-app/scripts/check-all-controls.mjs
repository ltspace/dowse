import { withBrowser, evaluate, installMockRuntime } from './capture-readme-screenshots.mjs';

function setupControlsMock() {
	let mockRoots = [
		{ path: 'D:\\code\\opencode', display_path: 'D:\\code\\opencode', doc_count: 18420, respect_gitignore: true, ocr_enabled: true },
		{ path: 'D:\\docs\\specs', display_path: 'D:\\docs\\specs', doc_count: 640, respect_gitignore: true, ocr_enabled: true },
		{ path: 'D:\\docs\\finance', display_path: 'D:\\docs\\finance', doc_count: 420, respect_gitignore: true, ocr_enabled: false },
		{ path: 'D:\\notes\\daily', display_path: 'D:\\notes\\daily', doc_count: 315, respect_gitignore: true, ocr_enabled: true },
		{ path: 'D:\\projects\\alpha', display_path: 'D:\\projects\\alpha', doc_count: 280, respect_gitignore: true, ocr_enabled: false },
		{ path: 'D:\\projects\\beta', display_path: 'D:\\projects\\beta', doc_count: 195, respect_gitignore: true, ocr_enabled: false },
		{ path: 'D:\\projects\\gamma', display_path: 'D:\\projects\\gamma', doc_count: 140, respect_gitignore: true, ocr_enabled: false },
		{ path: 'D:\\archive\\2025', display_path: 'D:\\archive\\2025', doc_count: 88, respect_gitignore: false, ocr_enabled: true }
	];
	let mockHistory = ['mcp oauth', 'PRUNE_PROTECT', 'session.compacted'];
	let mockWindowPos = [-1400, 180];
	let mockUiScale = 1.0;
	let mockHotkey = 'Alt+Backquote';
	window.__lastCopiedText = null;
	window.__mockNextOpenPath = null;
	window.__mockConfirmResult = false;
	if (navigator.clipboard) {
		navigator.clipboard.writeText = async (text) => {
			window.__lastCopiedText = String(text);
		};
	}

	const baseInvoke = window.__TAURI_INTERNALS__.invoke.bind(window.__TAURI_INTERNALS__);
	window.__TAURI_INTERNALS__.invoke = async (cmd, args = {}) => {
		if (cmd === 'plugin:clipboard-manager|write_text') {
			window.__lastCopiedText = String(args.text ?? '');
			window.__screenshotCommands.push({ command: cmd, args });
			return null;
		}
		if (cmd === 'plugin:dialog|open') {
			window.__screenshotCommands.push({ command: cmd, args });
			return window.__mockNextOpenPath;
		}
		if (cmd === 'plugin:dialog|message') {
			window.__screenshotCommands.push({ command: cmd, args });
			const okText = args?.buttons?.OkCancelCustom?.[0] ?? 'Ok';
			const cancelText = args?.buttons?.OkCancelCustom?.[1] ?? 'Cancel';
			return window.__mockConfirmResult ? okText : cancelText;
		}
		if (cmd === 'search') {
			const page = await baseInvoke(cmd, args);
			return {
				...page,
				hits: (page?.hits ?? []).map((h) => ({
					...h,
					path: h.path.startsWith('\\\\?\\') ? h.path : `\\\\?\\${h.path}`
				}))
			};
		}
		if (cmd === 'index_status') {
			window.__screenshotCommands.push({ command: cmd, args });
			return {
				has_index: true,
				num_docs: mockRoots.reduce((sum, r) => sum + r.doc_count, 0),
				roots: mockRoots.map((r) => r.display_path)
			};
		}
		if (cmd === 'list_indexed_roots') {
			window.__screenshotCommands.push({ command: cmd, args });
			return mockRoots.map((r) => ({ ...r }));
		}
		if (cmd === 'set_indexed_root_options') {
			window.__screenshotCommands.push({ command: cmd, args });
			const target = mockRoots.find((r) => r.path === args.dir);
			if (target) {
				if (typeof args.respectGitignore === 'boolean') target.respect_gitignore = args.respectGitignore;
				if (typeof args.ocrEnabled === 'boolean') target.ocr_enabled = args.ocrEnabled;
				if (typeof args.mediaTextEnabled === 'boolean') target.media_text_enabled = args.mediaTextEnabled;
				return { ...target };
			}
			return null;
		}
		if (cmd === 'remove_indexed_root') {
			window.__screenshotCommands.push({ command: cmd, args });
			mockRoots = mockRoots.filter((r) => r.path !== args.dir);
			return { removed: 88 };
		}
		if (cmd === 'get_search_history') {
			window.__screenshotCommands.push({ command: cmd, args });
			return [...mockHistory];
		}
		if (cmd === 'set_search_history') {
			window.__screenshotCommands.push({ command: cmd, args });
			mockHistory = Array.isArray(args.entries) ? [...args.entries] : [];
			return [...mockHistory];
		}
		if (cmd === 'get_config') {
			window.__screenshotCommands.push({ command: cmd, args });
			return {
				hotkey: mockHotkey,
				autostart_enabled: true,
				lang: 'en',
				theme: 'light',
				ui_scale: mockUiScale,
				pinned: false,
				window_position: mockWindowPos
			};
		}
		if (cmd === 'set_ui_scale') {
			window.__screenshotCommands.push({ command: cmd, args });
			const raw = Number(args.scale);
			mockUiScale =
				Number.isFinite(raw) && raw > 0
					? Math.round(Math.min(1.5, Math.max(0.8, raw)) * 100) / 100
					: 1.0;
			return mockUiScale;
		}
		if (cmd === 'set_hotkey') {
			window.__screenshotCommands.push({ command: cmd, args });
			mockHotkey = String(args.hotkey ?? mockHotkey);
			return null;
		}
		if (cmd === 'reset_window_position') {
			window.__screenshotCommands.push({ command: cmd, args });
			mockWindowPos = null;
			return null;
		}
		return baseInvoke(cmd, args);
	};
}

async function waitFor(client, expression, label) {
	for (let attempt = 0; attempt < 60; attempt++) {
		if (await evaluate(client, expression)) {
			console.log('PASS ' + label);
			return;
		}
		await new Promise((resolve) => setTimeout(resolve, 40));
	}
	const diag = await evaluate(
		client,
		`({ active: document.activeElement?.className ?? '', errors: window.__screenshotErrors, lastCmds: window.__screenshotCommands.slice(-6) })`
	);
	throw new Error(`FAILED: ${label}\nDiagnostic: ${JSON.stringify(diag)}`);
}

async function setInputValue(client, selector, value) {
	await evaluate(
		client,
		`(() => {
			const el = document.querySelector(${JSON.stringify(selector)});
			if (!el) throw new Error('Missing input: ' + ${JSON.stringify(selector)});
			el.focus();
			el.value = ${JSON.stringify(value)};
			el.dispatchEvent(new InputEvent('input', { bubbles: true }));
		})()`
	);
}

await withBrowser(async (client, baseUrl) => {
	await client.call('Page.addScriptToEvaluateOnNewDocument', {
		source: `(${installMockRuntime.toString()})('en', 'hero'); (${setupControlsMock.toString()})();`
	});
	await client.call('Page.navigate', { url: baseUrl });
	await waitFor(client, `!!document.querySelector('.search-input')`, 'app mounted');

	// Folder sync strip: count only while scanning, count and bar while writing, gone at the end
	const sendSync = (payload) =>
		evaluate(
			client,
			`(() => {
				const listener = window.__screenshotCommands.find(
					(c) => c.command === 'plugin:event|listen' && c.args?.event === 'dowse://sync-progress'
				);
				window.__TAURI_INTERNALS__.runCallback(listener.args.handler, { payload: ${JSON.stringify(payload)} });
			})()`
		);
	await sendSync({ root: 'D:\\', stage: 'scanning', processed: 12400, total: null });
	await waitFor(
		client,
		`(() => {
			const strip = document.querySelector('.strip');
			return strip?.textContent.includes('D:\\\\') && strip.textContent.includes('files compared') && !strip.querySelector('.track');
		})()`,
		'folder sync shows the scanned count without a progress bar'
	);
	await sendSync({ root: 'D:\\', stage: 'indexing', processed: 3200, total: 18000 });
	await waitFor(
		client,
		`document.querySelector('.strip')?.textContent.includes('/ 18,000') && !!document.querySelector('.strip .track')`,
		'folder sync shows the written count with a progress bar'
	);
	await sendSync(null);
	await waitFor(client, `!document.querySelector('.strip')`, 'folder sync strip disappears when the sync ends');

	// A. Empty State (Idle) & History
	await waitFor(
		client,
		`document.querySelectorAll('.root-chip:not(.more)').length === 6 && document.querySelector('.root-chip.more')?.textContent?.trim() === '+2'`,
		'idle shows 6 root chips and +2 overflow pill'
	);
	await evaluate(client, `document.querySelector('.root-chip.more').click()`);
	await waitFor(
		client,
		`document.querySelectorAll('.root-chip:not(.more)').length === 8`,
		'expanding +2 reveals all 8 root chips'
	);
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.idle-actions .link')).find(b => b.textContent.trim() === 'Collapse').click()`
	);
	await waitFor(
		client,
		`document.querySelectorAll('.root-chip:not(.more)').length === 6`,
		'Collapse restores 6 root chips'
	);

	// Syntax quick-tip chip inserts filter snippet
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.syntax-chip')).find(b => b.textContent.includes('ext:pdf')).click()`
	);
	await waitFor(
		client,
		`document.querySelector('.search-input').value.startsWith('ext:pdf')`,
		'syntax chip inserts ext:pdf into search input'
	);
	await setInputValue(client, '.search-input', '');
	await waitFor(
		client,
		`document.querySelectorAll('.root-chip:not(.more)').length === 6`,
		'clearing syntax chip returns to idle state'
	);

	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.idle-actions .link')).find(b => b.textContent.trim() === 'Manage folders').click()`
	);
	await waitFor(
		client,
		`document.querySelector('[role="tab"][aria-selected="true"]')?.textContent?.includes('Index & Rules')`,
		'Manage folders opens Settings on Index & Rules tab'
	);
	await evaluate(client, `document.querySelector('button.close').click()`);
	await waitFor(client, `!document.querySelector('.scrim')`, 'Settings close button closes panel');

	await evaluate(client, `document.querySelector('.root-chip:not(.more)').click()`);
	await waitFor(
		client,
		`document.querySelector('.search-input').value.startsWith('path:') && window.__screenshotCommands.some(c => c.command === 'search' && String(c.args?.query ?? '').startsWith('path:'))`,
		'root chip scopes search with path: filter'
	);
	await setInputValue(client, '.search-input', '');
	await waitFor(
		client,
		`document.querySelectorAll('.history-item').length === 3`,
		'idle displays 3 search history entries'
	);

	await evaluate(client, `document.querySelectorAll('.history-item')[1].click()`);
	await waitFor(
		client,
		`document.querySelector('.search-input').value === 'PRUNE_PROTECT' && window.__screenshotCommands.some(c => c.command === 'search' && c.args?.query === 'PRUNE_PROTECT')`,
		'clicking history item fills query and searches'
	);
	await setInputValue(client, '.search-input', '');
	await waitFor(
		client,
		`document.querySelectorAll('.history-item').length === 3`,
		'clearing input returns to history list'
	);

	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', code: 'ArrowDown', bubbles: true, cancelable: true }));
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', code: 'Delete', bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`document.querySelectorAll('.history-item').length === 2 && window.__screenshotCommands.some(c => c.command === 'set_search_history' && c.args?.entries?.length === 2)`,
		'Delete removes selected history entry'
	);

	await evaluate(client, `document.querySelector('.history-clear').click()`);
	await waitFor(
		client,
		`!document.querySelector('.history') && window.__screenshotCommands.some(c => c.command === 'set_search_history' && Array.isArray(c.args?.entries) && c.args.entries.length === 0)`,
		'Clear empties search history'
	);

	// B. Top Header Toolbar Buttons & Shortcuts
	await setInputValue(client, '.search-input', 'compaction');
	await waitFor(
		client,
		`document.querySelectorAll('.results .row').length >= 10`,
		'search renders compaction results'
	);

	// Type filter dropdown
	await evaluate(client, `document.querySelectorAll('.controls .dropdown .trigger')[0].click()`);
	await waitFor(client, `!!document.querySelector('.controls .menu [role="option"]')`, 'type menu opens');
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.controls .menu [role="option"]')).find(b => b.textContent.trim() === 'Code').click()`
	);
	await waitFor(
		client,
		`(() => {
			const trig = document.querySelectorAll('.controls .dropdown .trigger')[0];
			return trig.classList.contains('marked') && trig.textContent.includes('Code') && window.__screenshotCommands.some(c => c.command === 'search' && c.args?.extGroup === 'code');
		})()`,
		'type filter dropdown selects Code and searches'
	);
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'p', code: 'KeyP', ctrlKey: true, bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(client, `!!document.querySelector('.controls .menu [role="option"]')`, 'Ctrl+P opens type menu');
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.controls .menu [role="option"]')).find(b => b.textContent.trim() === 'All').click()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.filter(c => c.command === 'search').at(-1)?.args?.extGroup === 'all'`,
		'Ctrl+P resets type filter to All'
	);

	// Sort dropdown
	await evaluate(client, `document.querySelectorAll('.controls .dropdown .trigger')[1].click()`);
	await waitFor(client, `!!document.querySelector('.controls .menu [role="option"]')`, 'sort menu opens');
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.controls .menu [role="option"]')).find(b => b.textContent.trim() === 'Newest').click()`
	);
	await waitFor(
		client,
		`(() => {
			const trig = document.querySelectorAll('.controls .dropdown .trigger')[1];
			return trig.textContent.includes('Newest') && window.__screenshotCommands.some(c => c.command === 'search' && c.args?.sort === 'mtime_desc');
		})()`,
		'sort dropdown selects Newest and searches'
	);
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 's', code: 'KeyS', ctrlKey: true, bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(client, `!!document.querySelector('.controls .menu [role="option"]')`, 'Ctrl+S opens sort menu');
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.controls .menu [role="option"]')).find(b => b.textContent.trim() === 'Relevance').click()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.filter(c => c.command === 'search').at(-1)?.args?.sort === 'relevance'`,
		'Ctrl+S resets sort to Relevance'
	);

	// Pin button & Ctrl+D
	await evaluate(client, `document.querySelector('button.pin').click()`);
	await waitFor(
		client,
		`document.querySelector('button.pin').getAttribute('aria-pressed') === 'true' && window.__screenshotCommands.some(c => c.command === 'set_pinned' && c.args?.pinned === true)`,
		'Pin button toggles pinned on'
	);
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'd', code: 'KeyD', ctrlKey: true, bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`document.querySelector('button.pin').getAttribute('aria-pressed') === 'false' && window.__screenshotCommands.filter(c => c.command === 'set_pinned').at(-1)?.args?.pinned === false`,
		'Ctrl+D toggles pinned off'
	);

	// Maximize button & F11
	await evaluate(client, `document.querySelector('button.maximize').click()`);
	await waitFor(
		client,
		`document.querySelector('button.maximize').getAttribute('aria-pressed') === 'true' && document.querySelector('.panel').classList.contains('maximized') && window.__screenshotCommands.some(c => c.command === 'toggle_maximize')`,
		'Maximize button maximizes window'
	);
	await client.call('Input.dispatchKeyEvent', { type: 'keyDown', key: 'F11', code: 'F11', windowsVirtualKeyCode: 122 });
	await client.call('Input.dispatchKeyEvent', { type: 'keyUp', key: 'F11', code: 'F11', windowsVirtualKeyCode: 122 });
	await waitFor(
		client,
		`document.querySelector('button.maximize').getAttribute('aria-pressed') === 'false' && !document.querySelector('.panel').classList.contains('maximized')`,
		'F11 restores window'
	);

	// Settings gear button & scrim click
	await evaluate(client, `document.querySelector('button.settings').click()`);
	await waitFor(
		client,
		`document.querySelector('[role="tab"][aria-selected="true"]')?.textContent?.includes('General')`,
		'Settings gear button opens General tab'
	);
	await evaluate(client, `document.querySelector('.scrim').click()`);
	await waitFor(client, `!document.querySelector('.scrim')`, 'clicking Settings scrim closes panel');

	// C. Results List, Pagination, Split Divider, Result Actions & Shortcut Overlay
	await waitFor(
		client,
		`document.querySelector('.page-number')?.textContent?.trim() === '1 / 3' && !document.querySelector('[aria-label="Next page"]').disabled`,
		'pagination starts at 1 / 3'
	);
	await evaluate(client, `document.querySelector('[aria-label="Next page"]').click()`);
	await waitFor(
		client,
		`document.querySelector('.page-number')?.textContent?.trim() === '2 / 3' && window.__screenshotCommands.some(c => c.command === 'search' && c.args?.offset === 50) && !document.querySelector('[aria-label="Previous page"]').disabled`,
		'Next page advances to 2 / 3'
	);
	await evaluate(client, `document.querySelector('[aria-label="Previous page"]').click()`);
	await waitFor(
		client,
		`document.querySelector('.page-number')?.textContent?.trim() === '1 / 3' && window.__screenshotCommands.filter(c => c.command === 'search').at(-1)?.args?.offset === 0`,
		'Previous page returns to 1 / 3'
	);

	// Split divider keyboard resize
	const beforeSplit = await evaluate(
		client,
		`parseFloat(getComputedStyle(document.querySelector('.body')).getPropertyValue('--results-width'))`
	);
	await evaluate(
		client,
		`(() => {
			const div = document.querySelector('input.divider-v');
			div.focus();
			div.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', code: 'ArrowRight', bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`parseFloat(getComputedStyle(document.querySelector('.body')).getPropertyValue('--results-width')) > ${beforeSplit} && localStorage.getItem('dowse:results-preview-split') !== null`,
		'split divider ArrowRight widens results pane and persists ratio'
	);
	const afterRight = await evaluate(
		client,
		`parseFloat(getComputedStyle(document.querySelector('.body')).getPropertyValue('--results-width'))`
	);
	await evaluate(
		client,
		`document.querySelector('input.divider-v').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', code: 'ArrowLeft', bubbles: true, cancelable: true }))`
	);
	await waitFor(
		client,
		`parseFloat(getComputedStyle(document.querySelector('.body')).getPropertyValue('--results-width')) < ${afterRight}`,
		'split divider ArrowLeft narrows results pane'
	);

	// Result row actions
	await evaluate(client, `document.querySelector('.results .row').click()`);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'open_file') && window.__screenshotCommands.some(c => c.command === 'set_search_history' && c.args?.entries?.[0] === 'compaction')`,
		'clicking result row opens file and records search history'
	);
	await evaluate(
		client,
		`document.querySelector('.results .row').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'show_result_context_menu')`,
		'contextmenu invokes native result menu'
	);
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			const end = input.value.length;
			input.setSelectionRange(end, end);
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', ctrlKey: true, bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'reveal_in_folder')`,
		'Ctrl+Enter invokes reveal_in_folder'
	);
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			const end = input.value.length;
			input.setSelectionRange(end, end);
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'c', code: 'KeyC', ctrlKey: true, bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`document.querySelector('.toast')?.textContent?.includes('Path copied.') && typeof window.__lastCopiedText === 'string' && window.__lastCopiedText.length > 0 && !window.__lastCopiedText.startsWith('\\\\\\\\?\\\\')`,
		'Ctrl+C copies clean display_path without \\\\?\\ prefix and displays toast'
	);

	// Cross-file preview race guard (P1-30): select row 1 (compaction.ts, 2 windows), step to window 2 (line 86),
	// then immediately press ArrowUp (back to row 0 overflow.ts, line 14) + Ctrl+Shift+Enter before the 40ms debounce.
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', code: 'ArrowDown', bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`document.querySelector('.step-count')?.textContent?.trim() === '1 / 2'`,
		'row 1 (compaction.ts) preview loaded with 1 / 2 match windows'
	);
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', code: 'ArrowDown', altKey: true, bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`document.querySelector('.step-count')?.textContent?.trim() === '2 / 2'`,
		'row 1 stepped to window 2 (line 86)'
	);
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', code: 'ArrowUp', bubbles: true, cancelable: true }));
			input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`(() => {
			const call = window.__screenshotCommands.filter(c => c.command === 'open_file_at_line').at(-1);
			return call && String(call.args?.path ?? '').endsWith('overflow.ts') && call.args?.line === 14;
		})()`,
		'rapid ArrowUp + Ctrl+Shift+Enter opens newly selected file at its own line (14), never previous file line (86) or null'
	);

	// Shortcut overlay (Ctrl+/)
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.dispatchEvent(new KeyboardEvent('keydown', { key: '/', code: 'Slash', ctrlKey: true, bubbles: true, cancelable: true }));
		})()`
	);
	await waitFor(
		client,
		`(() => {
			const dlg = document.querySelector('[aria-label="Shortcut cheat sheet"]');
			return dlg && ['UI zoom', 'Settings', 'Maximize'].every(label => dlg.textContent.includes(label));
		})()`,
		'Ctrl+/ opens shortcut cheat sheet with UI zoom, Settings, and Maximize'
	);
	await evaluate(client, `document.querySelector('button.scrim').click()`);
	await waitFor(client, `!document.querySelector('[aria-label="Shortcut cheat sheet"]')`, 'clicking shortcut overlay closes it');

	// D. Settings Panel — General Tab (all controls)
	await evaluate(client, `document.querySelector('button.settings').click()`);
	await waitFor(
		client,
		`document.querySelector('[role="tab"][aria-selected="true"]')?.textContent?.includes('General')`,
		'Settings opens on General tab for full control audit'
	);

	// Hotkey capture + confirm
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.card button')).find(b => b.textContent.trim() === 'Change').click()`
	);
	await waitFor(client, `!!document.querySelector('.hotkey-btn.capturing')`, 'hotkey capture mode entered');
	await evaluate(
		client,
		`document.querySelector('.hotkey-btn.capturing').dispatchEvent(new KeyboardEvent('keydown', { key: 'k', code: 'KeyK', ctrlKey: true, altKey: true, bubbles: true, cancelable: true }))`
	);
	await waitFor(
		client,
		`document.querySelector('.hotkey-chip')?.textContent?.trim() === 'Ctrl+Alt+K'`,
		'hotkey capture previews Ctrl+Alt+K'
	);
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.card button')).find(b => b.textContent.trim() === 'Confirm').click()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'set_hotkey' && c.args?.hotkey === 'Ctrl+Alt+KeyK') && document.querySelector('.card')?.textContent?.includes('Shortcut updated.')`,
		'Confirm saves Ctrl+Alt+KeyK hotkey'
	);

	// Appearance 3-way segmented control
	const clickFieldBtn = async (fieldLabel, btnLabel) => {
		await evaluate(
			client,
			`(() => {
				const field = Array.from(document.querySelectorAll('.card .field')).find(f => f.querySelector('.field-label')?.textContent?.trim() === ${JSON.stringify(fieldLabel)});
				if (!field) throw new Error('Missing field: ' + ${JSON.stringify(fieldLabel)});
				const btn = Array.from(field.querySelectorAll('button')).find(b => b.textContent.trim() === ${JSON.stringify(btnLabel)});
				if (!btn) throw new Error('Missing button ' + ${JSON.stringify(btnLabel)} + ' in ' + ${JSON.stringify(fieldLabel)});
				btn.click();
			})()`
		);
	};

	await clickFieldBtn('Appearance', 'Smoked Mica');
	await waitFor(
		client,
		`document.documentElement.dataset.theme === 'smoked-mica' && window.__screenshotCommands.some(c => c.command === 'set_theme' && c.args?.theme === 'dark')`,
		'Appearance switches to Smoked Mica'
	);
	await clickFieldBtn('Appearance', 'Framed Sheet');
	await waitFor(
		client,
		`document.documentElement.dataset.theme === 'framed-sheet' && window.__screenshotCommands.some(c => c.command === 'set_theme' && c.args?.theme === 'light')`,
		'Appearance switches to Framed Sheet'
	);
	await clickFieldBtn('Appearance', 'System');
	await waitFor(
		client,
		`window.__screenshotCommands.filter(c => c.command === 'set_theme').at(-1)?.args?.theme === 'auto'`,
		'Appearance switches to System'
	);

	// UI scale controls
	await evaluate(client, `document.querySelector('[aria-label="Decrease UI scale"]').click()`);
	await waitFor(
		client,
		`document.querySelector('.scale-value')?.textContent?.trim() === '90%' && Math.abs((window.__screenshotCommands.filter(c => c.command === 'set_ui_scale').at(-1)?.args?.scale ?? 0) - 0.9) < 1e-6`,
		'UI scale decrease reaches 90%'
	);
	await evaluate(client, `document.querySelector('[aria-label="Increase UI scale"]').click()`);
	await waitFor(client, `document.querySelector('.scale-value')?.textContent?.trim() === '100%'`, 'UI scale returns to 100%');
	await evaluate(client, `document.querySelector('[aria-label="Increase UI scale"]').click()`);
	await waitFor(
		client,
		`document.querySelector('.scale-value')?.textContent?.trim() === '110%' && Math.abs((window.__screenshotCommands.filter(c => c.command === 'set_ui_scale').at(-1)?.args?.scale ?? 0) - 1.1) < 1e-6`,
		'UI scale increase reaches 110%'
	);
	await clickFieldBtn('UI scale', 'Reset');
	await waitFor(
		client,
		`document.querySelector('.scale-value')?.textContent?.trim() === '100%' && window.__screenshotCommands.filter(c => c.command === 'set_ui_scale').at(-1)?.args?.scale === 1`,
		'UI scale Reset restores 100%'
	);

	// Launch at startup
	await clickFieldBtn('Launch at startup', 'Off');
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'set_autostart' && c.args?.enabled === false)`,
		'Launch at startup toggles Off'
	);
	await clickFieldBtn('Launch at startup', 'On');
	await waitFor(
		client,
		`window.__screenshotCommands.filter(c => c.command === 'set_autostart').at(-1)?.args?.enabled === true`,
		'Launch at startup toggles On'
	);

	// Language
	await clickFieldBtn('Language', '中文');
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'set_lang' && c.args?.lang === 'zh') && document.querySelector('.field-hint.restart')?.textContent?.includes('Takes effect after restart.')`,
		'Language selects zh and shows restart hint'
	);
	await clickFieldBtn('Language', 'English');
	await waitFor(
		client,
		`window.__screenshotCommands.filter(c => c.command === 'set_lang').at(-1)?.args?.lang === 'en'`,
		'Language switches back to en'
	);

	// Window position Reset
	await clickFieldBtn('Window position', 'Reset position');
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'reset_window_position') && document.querySelector('.card')?.textContent?.includes('Window position reset to default.')`,
		'Reset position invokes reset_window_position'
	);

	// Index storage buttons
	await clickFieldBtn('Index storage', 'Open folder');
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'open_storage_dir')`,
		'Index storage Open folder invokes open_storage_dir'
	);
	await clickFieldBtn('Index storage', 'Reset default');
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'migrate_storage' && c.args?.targetDir === null) && document.querySelector('.card')?.textContent?.includes('Migrated')`,
		'Index storage Reset default invokes migrate_storage(null)'
	);

	// E. Settings Panel — Index & Rules Tab (all controls)
	await evaluate(
		client,
		`Array.from(document.querySelectorAll('.tabs [role="tab"]')).find(b => b.textContent.includes('Index & Rules')).click()`
	);
	await waitFor(
		client,
		`document.querySelectorAll('.root-row').length === 8 && !!document.querySelector('.roots-filter-input')`,
		'Index & Rules shows 8 roots and filter input'
	);
	await setInputValue(client, '.roots-filter-input', 'opencode');
	await waitFor(
		client,
		`document.querySelectorAll('.root-row').length === 1 && document.querySelector('.roots-filter-count')?.textContent?.trim() === '1 / 8'`,
		'roots filter narrows list to 1 / 8'
	);
	await evaluate(client, `document.querySelector('.roots-filter-clear').click()`);
	await waitFor(
		client,
		`document.querySelectorAll('.root-row').length === 8`,
		'clearing roots filter restores all 8 roots'
	);

	// Bare drive-root guard (P2-11): choosing C:\ prompts confirm and cancels when declined; normal subfolder skips confirm.
	await evaluate(
		client,
		`(() => {
			window.__mockNextOpenPath = 'C:\\\\';
			window.__mockConfirmResult = false;
			document.querySelector('.folders-field button.mini-btn.primary').click();
		})()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.filter(c => c.command === 'plugin:dialog|message').length === 1 && !document.querySelector('[data-testid="folder-inspect-modal"]')`,
		'selecting bare drive root C:\\ triggers confirmDriveRootIfNeeded and aborts on cancel'
	);
	await evaluate(
		client,
		`(() => {
			window.__mockNextOpenPath = 'D:\\\\docs\\\\architecture';
			document.querySelector('.folders-field button.mini-btn.primary').click();
		})()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.filter(c => c.command === 'plugin:dialog|message').length === 1 && !!document.querySelector('[data-testid="folder-inspect-modal"]')`,
		'selecting normal subfolder D:\\docs\\architecture skips bare-root prompt and opens inspect modal'
	);
	await evaluate(
		client,
		`document.querySelector('[data-testid="folder-inspect-modal"] button.cancel-btn').click()`
	);
	await waitFor(
		client,
		`!document.querySelector('[data-testid="folder-inspect-modal"]')`,
		'cancelling inspect modal returns cleanly to Index & Rules'
	);

	// Per-root OCR toggle pill
	await evaluate(
		client,
		`Array.from(document.querySelector('.root-row').querySelectorAll('button.opt-pill')).find(b => b.textContent.trim() === 'OCR').click()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'set_indexed_root_options' && c.args?.ocrEnabled === false) && !document.querySelector('button.save').disabled`,
		'per-root OCR toggle invokes set_indexed_root_options'
	);
	await evaluate(
		client,
		`Array.from(document.querySelector('.root-row').querySelectorAll('button.opt-pill')).find(b => b.textContent.trim() === 'Subtitles').click()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'set_indexed_root_options' && c.args?.mediaTextEnabled === true && c.args?.ocrEnabled === null) && !document.querySelector('button.save').disabled`,
		'per-root subtitles toggle is off by default and turns on alone'
	);

	// Single-root Rebuild & Remove
	await evaluate(
		client,
		`Array.from(document.querySelector('.root-row').querySelectorAll('button')).find(b => b.textContent.trim() === 'Rebuild').click()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'rebuild_single_root') && !document.querySelector('button.save').disabled`,
		'single-root Rebuild invokes rebuild_single_root'
	);
	await evaluate(
		client,
		`Array.from(document.querySelector('.root-row').querySelectorAll('button')).find(b => b.textContent.trim() === 'Remove').click()`
	);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'remove_indexed_root') && document.querySelectorAll('.root-row').length === 7 && !document.querySelector('button.save').disabled`,
		'single-root Remove invokes remove_indexed_root and updates list'
	);

	// Rules form fields & toggles + Save + Save & rebuild
	await setInputValue(client, '#rp-exclude-dirs', 'node_modules\ntarget\ncache');
	await setInputValue(client, '#rp-exclude-exts', 'csv, log');
	await setInputValue(client, '#rp-extra-exts', 'rst, adoc, toml');
	await setInputValue(client, '#rp-max-file-mb', '15');
	await setInputValue(client, '#rp-max-text-file-mb', '2');
	await setInputValue(client, '#rp-save-every-min', '0');
	await setInputValue(client, '#rp-read-threads', '6');
	await clickFieldBtn('Skip cloud-only files', 'Off');
	await clickFieldBtn('Respect .gitignore rules', 'Off');
	await waitFor(client, `!document.querySelector('button.save').disabled`, 'Save button enabled');
	await evaluate(client, `document.querySelector('button.save').click()`);
	await waitFor(
		client,
		`(() => {
			const call = window.__screenshotCommands.filter(c => c.command === 'set_rules').at(-1);
			return call &&
				JSON.stringify(call.args?.excludeExts) === JSON.stringify(['csv', 'log']) &&
				JSON.stringify(call.args?.extraTextExts) === JSON.stringify(['rst', 'adoc', 'toml']) &&
				call.args?.maxFileMb === 15 &&
				call.args?.maxTextFileMb === 2 &&
				call.args?.saveEveryMin === 0 &&
				call.args?.readThreads === 6 &&
				call.args?.skipCloudPlaceholders === false &&
				call.args?.respectGitignore === false &&
				document.querySelector('.card')?.textContent?.includes('Saved.');
		})()`,
		'Save submits all Index & Rules fields and toggles accurately'
	);

	// Regression check: clearing numeric max plain-text size submits null without throwing .trim() TypeError
	await setInputValue(client, '#rp-max-text-file-mb', '');
	await waitFor(client, `!document.querySelector('button.save').disabled`, 'Save button re-enabled for null check');
	await evaluate(client, `document.querySelector('button.save').click()`);
	await waitFor(
		client,
		`(() => {
			const calls = window.__screenshotCommands.filter(c => c.command === 'set_rules');
			return calls.length >= 2 &&
				calls.at(-1)?.args?.maxTextFileMb === null &&
				document.querySelector('.card')?.textContent?.includes('Saved.');
		})()`,
		'clearing max plain-text size saves null cleanly'
	);

	await waitFor(client, `!document.querySelector('button.rebuild').disabled`, 'Save & rebuild button enabled');
	await evaluate(client, `document.querySelector('button.rebuild').click()`);
	await waitFor(
		client,
		`window.__screenshotCommands.some(c => c.command === 'rebuild_all_roots') && !document.querySelector('.scrim')`,
		'Save & rebuild invokes rebuild_all_roots and closes Settings'
	);

	// F. Zero runtime errors across all controls
	await waitFor(
		client,
		`window.__screenshotErrors.length === 0`,
		'zero browser runtime errors across full control matrix'
	);
});
