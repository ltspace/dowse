import { fileURLToPath } from 'node:url';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { extname, join, resolve, sep } from 'node:path';

const APP_WIDTH = 860;
const APP_HEIGHT = 560;
const SCALE = 3;
const appDir = resolve(import.meta.dirname, '..');
const buildDir = join(appDir, 'build');
const outputDir = resolve(appDir, '..', '..', 'docs', 'screenshots');

const chromeCandidates = [
	'/usr/bin/google-chrome',
	'/usr/bin/chromium',
	'/usr/bin/chromium-browser',
	'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
	'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
	'C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe'
];

const contentTypes = new Map([
	['.css', 'text/css; charset=utf-8'],
	['.html', 'text/html; charset=utf-8'],
	['.js', 'text/javascript; charset=utf-8'],
	['.json', 'application/json; charset=utf-8'],
	['.png', 'image/png'],
	['.svg', 'image/svg+xml; charset=utf-8'],
	['.woff2', 'font/woff2']
]);

async function firstExisting(paths) {
	for (const path of paths) {
		try {
			await stat(path);
			return path;
		} catch {
			// Try the next installed browser.
		}
	}
	throw new Error('Chrome or Microsoft Edge is required to capture README screenshots.');
}

function serveBuild() {
	const server = createServer(async (request, response) => {
		try {
			const url = new URL(request.url ?? '/', 'http://127.0.0.1');
			const relative = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
			const candidate = resolve(buildDir, relative);
			const root = `${resolve(buildDir)}${sep}`;
			const file = candidate.startsWith(root) ? candidate : join(buildDir, 'index.html');
			let body;
			try {
				body = await readFile(file);
			} catch {
				body = await readFile(join(buildDir, 'index.html'));
			}
			response.writeHead(200, {
				'Content-Type': contentTypes.get(extname(file)) ?? 'application/octet-stream',
				'Cache-Control': 'no-store'
			});
			response.end(body);
		} catch (error) {
			response.writeHead(500, { 'Content-Type': 'text/plain; charset=utf-8' });
			response.end(String(error));
		}
	});
	return new Promise((resolvePromise) => {
		server.listen(0, '127.0.0.1', () => {
			const address = server.address();
			if (!address || typeof address === 'string') throw new Error('Could not bind screenshot server.');
			resolvePromise({ server, port: address.port });
		});
	});
}

class CdpClient {
	constructor(url) {
		this.nextId = 1;
		this.pending = new Map();
		this.socket = new WebSocket(url);
		this.ready = new Promise((resolvePromise, reject) => {
			this.socket.addEventListener('open', resolvePromise, { once: true });
			this.socket.addEventListener('error', reject, { once: true });
		});
		this.socket.addEventListener('message', (event) => {
			const message = JSON.parse(String(event.data));
			if (!message.id) return;
			const handler = this.pending.get(message.id);
			if (!handler) return;
			this.pending.delete(message.id);
			if (message.error) handler.reject(new Error(message.error.message));
			else handler.resolve(message.result);
		});
	}

	async call(method, params = {}) {
		await this.ready;
		const id = this.nextId++;
		return new Promise((resolvePromise, reject) => {
			this.pending.set(id, { resolve: resolvePromise, reject });
			this.socket.send(JSON.stringify({ id, method, params }));
		});
	}

	close() {
		this.socket.close();
	}
}

async function waitForDebugger(port, child, getStderr = () => '', timeoutMs = 30_000) {
	const deadline = Date.now() + timeoutMs;
	while (Date.now() < deadline) {
		try {
			const response = await fetch(`http://127.0.0.1:${port}/json/list`);
			const pages = await response.json();
			const page =
				pages.find((entry) => entry.type === 'page' && entry.url === 'about:blank') ??
				pages.find((entry) => entry.type === 'page');
			if (page?.webSocketDebuggerUrl) return page.webSocketDebuggerUrl;
		} catch {
			// Browser startup is still in progress.
		}
		// On Windows, modern Chrome/Edge `chrome.exe --headless=new` spawns a detached
		// headless browser child process and the initial launcher shim exits with code 0.
		// Only fail fast on a non-zero exit code or fatal signal.
		if (
			child &&
			((child.exitCode !== null && child.exitCode !== 0) || child.signalCode !== null)
		) {
			const detail = getStderr().trim();
			throw new Error(
				`Browser exited before opening debugger (code=${child.exitCode}, signal=${child.signalCode})${detail ? `: ${detail}` : '.'}`
			);
		}
		await new Promise((resolvePromise) => setTimeout(resolvePromise, 100));
	}
	const detail = getStderr().trim();
	throw new Error(
		`Timed out waiting for the browser debugger after ${timeoutMs}ms${detail ? `: ${detail}` : '.'}`
	);
}

export function installMockRuntime(lang, mode, theme = 'light') {
	localStorage.clear();
	localStorage.setItem('dowse.lang-override', lang);
	localStorage.setItem('dowse.theme', theme);
	if (mode === 'gif') {
		localStorage.setItem(
			'dowse:search-history',
			JSON.stringify(
				lang === 'zh'
					? ['MCP 鉴权', 'PRUNE_PROTECT', 'session.compacted']
					: ['mcp oauth', 'PRUNE_PROTECT', 'session.compacted']
			)
		);
	}
	window.__screenshotErrors = [];
	window.__screenshotCommands = [];
	const originalConsoleError = console.error;
	console.error = (...args) => {
		window.__screenshotErrors.push(args.map(String).join(' '));
		originalConsoleError(...args);
	};
	const callbacks = new Map();
	let nextCallbackId = 1;
	let nextListenerId = 1;
	let mockMaximized = false;
	let mockUiScale = 1.0;
	let mockSearchHistory = [];
	try {
		const savedHistory = JSON.parse(localStorage.getItem('dowse:search-history') ?? '[]');
		if (Array.isArray(savedHistory)) mockSearchHistory = savedHistory;
	} catch {
		mockSearchHistory = [];
	}
	let mockRules = {
		exclude_dirs: ['node_modules', 'target', 'dist'],
		exclude_exts: [],
		extra_text_exts: ['rst', 'adoc'],
		max_file_mb: 20,
		max_text_file_mb: null,
		skip_cloud_placeholders: true,
		respect_gitignore: true,
		save_every_min: 5,
		read_threads: 0
	};
	const mockStorageInfo = {
		storage_dir: 'D:\\dev\\dowse-index',
		default_storage_dir: 'C:\\Users\\dev\\AppData\\Local\\dowse\\data',
		is_custom: true,
		is_available: true,
		total_bytes: 403_280_000,
		index_bytes: 386_500_000,
		ocr_queue_bytes: 16_780_000,
		available_disk_bytes: 442_918_502_400
	};
	let mockEditorSelected = 'auto';
	let mockCustomEditorPath = null;
	const mockDetectedEditors = [
		{ id: 'vscode', name: 'VS Code', binary: 'C:\\\\Programs\\\\Microsoft VS Code\\\\Code.exe' },
		{
			id: 'antigravity-ide',
			name: 'Antigravity IDE',
			binary: 'C:\\\\Programs\\\\Antigravity IDE\\\\Antigravity IDE.exe'
		}
	];
	const resolveMockEditorSettings = () => {
		const active =
			mockEditorSelected === 'system'
				? null
				: mockEditorSelected === 'auto'
					? mockDetectedEditors[0]
					: mockDetectedEditors.find((ed) => ed.id === mockEditorSelected) ?? null;
		return {
			selected: mockEditorSelected,
			custom_path: mockCustomEditorPath,
			active_name: active?.name ?? null,
			selected_missing: false,
			detected: mockDetectedEditors
		};
	};
	const zh = lang === 'zh';
	const terms = zh ? ['opencode', '压缩'] : ['compaction'];
	const highlight = (text, queryTerms = terms) => {
		const escaped = queryTerms
			.filter(Boolean)
			.map((item) => item.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
		if (escaped.length === 0) return [{ text, highlighted: false }];
		const pattern = new RegExp(`(${escaped.join('|')})`, 'gi');
		const parts = [];
		let lastIndex = 0;
		for (const match of text.matchAll(pattern)) {
			const index = match.index ?? 0;
			if (index > lastIndex) {
				parts.push({ text: text.slice(lastIndex, index), highlighted: false });
			}
			parts.push({ text: match[0], highlighted: true });
			lastIndex = index + match[0].length;
		}
		if (lastIndex < text.length) {
			parts.push({ text: text.slice(lastIndex), highlighted: false });
		}
		return parts.length > 0 ? parts : [{ text, highlighted: false }];
	};

	const heroEntries = zh
		? [
				{
					dir: 'D:\\code\\opencode\\docs\\architecture',
					name: '上下文压缩设计.md',
					snippet: '# OpenCode 上下文压缩管线 · 窗口溢出检测、工具输出裁剪与摘要续跑机制'
				},
				{
					dir: 'D:\\code\\opencode\\packages\\opencode\\src\\session',
					name: 'overflow.ts',
					snippet: '// OpenCode 窗口溢出判定：扣除 20k 压缩缓冲后触发自动上下文压缩'
				},
				{
					dir: 'D:\\code\\opencode\\docs\\architecture',
					name: 'opencode-compaction-flow.png',
					snippet: 'OpenCode 会话循环 · 上下文压缩触发 · 已裁剪 42.8k 工具输出 token'
				},
				{
					dir: 'D:\\code\\opencode\\packages\\opencode\\src\\session',
					name: 'compaction.ts',
					snippet: 'export const PRUNE_PROTECT = 40_000 // OpenCode 压缩时保留最近工具调用现场'
				},
				{
					dir: 'D:\\code\\opencode\\docs\\reviews',
					name: '长会话稳定性评审.pdf',
					snippet: 'OpenCode 200k 上下文实测：启用分级压缩后，长任务 token 成本下降 61%。'
				},
				{
					dir: 'D:\\code\\opencode\\packages\\opencode\\src\\session',
					name: 'processor.ts',
					snippet: '// OpenCode 流式处理器在检测到压缩标记后切换至摘要回合'
				}
			]
		: [
				{
					dir: 'D:\\code\\opencode\\packages\\opencode\\src\\session',
					name: 'overflow.ts',
					snippet: 'const COMPACTION_BUFFER = 20_000 · if (input.cfg.compaction?.auto === false) return false'
				},
				{
					dir: 'D:\\code\\opencode\\packages\\opencode\\src\\session',
					name: 'compaction.ts',
					snippet: 'const log = Log.create({ service: "session.compaction" }) · PRUNE_PROTECT = 40_000'
				},
				{
					dir: 'D:\\code\\opencode\\docs\\architecture',
					name: 'opencode-compaction-flow.png',
					snippet: 'Context overflow → prune 42.8k tokens → session.compaction ready'
				},
				{
					dir: 'D:\\code\\opencode\\packages\\opencode\\src\\session',
					name: 'processor.ts',
					snippet: 'if (SessionCompaction.isOverflow({ cfg, tokens, model })) return "compact"'
				},
				{
					dir: 'D:\\code\\opencode\\docs\\rfcs',
					name: 'compaction-spec.md',
					snippet: '## Auto-compaction budget & protected tool outputs across 200k-token agent loops'
				},
				{
					dir: 'D:\\code\\opencode\\docs\\benchmarks',
					name: 'runtime-eval-2026.pdf',
					snippet: 'Table 4 · Context compaction cuts long-session token spend by 61% without recall loss.'
				}
			];

	const imageSvg = `<svg xmlns="http://www.w3.org/2000/svg" width="960" height="480" viewBox="0 0 960 480">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0d1117"/>
      <stop offset="100%" stop-color="#111926"/>
    </linearGradient>
    <linearGradient id="accent" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#38bdf8"/>
      <stop offset="100%" stop-color="#818cf8"/>
    </linearGradient>
  </defs>
  <rect width="960" height="480" rx="20" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="478" rx="19" fill="none" stroke="#243041" stroke-width="2"/>
  <path d="M 1 20 Q 1 1 20 1 L 940 1 Q 959 1 959 20 L 959 58 L 1 58 Z" fill="#161d29"/>
  <line x1="1" y1="58" x2="959" y2="58" stroke="#243041" stroke-width="1.5"/>
  <circle cx="30" cy="30" r="6.5" fill="#f87171" opacity="0.85"/>
  <circle cx="52" cy="30" r="6.5" fill="#fbbf24" opacity="0.85"/>
  <circle cx="74" cy="30" r="6.5" fill="#34d399" opacity="0.85"/>
  <text x="104" y="35" font-family="Cascadia Code, Consolas, monospace" font-size="17" font-weight="600" fill="#e6edf3">opencode · packages/opencode/src/session/compaction.ts</text>
  <rect x="774" y="16" width="156" height="28" rx="14" fill="#132a3e" stroke="#2a597a"/>
  <text x="852" y="35" text-anchor="middle" font-family="Cascadia Code, Consolas, monospace" font-size="14" font-weight="600" fill="#38bdf8">MCP · dowse</text>

  <text x="38" y="96" font-family="Segoe UI, sans-serif" font-size="15" font-weight="600" letter-spacing="0.06em" fill="#7d8da1">${zh ? 'OPENCODE 会话上下文压缩管线' : 'OPENCODE SESSION COMPACTION PIPELINE'}</text>

  <g>
    <rect x="38" y="116" width="262" height="148" rx="14" fill="#161f2e" stroke="#29384d" stroke-width="1.5"/>
    <text x="60" y="148" font-family="Cascadia Code, Consolas, monospace" font-size="14" fill="#38bdf8">01 · isOverflow()</text>
    <text x="60" y="188" font-family="Cascadia Code, Consolas, monospace" font-size="30" font-weight="700" fill="#f0f6fc">184.2k</text>
    <text x="180" y="188" font-family="Cascadia Code, Consolas, monospace" font-size="16" fill="#7d8da1">/ 200k</text>
    <text x="60" y="220" font-family="Segoe UI, sans-serif" font-size="15" fill="#9fb0c4">${zh ? '预留 20k 缓冲触发压缩' : '20k buffer threshold hit'}</text>
    <rect x="60" y="236" width="218" height="8" rx="4" fill="#243041"/>
    <rect x="60" y="236" width="198" height="8" rx="4" fill="url(#accent)"/>
  </g>

  <path d="M 310 190 L 340 190" stroke="#38bdf8" stroke-width="2.5" stroke-linecap="round"/>
  <polygon points="338,183 349,190 338,197" fill="#38bdf8"/>

  <g>
    <rect x="350" y="116" width="262" height="148" rx="14" fill="#161f2e" stroke="#29384d" stroke-width="1.5"/>
    <text x="372" y="148" font-family="Cascadia Code, Consolas, monospace" font-size="14" fill="#a78bfa">02 · prune()</text>
    <text x="372" y="188" font-family="Cascadia Code, Consolas, monospace" font-size="30" font-weight="700" fill="#f0f6fc">-42.8k</text>
    <text x="498" y="188" font-family="Cascadia Code, Consolas, monospace" font-size="16" fill="#7d8da1">tokens</text>
    <text x="372" y="220" font-family="Segoe UI, sans-serif" font-size="15" fill="#9fb0c4">${zh ? '裁剪旧工具输出 · 保护 40k' : 'Prune tool outputs · keep 40k'}</text>
    <rect x="372" y="236" width="218" height="8" rx="4" fill="#243041"/>
    <rect x="372" y="236" width="132" height="8" rx="4" fill="#a78bfa"/>
  </g>

  <path d="M 622 190 L 652 190" stroke="#818cf8" stroke-width="2.5" stroke-linecap="round"/>
  <polygon points="650,183 661,190 650,197" fill="#818cf8"/>

  <g>
    <rect x="662" y="116" width="260" height="148" rx="14" fill="#14242b" stroke="#245360" stroke-width="1.5"/>
    <text x="684" y="148" font-family="Cascadia Code, Consolas, monospace" font-size="14" fill="#34d399">03 · session.compacted</text>
    <text x="684" y="188" font-family="Cascadia Code, Consolas, monospace" font-size="30" font-weight="700" fill="#f0f6fc">61.4k</text>
    <text x="794" y="188" font-family="Cascadia Code, Consolas, monospace" font-size="16" fill="#34d399">-67%</text>
    <text x="684" y="220" font-family="Segoe UI, sans-serif" font-size="15" fill="#9fb0c4">${zh ? '生成结构化摘要并续跑' : 'Summary emitted · loop resumed'}</text>
    <rect x="684" y="236" width="216" height="8" rx="4" fill="#1e363f"/>
    <rect x="684" y="236" width="68" height="8" rx="4" fill="#34d399"/>
  </g>

  <rect x="38" y="294" width="884" height="150" rx="14" fill="#090d14" stroke="#222d3d" stroke-width="1.5"/>
  <text x="62" y="330" font-family="Cascadia Code, Consolas, monospace" font-size="16" fill="#38bdf8">$ opencode</text>
  <text x="172" y="330" font-family="Cascadia Code, Consolas, monospace" font-size="16" fill="#e6edf3">${zh ? 'run "检查会话上下文压缩与 MCP 检索"' : 'run "audit session compaction &amp; mcp search"'}</text>
  <text x="62" y="366" font-family="Cascadia Code, Consolas, monospace" font-size="15" fill="#34d399">[session.compaction]</text>
  <text x="256" y="366" font-family="Cascadia Code, Consolas, monospace" font-size="15" fill="#b8c7d9">${zh ? '已裁剪 42,840 工具输出 token · 184.2k → 61.4k' : 'pruned 42,840 tool tokens · context 184.2k → 61.4k'}</text>
  <text x="62" y="400" font-family="Cascadia Code, Consolas, monospace" font-size="15" fill="#a78bfa">[mcp.dowse]</text>
  <text x="176" y="400" font-family="Cascadia Code, Consolas, monospace" font-size="15" fill="#b8c7d9">${zh ? '12ms 命中 86 条 · 恢复第 19 轮 Agent 循环' : '142 matches in 14ms · resuming agent turn #19'}</text>
  <text x="62" y="428" font-family="Cascadia Code, Consolas, monospace" font-size="13" fill="#64748b">anthropic/claude-sonnet-4 · repo: D:\\code\\opencode · index: local</text>
</svg>`;
	const imageData = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(imageSvg)}`;

	const entries =
		mode === 'ocr'
			? [
					heroEntries[2],
					heroEntries[0],
					heroEntries[1],
					heroEntries[3],
					heroEntries[4],
					heroEntries[5]
				]
			: heroEntries;

	const queryTokensOf = (rawQuery) => {
		const parts = String(rawQuery ?? '')
			.trim()
			.split(/[\s,，]+/)
			.filter(Boolean);
		return parts.length > 0 ? parts : terms;
	};
	let lastQueryTokens = terms;

	function makeHit(index, activeTerms = terms) {
		const entry = entries[index % entries.length];
		const extension = entry.name.split('.').pop();
		const name =
			index < entries.length
				? entry.name
				: entry.name.replace(`.${extension}`, `-${String(index + 1).padStart(2, '0')}.${extension}`);
		const path = `${entry.dir}\\${name}`;
		return {
			path,
			display_path: path,
			name,
			name_segments: highlight(name, activeTerms),
			snippet_segments: highlight(entry.snippet, activeTerms),
			score: 14.5 - index * 0.08
		};
	}

	function previewTextFor(path) {
		const lower = String(path ?? '').toLowerCase();
		if (lower.endsWith('.png')) {
			return zh
				? 'opencode · session/compaction.ts · 溢出检测 184.2k/200k → 工具输出裁剪 -42.8k tokens → 上下文压缩完成。[session.compaction] 已裁剪 42,840 工具输出 token · mcp.dowse 12ms 命中 86 条。'
				: 'opencode · session/compaction.ts · isOverflow() 184.2k/200k → prune() -42.8k tokens → session.compacted 61.4k (-67%). [session.compaction] pruned 42,840 tool tokens · mcp.dowse 142 matches in 14ms.';
		}
		if (lower.endsWith('compaction.ts')) {
			return (
				'const log = Log.create({\n' +
				'  service: "session.compaction",\n' +
				'})\n\n' +
				'export const Event = {\n' +
				'  Compacted: BusEvent.define(\n' +
				'    "session.compacted",\n' +
				'    Schema.Struct({ sessionID: SessionID }),\n' +
				'  ),\n' +
				'}\n\n' +
				'export const PRUNE_MINIMUM = 20_000\n' +
				'export const PRUNE_PROTECT = 40_000\n' +
				'const PRUNE_PROTECTED_TOOLS = ["skill"]'
			);
		}
		if (lower.endsWith('overflow.ts')) {
			return (
				'const COMPACTION_BUFFER = 20_000\n\n' +
				'export function usable(\n' +
				'  cfg: Config.Info,\n' +
				'  model: Provider.Model,\n' +
				') {\n' +
				'  const ctx = model.limit.context\n' +
				'  if (ctx === 0) return 0\n' +
				'  const maxOut = maxOutputTokens(model)\n' +
				'  const reserved =\n' +
				'    cfg.compaction?.reserved ??\n' +
				'    Math.min(COMPACTION_BUFFER, maxOut)\n' +
				'  return Math.max(0, ctx - reserved)\n' +
				'}\n\n' +
				'export function isOverflow(input: Input) {\n' +
				'  if (input.cfg.compaction?.auto === false)\n' +
				'    return false\n' +
				'  return input.tokens >= usable(input)\n' +
				'}'
			);
		}
		if (zh) {
			return 'OpenCode 长会话上下文压缩管线\n\n当累计 token 触及 usable(model) 上限（默认预留 20,000 COMPACTION_BUFFER）时，SessionCompaction 先裁剪超出 PRUNE_PROTECT (40,000) 的历史工具输出，再生成结构化摘要（Goal / Constraints / Progress / Relevant Files），并发出 session.compacted 事件续跑循环。';
		}
		return 'Auto-compaction budget & protected tool outputs across 200k-token OpenCode agent loops.';
	}

	window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
		unregisterListener(_event, id) {
			callbacks.delete(id);
		}
	};
	window.__TAURI_INTERNALS__ = {
		metadata: {
			currentWindow: { label: 'main' },
			currentWebview: { windowLabel: 'main', label: 'main' }
		},
		transformCallback(callback, once = false) {
			const id = nextCallbackId++;
			callbacks.set(id, (data) => {
				if (once) callbacks.delete(id);
				return callback?.(data);
			});
			return id;
		},
		unregisterCallback(id) {
			callbacks.delete(id);
		},
		runCallback(id, data) {
			callbacks.get(id)?.(data);
		},
		convertFileSrc() {
			return imageData;
		},
		async invoke(command, args = {}) {
			window.__screenshotCommands.push({ command, args });
			switch (command) {
				case 'plugin:event|listen':
					return nextListenerId++;
				case 'plugin:event|unlisten':
				case 'report_shown_perf':
				case 'report_search_perf':
				case 'set_pinned':
					return null;
				case 'index_status':
					return { has_index: true, num_docs: 18420, roots: ['D:\\code\\opencode'] };
				case 'indexing_status':
					return { phase: 'idle', text_processed: 0, text_current_file: '', ocr_processed: 0, ocr_total: 0 };
				case 'get_hotkey':
					return 'Alt+Backquote';
				case 'get_config':
					return {
						hotkey: 'Alt+Backquote',
						autostart_enabled: true,
						lang,
						theme,
						ui_scale: mockUiScale,
						pinned: false,
						window_position: null
					};
				case 'list_indexed_roots':
					return [
						{
							path: 'D:\\code\\opencode',
							display_path: 'D:\\code\\opencode',
							doc_count: 18420,
							respect_gitignore: true,
							ocr_enabled: true
						}
					];
				case 'set_indexed_root_options':
					return {
						path: String(args.dir ?? 'D:\\code\\opencode'),
						display_path: String(args.dir ?? 'D:\\code\\opencode'),
						doc_count: 18420,
						respect_gitignore:
							args.respectGitignore === null || args.respectGitignore === undefined
								? true
								: Boolean(args.respectGitignore),
						ocr_enabled:
							args.ocrEnabled === null || args.ocrEnabled === undefined
								? true
								: Boolean(args.ocrEnabled)
					};
				case 'inspect_folder': {
					const ocrOn =
						args.ocrEnabled === null || args.ocrEnabled === undefined
							? true
							: Boolean(args.ocrEnabled);
					const gitignoreOn =
						args.respectGitignore === null || args.respectGitignore === undefined
							? true
							: Boolean(args.respectGitignore);
					const imgCount = ocrOn ? 32 : 0;
					return {
						path: String(args.dir ?? 'C:\\Users\\dev\\Desktop'),
						drive_kind: 'fixed',
						effective_respect_gitignore: gitignoreOn,
						effective_ocr_enabled: ocrOn,
						text_files: 320,
						head_only_text_files: 0,
						doc_files: 12,
						image_files: imgCount,
						media_files: 0,
						total_indexable_files: 332 + imgCount,
						total_source_bytes: 28_500_000,
						skipped_total: 14,
						skipped_secret: 0,
						skipped_oversize: 0,
						skipped_ocr_disabled: ocrOn ? 0 : 32,
						estimated_index_bytes: 68_400_000,
						estimated_text_seconds: 2,
						estimated_ocr_seconds: ocrOn ? 3 : 0,
						scan_ms: 140,
						top_dirs_by_files: [{ name: 'notes', files: 180, images: 4, bytes: 12_000_000 }],
						top_dirs_by_images: ocrOn
							? [{ name: 'screenshots', files: 28, images: 28, bytes: 14_000_000 }]
							: [],
						already_indexed: false,
						nesting_conflict: null,
						advisories: [],
						storage: { ...mockStorageInfo }
					};
				}
				case 'get_recommended_dirs':
					return [
						{ kind: 'desktop', path: 'C:\\Users\\dev\\Desktop' },
						{ kind: 'documents', path: 'C:\\Users\\dev\\Documents' },
						{ kind: 'downloads', path: 'C:\\Users\\dev\\Downloads' }
					];
				case 'get_mcp_info':
					return {
						version: '1.6.0',
						binary_path: 'C:\\Users\\dev\\AppData\\Local\\Programs\\dowse\\dowse.exe',
						claude_code_command:
							'claude mcp add --transport stdio dowse -- "C:\\Users\\dev\\AppData\\Local\\Programs\\dowse\\dowse.exe" mcp',
						mcp_json:
							'{\n  "mcpServers": {\n    "dowse": {\n      "command": "C:\\\\Users\\\\dev\\\\AppData\\\\Local\\\\Programs\\\\dowse\\\\dowse.exe",\n      "args": [\n        "mcp"\n      ]\n    }\n  }\n}',
						codex_toml:
							'[mcp_servers.dowse]\ncommand = "C:\\\\Users\\\\dev\\\\AppData\\\\Local\\\\Programs\\\\dowse\\\\dowse.exe"\nargs = ["mcp"]'
					};
				case 'rebuild_all_roots':
				case 'rebuild_single_root':
				case 'add_root':
				case 'rebuild_index':
					return { indexed: 18420, skipped: 12, seconds: 1.4, ocr_pending: 0, skipped_oversize: 0 };
				case 'remove_indexed_root':
					return { removed: 420 };
				case 'reset_window_position':
				case 'open_external_url':
				case 'plugin:clipboard-manager|write_text':
					return null;
				case 'set_theme':
					return null;
				case 'set_ui_scale': {
					const raw = Number(args.scale);
					mockUiScale =
						Number.isFinite(raw) && raw > 0
							? Math.round(Math.min(1.5, Math.max(0.8, raw)) * 100) / 100
							: 1.0;
					return mockUiScale;
				}
				case 'get_search_history':
					return [...mockSearchHistory];
				case 'set_search_history':
					mockSearchHistory = Array.isArray(args.entries) ? [...args.entries] : [];
					return [...mockSearchHistory];
				case 'get_storage_info':
					return { ...mockStorageInfo };
				case 'migrate_storage':
					mockStorageInfo.is_custom = args.targetDir !== null && args.targetDir !== undefined;
					mockStorageInfo.storage_dir = mockStorageInfo.is_custom
						? String(args.targetDir)
						: mockStorageInfo.default_storage_dir;
					return {
						info: { ...mockStorageInfo },
						copied_bytes: 403_280_000,
						had_existing_index: true,
						cleanup_warning: null
					};
				case 'open_storage_dir':
				case 'save_window_size':
					return null;
				case 'is_maximized':
					return mockMaximized;
				case 'toggle_maximize':
					mockMaximized = !mockMaximized;
					return mockMaximized;
				case 'get_rules':
					return { ...mockRules };
				case 'set_rules':
					mockRules = {
						exclude_dirs: Array.isArray(args.excludeDirs) ? [...args.excludeDirs] : [],
						exclude_exts: Array.isArray(args.excludeExts) ? [...args.excludeExts] : [],
						extra_text_exts: Array.isArray(args.extraTextExts) ? [...args.extraTextExts] : [],
						max_file_mb: Number(args.maxFileMb ?? 20),
						max_text_file_mb:
							args.maxTextFileMb === null || args.maxTextFileMb === undefined
								? null
								: Number(args.maxTextFileMb),
						skip_cloud_placeholders: Boolean(args.skipCloudPlaceholders ?? true),
						respect_gitignore: Boolean(args.respectGitignore ?? true),
						save_every_min: Number(args.saveEveryMin ?? 5),
						read_threads: Number(args.readThreads ?? 0)
					};
					return { ...mockRules };
				case 'file_icon':
					return null;
				case 'detect_line_editor':
					return resolveMockEditorSettings().active_name;
				case 'get_line_editor_settings':
					return resolveMockEditorSettings();
				case 'set_line_editor':
					mockEditorSelected = String(args.editor ?? 'auto');
					if (args.customPath) mockCustomEditorPath = String(args.customPath);
					return resolveMockEditorSettings();
				case 'open_file_at_line':
					return null;
				case 'search': {
					await new Promise((resolvePromise) => setTimeout(resolvePromise, 14));
					const offset = Number(args.offset ?? 0);
					const limit = Number(args.limit ?? 50);
					const rawQuery = String(args.query ?? '').trim();
					lastQueryTokens = mode === 'gif' ? queryTokensOf(rawQuery) : terms;
					const baseTotal = zh ? 86 : 142;
					const total =
						mode === 'gif' && rawQuery.length > 0 && rawQuery.length < (zh ? 11 : 10)
							? Math.min(640, baseTotal + ((zh ? 11 : 10) - rawQuery.length) * 48)
							: baseTotal;
					const hits = Array.from({ length: Math.min(limit, total - offset) }, (_, item) =>
						makeHit(offset + item, lastQueryTokens)
					);
					return { hits, total };
				}
				case 'preview': {
					const segs = highlight(previewTextFor(args.path), lastQueryTokens);
					const lowerPath = String(args.path ?? '').toLowerCase();
					const isImg = lowerPath.endsWith('.png');
					const isPdf = lowerPath.endsWith('.pdf');
					const win0 = {
						segments: segs,
						line: isImg || isPdf ? null : lowerPath.endsWith('.ts') ? 14 : 1,
						page: isPdf ? 4 : null
					};
					const windows = lowerPath.endsWith('compaction.ts')
						? [
								win0,
								{
									segments: highlight(
										'export async function runCompaction(sessionID: SessionID) {\n  const budget = PRUNE_PROTECT\n  return SessionCompaction.summarize(sessionID, budget)\n}',
										lastQueryTokens
									),
									line: 86,
									page: null
								}
							]
						: [win0];
					return {
						segments: segs,
						windows,
						match_count: windows.length
					};
				}
				default:
					return null;
			}
		}
	};
}

export async function evaluate(client, expression) {
	const result = await client.call('Runtime.evaluate', {
		expression,
		awaitPromise: true,
		returnByValue: true
	});
	if (result.exceptionDetails) throw new Error(result.exceptionDetails.text);
	return result.result?.value;
}

async function capture(client, baseUrl, { file, lang, mode, theme = 'light' }) {
	await client.call('Page.navigate', { url: 'about:blank' });
	const preload = await client.call('Page.addScriptToEvaluateOnNewDocument', {
		source: `(${installMockRuntime.toString()})(${JSON.stringify(lang)}, ${JSON.stringify(mode)}, ${JSON.stringify(theme)});`
	});
	await client.call('Page.navigate', { url: baseUrl });
	const rendered = await evaluate(
		client,
		`new Promise(async (resolve) => {
			while (!document.querySelector('.search-input')) await new Promise((r) => setTimeout(r, 25));
			await document.fonts.ready;
			const input = document.querySelector('.search-input');
			if (${JSON.stringify(mode)} === 'settings') {
				input.dispatchEvent(new KeyboardEvent('keydown', { key: ',', code: 'Comma', ctrlKey: true, bubbles: true }));
			} else {
				input.value = ${JSON.stringify(lang === 'zh' ? 'opencode 压缩' : 'compaction')};
				input.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }));
			}
			await new Promise((r) => setTimeout(r, 700));
			if (${JSON.stringify(mode)} === 'ocr') {
				const details = document.querySelector('.ocr-details');
				if (details) details.open = true;
				await new Promise((r) => setTimeout(r, 150));
			}
			window.scrollTo(0, 0);
			resolve({ hasResult: Boolean(document.querySelector('.row')), errors: window.__screenshotErrors ?? [], commands: window.__screenshotCommands ?? [] });
		})`
	);
	if (mode !== 'settings' && !rendered.hasResult) {
		throw new Error(`Screenshot ${file} rendered no search results: ${rendered.errors.join(' | ')}; commands=${JSON.stringify(rendered.commands)}`);
	}
	const screenshot = await client.call('Page.captureScreenshot', {
		format: 'png',
		fromSurface: true,
		captureBeyondViewport: false
	});
	await writeFile(join(outputDir, file), Buffer.from(screenshot.data, 'base64'));
	await client.call('Page.removeScriptToEvaluateOnNewDocument', { identifier: preload.identifier });
}

async function removeTemporaryProfile(profileDir) {
	for (let attempt = 0; attempt < 30; attempt += 1) {
		try {
			await rm(profileDir, { recursive: true, force: true });
			return;
		} catch (error) {
			if (!['EBUSY', 'EPERM', 'ENOTEMPTY'].includes(error?.code)) throw error;
			await new Promise((resolvePromise) => setTimeout(resolvePromise, 100));
		}
	}
	throw new Error(`Could not remove temporary browser profile: ${profileDir}`);
}

async function shutdownBrowserSession(debugPort, client, child) {
	let closedViaCdp = false;
	if (client) {
		try {
			await Promise.race([
				client.call('Browser.close'),
				new Promise((resolvePromise) => setTimeout(resolvePromise, 1500))
			]);
			closedViaCdp = true;
		} catch {
			// Fall back to /json/version browser WebSocket below.
		}
		try {
			client.close();
		} catch {
			// Ignore WebSocket close races.
		}
	}
	if (!closedViaCdp && debugPort) {
		try {
			const ver = await (await fetch(`http://127.0.0.1:${debugPort}/json/version`)).json();
			if (ver?.webSocketDebuggerUrl) {
				const ws = new WebSocket(ver.webSocketDebuggerUrl);
				await Promise.race([
					new Promise((res, rej) => {
						ws.addEventListener('open', () => {
							ws.send(JSON.stringify({ id: 1, method: 'Browser.close' }));
							setTimeout(res, 250);
						});
						ws.addEventListener('error', rej);
					}),
					new Promise((resolvePromise) => setTimeout(resolvePromise, 1500))
				]);
				ws.close();
			}
		} catch {
			// Browser already exited.
		}
	}
	if (child && child.exitCode === null && child.signalCode === null) {
		child.kill();
		await Promise.race([
			once(child, 'exit'),
			new Promise((resolvePromise) => setTimeout(resolvePromise, 3000))
		]);
	}
	// Wait briefly for the headless browser process to release profile lock files on Windows.
	if (debugPort) {
		for (let i = 0; i < 20; i += 1) {
			try {
				await fetch(`http://127.0.0.1:${debugPort}/json/version`);
				await new Promise((resolvePromise) => setTimeout(resolvePromise, 100));
			} catch {
				break;
			}
		}
	}
}

async function launchBrowserSession(browser) {
	const profileDir = await mkdtemp(join(tmpdir(), 'dowse-screenshots-'));
	const debugServer = createServer();
	await new Promise((resolvePromise) => debugServer.listen(0, '127.0.0.1', resolvePromise));
	const debugAddress = debugServer.address();
	if (!debugAddress || typeof debugAddress === 'string') {
		await removeTemporaryProfile(profileDir);
		throw new Error('Could not reserve debugger port.');
	}
	const debugPort = debugAddress.port;
	await new Promise((resolvePromise) => debugServer.close(resolvePromise));
	const chromeArgs = [
		'--headless=new',
		`--remote-debugging-port=${debugPort}`,
		`--user-data-dir=${profileDir}`,
		`--window-size=${APP_WIDTH},${APP_HEIGHT}`,
		'--hide-scrollbars',
		'--disable-extensions',
		'--disable-sync',
		'--no-first-run'
	];
	if (process.platform === 'linux') {
		chromeArgs.push('--no-sandbox', '--disable-setuid-sandbox', '--disable-dev-shm-usage', '--disable-gpu');
	}
	chromeArgs.push('about:blank');
	const child = spawn(browser, chromeArgs, { stdio: ['ignore', 'ignore', 'pipe'], windowsHide: true });
	let stderrBuf = '';
	child.stderr?.on('data', (chunk) => {
		if (stderrBuf.length < 4096) stderrBuf += String(chunk);
	});

	let client;
	try {
		const debuggerUrl = await waitForDebugger(debugPort, child, () => stderrBuf);
		client = new CdpClient(debuggerUrl);
		await client.call('Page.enable');
		await client.call('Runtime.enable');
		await client.call('Emulation.setDeviceMetricsOverride', {
			width: APP_WIDTH,
			height: APP_HEIGHT,
			deviceScaleFactor: SCALE,
			mobile: false,
			screenWidth: APP_WIDTH,
			screenHeight: APP_HEIGHT
		});
		await client.call('Emulation.setDefaultBackgroundColorOverride', {
			color: { r: 0, g: 0, b: 0, a: 0 }
		});
		return { child, client, profileDir, debugPort };
	} catch (error) {
		await shutdownBrowserSession(debugPort, client, child);
		if (profileDir.startsWith(join(tmpdir(), 'dowse-screenshots-'))) {
			await removeTemporaryProfile(profileDir).catch(() => {});
		}
		throw error;
	}
}

export async function withBrowser(run) {
	await stat(join(buildDir, 'index.html')).catch(() => {
		throw new Error('Run `npm run build` before capturing README screenshots.');
	});
	const browser = await firstExisting(chromeCandidates);
	const { server, port: appPort } = await serveBuild();
	let session;
	try {
		try {
			session = await launchBrowserSession(browser);
		} catch (firstError) {
			console.warn('Retrying headless browser launch after startup failure:', firstError?.message ?? firstError);
			session = await launchBrowserSession(browser);
		}
		const baseUrl = `http://127.0.0.1:${appPort}/`;
		await run(session.client, baseUrl);
	} finally {
		await shutdownBrowserSession(session?.debugPort, session?.client, session?.child);
		await new Promise((resolvePromise) => server.close(resolvePromise));
		if (session?.profileDir?.startsWith(join(tmpdir(), 'dowse-screenshots-'))) {
			await removeTemporaryProfile(session.profileDir);
		}
	}
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	await withBrowser(async (client, baseUrl) => {
		for (const target of [
			{ file: 'hero.png', lang: 'en', mode: 'hero', theme: 'dark' },
			{ file: 'hero.zh-CN.png', lang: 'zh', mode: 'hero', theme: 'dark' },
			{ file: 'settings.png', lang: 'en', mode: 'settings', theme: 'dark' },
			{ file: 'settings.zh-CN.png', lang: 'zh', mode: 'settings', theme: 'dark' },
			{ file: 'ocr-preview.png', lang: 'en', mode: 'ocr', theme: 'light' },
			{ file: 'ocr-preview.zh-CN.png', lang: 'zh', mode: 'ocr', theme: 'light' }
		]) {
			await capture(client, baseUrl, target);
		}
	});
}
