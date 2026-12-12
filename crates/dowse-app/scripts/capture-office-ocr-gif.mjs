import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { evaluate, withBrowser } from './capture-readme-screenshots.mjs';

const GIF_WIDTH = 860;
const GIF_HEIGHT = 560;
const GIF_SCALE = 2;
const appDir = resolve(import.meta.dirname, '..');
const outputDir = resolve(appDir, '..', '..', 'docs', 'screenshots');
const qaDir = 'C:\\Users\\lut\\.gemini\\antigravity\\brain\\740e175d-8f79-4e2b-841b-28e15b4669b3\\scratch\\gif-qa';

const ENCODE_SCRIPT = `
import json, sys
from PIL import Image

spec_path, out_path = sys.argv[1], sys.argv[2]
with open(spec_path, 'r', encoding='utf-8') as f:
    frames_spec = json.load(f)

rgb_frames = [Image.open(item['path']).convert('RGB') for item in frames_spec]
durations = [int(item['duration']) for item in frames_spec]

sample_indices = sorted(set([
    0,
    len(rgb_frames) // 2,
    max(0, len(rgb_frames) - 4),
    max(0, len(rgb_frames) - 3),
    max(0, len(rgb_frames) - 2),
    len(rgb_frames) - 1,
]))
sample_imgs = [rgb_frames[i] for i in sample_indices if 0 <= i < len(rgb_frames)]
w, h = rgb_frames[0].size
collage = Image.new('RGB', (w, h * len(sample_imgs)))
for idx, img in enumerate(sample_imgs):
    collage.paste(img, (0, idx * h))
master_palette = collage.quantize(colors=256, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE)

quantized = [
    img.quantize(palette=master_palette, dither=Image.Dither.NONE)
    for img in rgb_frames
]
quantized[0].save(
    out_path,
    save_all=True,
    append_images=quantized[1:],
    duration=durations,
    loop=0,
    optimize=True,
    disposal=1,
)
`;

function installOfficeOcrMockRuntime(lang) {
	const zh = lang === 'zh';
	localStorage.clear();
	localStorage.setItem('dowse.lang-override', lang);
	localStorage.setItem('dowse.theme', 'light');
	localStorage.setItem(
		'dowse:search-history',
		JSON.stringify(
			zh
				? ['报销 发票', 'ERR_TAX_403', '网关 504']
				: ['invoice ERR_TAX_403', 'gateway 504', 'vendor addendum']
		)
	);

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

	const defaultTerms = zh ? ['报销', '发票'] : ['invoice', 'ERR_TAX_403'];

	const queryTokensOf = (rawQuery) => {
		const parts = String(rawQuery ?? '')
			.trim()
			.split(/[\s,，]+/)
			.filter(Boolean);
		return parts.length > 0 ? parts : defaultTerms;
	};

	const highlight = (text, queryTerms = defaultTerms) => {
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

	const zhPrimarySvg = `<svg xmlns="http://www.w3.org/2000/svg" width="920" height="500" viewBox="0 0 920 500">
  <rect width="920" height="500" rx="18" fill="#eef2f7"/>
  <rect x="24" y="22" width="872" height="456" rx="16" fill="#ffffff" stroke="#d5dde8" stroke-width="2"/>
  <path d="M 24 38 Q 24 22 40 22 L 880 22 Q 896 22 896 38 L 896 78 L 24 78 Z" fill="#f8fafc"/>
  <line x1="24" y1="78" x2="896" y2="78" stroke="#e2e8f0" stroke-width="1.5"/>
  <rect x="48" y="36" width="28" height="28" rx="7" fill="#07c160"/>
  <path d="M 56 50 L 61 55 L 69 45" fill="none" stroke="#ffffff" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>
  <text x="88" y="56" font-family="Microsoft YaHei, PingFang SC, Segoe UI, sans-serif" font-size="18" font-weight="700" fill="#0f172a">企业微信 · 报销审批通知</text>
  <text x="866" y="55" text-anchor="end" font-family="Microsoft YaHei, Segoe UI, sans-serif" font-size="14" fill="#64748b">今天 14:26</text>

  <rect x="52" y="102" width="816" height="170" rx="12" fill="#fff1f2" stroke="#fecdd3" stroke-width="1.5"/>
  <rect x="52" y="102" width="7" height="170" rx="3" fill="#e11d48"/>
  <rect x="78" y="122" width="124" height="30" rx="15" fill="#e11d48"/>
  <text x="140" y="142" text-anchor="middle" font-family="Microsoft YaHei, PingFang SC, sans-serif" font-size="14" font-weight="700" fill="#ffffff">财务审核驳回</text>
  <rect x="216" y="122" width="194" height="30" rx="8" fill="#ffffff" stroke="#fda4af" stroke-width="1.5"/>
  <text x="313" y="142" text-anchor="middle" font-family="Cascadia Code, Consolas, monospace" font-size="15" font-weight="700" fill="#be123c">错误码 ERR_TAX_403</text>

  <text x="78" y="192" font-family="Microsoft YaHei, PingFang SC, sans-serif" font-size="22" font-weight="700" fill="#1e293b">财务审核驳回 · 发票抬头需填写全称</text>
  <text x="78" y="232" font-family="Microsoft YaHei, PingFang SC, sans-serif" font-size="19" font-weight="600" fill="#334155">错误码 ERR_TAX_403 · 请在周五 18:00 前补传电子发票 PDF</text>

  <rect x="52" y="294" width="816" height="114" rx="12" fill="#f8fafc" stroke="#e2e8f0" stroke-width="1.5"/>
  <text x="76" y="328" font-family="Microsoft YaHei, Segoe UI, sans-serif" font-size="15" font-weight="600" fill="#475569">报销单号：BX-2026-0418</text>
  <text x="352" y="328" font-family="Microsoft YaHei, Segoe UI, sans-serif" font-size="15" font-weight="600" fill="#475569">报销金额：¥1,480.00</text>
  <text x="610" y="328" font-family="Microsoft YaHei, Segoe UI, sans-serif" font-size="15" font-weight="600" fill="#475569">审批人：财务部 · 林审核</text>
  <line x1="76" y1="346" x2="844" y2="346" stroke="#e2e8f0" stroke-width="1"/>
  <text x="76" y="378" font-family="Microsoft YaHei, PingFang SC, sans-serif" font-size="15" fill="#64748b">驳回原因：当前附件抬头简写无法通过税局核验，请补传含完整抬头与税号的电子发票 PDF。</text>

  <rect x="52" y="424" width="136" height="34" rx="8" fill="#2563eb"/>
  <text x="120" y="446" text-anchor="middle" font-family="Microsoft YaHei, sans-serif" font-size="14" font-weight="600" fill="#ffffff">重新补传发票</text>
  <rect x="202" y="424" width="124" height="34" rx="8" fill="#ffffff" stroke="#cbd5e1" stroke-width="1.5"/>
  <text x="264" y="446" text-anchor="middle" font-family="Microsoft YaHei, sans-serif" font-size="14" font-weight="600" fill="#475569">查看报销单</text>
</svg>`;

	const enPrimarySvg = `<svg xmlns="http://www.w3.org/2000/svg" width="920" height="500" viewBox="0 0 920 500">
  <rect width="920" height="500" rx="18" fill="#f1f5f9"/>
  <rect x="24" y="22" width="872" height="456" rx="16" fill="#ffffff" stroke="#cbd5e1" stroke-width="2"/>
  <path d="M 24 38 Q 24 22 40 22 L 880 22 Q 896 22 896 38 L 896 78 L 24 78 Z" fill="#3f0e40"/>
  <circle cx="56" cy="50" r="11" fill="#e01e5a"/>
  <circle cx="56" cy="50" r="4" fill="#ffffff"/>
  <text x="80" y="56" font-family="Segoe UI, Inter, sans-serif" font-size="18" font-weight="700" fill="#ffffff">#finance-approvals · Slack</text>
  <text x="866" y="55" text-anchor="end" font-family="Segoe UI, sans-serif" font-size="14" fill="#e2d4e4">Today at 2:26 PM</text>

  <rect x="52" y="102" width="44" height="44" rx="10" fill="#1264a3"/>
  <text x="74" y="131" text-anchor="middle" font-family="Segoe UI, sans-serif" font-size="18" font-weight="700" fill="#ffffff">FR</text>
  <text x="112" y="121" font-family="Segoe UI, sans-serif" font-size="17" font-weight="700" fill="#0f172a">Finance Review Bot</text>
  <rect x="282" y="104" width="44" height="22" rx="5" fill="#e2e8f0"/>
  <text x="304" y="120" text-anchor="middle" font-family="Segoe UI, sans-serif" font-size="12" font-weight="700" fill="#475569">APP</text>
  <text x="112" y="143" font-family="Segoe UI, sans-serif" font-size="14" fill="#64748b">Automated expense receipt verification alert</text>

  <rect x="112" y="162" width="756" height="148" rx="10" fill="#fff1f2" stroke="#fecdd3" stroke-width="1.5"/>
  <rect x="112" y="162" width="7" height="148" rx="3" fill="#e11d48"/>
  <rect x="136" y="180" width="142" height="28" rx="6" fill="#e11d48"/>
  <text x="207" y="199" text-anchor="middle" font-family="Cascadia Code, Consolas, monospace" font-size="14" font-weight="700" fill="#ffffff">ERR_TAX_403</text>
  <text x="292" y="199" font-family="Segoe UI, sans-serif" font-size="15" font-weight="700" fill="#be123c">Action Required · Receipt Rejected</text>

  <text x="136" y="242" font-family="Segoe UI, Inter, sans-serif" font-size="22" font-weight="700" fill="#0f172a">Finance Review · Invoice tax ID mismatch</text>
  <text x="136" y="280" font-family="Segoe UI, Inter, sans-serif" font-size="18" font-weight="600" fill="#334155">ERR_TAX_403 · Upload corrected PDF receipt before Fri 18:00</text>

  <rect x="112" y="330" width="756" height="90" rx="10" fill="#f8fafc" stroke="#e2e8f0" stroke-width="1.5"/>
  <text x="136" y="362" font-family="Cascadia Code, Consolas, monospace" font-size="14" font-weight="600" fill="#475569">Expense ID: EXP-2026-0418   |   Amount: $428.50   |   Owner: M. Chen</text>
  <text x="136" y="395" font-family="Segoe UI, sans-serif" font-size="15" fill="#64748b">Reason: Vendor PDF missing registered corporate Tax ID and full legal entity header.</text>

  <rect x="112" y="434" width="176" height="32" rx="7" fill="#007a5a"/>
  <text x="200" y="455" text-anchor="middle" font-family="Segoe UI, sans-serif" font-size="14" font-weight="600" fill="#ffffff">Upload Corrected PDF</text>
  <rect x="302" y="434" width="136" height="32" rx="7" fill="#ffffff" stroke="#cbd5e1" stroke-width="1.5"/>
  <text x="370" y="455" text-anchor="middle" font-family="Segoe UI, sans-serif" font-size="14" font-weight="600" fill="#475569">View Policy</text>
</svg>`;

	const gatewaySvg = `<svg xmlns="http://www.w3.org/2000/svg" width="920" height="500" viewBox="0 0 920 500">
  <rect width="920" height="500" rx="18" fill="#0f172a"/>
  <text x="48" y="64" font-family="Cascadia Code, Consolas, monospace" font-size="22" font-weight="700" fill="#f87171">504 Gateway Timeout</text>
  <text x="48" y="106" font-family="Cascadia Code, Consolas, monospace" font-size="16" fill="#cbd5e1">upstream timed out (110: Connection timed out) while reading response header</text>
</svg>`;

	const primaryImageUrl = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(zh ? zhPrimarySvg : enPrimarySvg)}`;
	const gatewayImageUrl = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(gatewaySvg)}`;

	const corpus = zh
		? [
				{
					dir: 'D:\\WeChat\\Screenshots',
					name: '微信截图_报销驳回说明.png',
					snippet: '财务审核驳回 · 发票抬头需填写全称 · 错误码 ERR_TAX_403 · 请在周五 18:00 前补传电子发票 PDF',
					previewText:
						'企业微信 · 报销审批通知\n' +
						'财务审核驳回 · 发票抬头需填写全称 · 错误码 ERR_TAX_403 · 请在周五 18:00 前补传电子发票 PDF\n' +
						'报销单号：BX-2026-0418 · ¥1,480.00'
				},
				{
					dir: 'D:\\Work\\财务制度',
					name: '2026差旅与报销规范.pdf',
					snippet: '第 4.2 条 报销凭证与电子发票要求：提交报销须上传增值税电子发票 PDF，抬头错误将触发 ERR_TAX_403',
					previewText:
						'2026 年度差旅与费用报销管理规范（财务部修订版）\n\n' +
						'第 4.2 条 报销凭证与电子发票要求\n' +
						'1. 员工提交差旅报销单时，须在系统内上传合规的增值税电子发票（PDF 原件），发票抬头必须填写公司全称及纳税人识别号。\n' +
						'2. 若系统校验返回错误码 ERR_TAX_403，表示发票抬头或税号不匹配，需于当周周五 18:00 前补传电子发票并重新发起报销审批。\n' +
						'3. 住宿、机票与市内交通报销应附带完整行程单，逾期未补正将自动退回。'
				},
				{
					dir: 'D:\\Logs\\排障',
					name: '网关504报错截图.png',
					snippet: 'upstream timed out (504 Gateway Timeout) · 报销发票校验接口响应超时',
					previewText:
						'504 Gateway Timeout · /api/v1/invoice/verify upstream timed out after 30.0s · 请稍后重试补传电子发票。'
				},
				{
					dir: 'D:\\Docs\\归档_GBK',
					name: '2024合同补充协议.txt',
					snippet: '关于年度差旅服务结算与增值税电子发票开具周期的补充条款',
					previewText:
						'2024 年度供应商合同补充协议\n第三条：所有差旅服务费用需按月汇总并开具增值税电子发票，随报销结算单归档。'
				}
		  ]
		: [
				{
					dir: 'D:\\Screenshots',
					name: 'slack-expense-error.png',
					snippet: 'Finance Review · Invoice tax ID mismatch · ERR_TAX_403 · Upload corrected PDF receipt before Fri 18:00',
					previewText:
						'#finance-approvals · Finance Review Bot\n' +
						'Finance Review · Invoice tax ID mismatch · ERR_TAX_403 · Upload corrected PDF receipt before Fri 18:00\n' +
						'Expense ID: EXP-2026-0418 · Amount: $428.50'
				},
				{
					dir: 'D:\\Docs\\Finance',
					name: '2026-Expense-Policy.pdf',
					snippet: 'Section 4.2 Invoice & Tax ID Verification · ERR_TAX_403 occurs when PDF receipt lacks corporate tax ID',
					previewText:
						'2026 Corporate Travel & Expense Policy (Finance Dept.)\n\n' +
						'Section 4.2 Invoice & Tax ID Verification\n' +
						'1. Every submitted invoice PDF must display the full legal entity name and registered corporate tax ID.\n' +
						'2. Submissions failing automated tax validation return error code ERR_TAX_403 and pause in Finance Review.\n' +
						'3. Employees must upload the corrected PDF receipt before Friday 18:00 to stay in the bi-weekly payout cycle.'
				},
				{
					dir: 'D:\\Screenshots',
					name: 'gateway-504-trace.png',
					snippet: '504 Gateway Timeout on /api/v1/invoice/verify · upstream latency 30.0s',
					previewText:
						'504 Gateway Timeout · upstream timed out while verifying PDF invoice attachment.'
				},
				{
					dir: 'D:\\Docs\\Archive',
					name: '2024-vendor-addendum.txt',
					snippet: 'Vendor Addendum B · Consolidated quarterly invoice settlement and receipt archival rules',
					previewText:
						'2024 Vendor Addendum B\nSection 3: Consolidated quarterly invoice batches must include PDF receipts and tax IDs.'
				}
		  ];

	let lastQueryTokens = defaultTerms;

	function makeHit(entry, index, activeTerms) {
		const path = `${entry.dir}\\${entry.name}`;
		return {
			path,
			display_path: path,
			name: entry.name,
			name_segments: highlight(entry.name, activeTerms),
			snippet_segments: highlight(entry.snippet, activeTerms),
			score: 16.4 - index * 0.45
		};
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
		convertFileSrc(filePath) {
			const lower = String(filePath ?? '').toLowerCase();
			if (lower.includes('504')) return gatewayImageUrl;
			return primaryImageUrl;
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
				case 'save_window_size':
					return null;
				case 'index_status':
					return {
						has_index: true,
						num_docs: 18420,
						roots: zh
							? ['D:\\WeChat\\Screenshots', 'D:\\Work\\财务制度', 'D:\\Logs\\排障', 'D:\\Docs\\归档_GBK']
							: ['D:\\Screenshots', 'D:\\Docs\\Finance', 'D:\\Docs\\Archive']
					};
				case 'indexing_status':
					return { phase: 'idle', text_processed: 0, text_current_file: '', ocr_processed: 0, ocr_total: 0 };
				case 'get_hotkey':
					return 'Alt+Backquote';
				case 'get_config':
					return { hotkey: 'Alt+Backquote', autostart_enabled: true, lang, theme: 'light' };
				case 'set_theme':
					return null;
				case 'is_maximized':
					return mockMaximized;
				case 'toggle_maximize':
					mockMaximized = !mockMaximized;
					return mockMaximized;
				case 'file_icon':
					return null;
				case 'search': {
					await new Promise((r) => setTimeout(r, 12));
					const rawQuery = String(args.query ?? '').trim();
					lastQueryTokens = queryTokensOf(rawQuery);
					const fullLength = zh ? 5 : 19;
					const visibleCount = rawQuery.length >= (zh ? 4 : 11) ? 4 : 4;
					const total =
						rawQuery.length === 0
							? 0
							: rawQuery.length < fullLength
								? Math.max(4, 4 + (fullLength - rawQuery.length) * 3)
								: 4;
					const hits = corpus.slice(0, visibleCount).map((entry, idx) => makeHit(entry, idx, lastQueryTokens));
					return { hits, total };
				}
				case 'preview': {
					const targetPath = String(args.path ?? '');
					const matched = corpus.find((entry) => targetPath.endsWith(entry.name)) ?? corpus[0];
					return {
						segments: highlight(matched.previewText, lastQueryTokens)
					};
				}
				default:
					return null;
			}
		}
	};
}

async function sleep(ms) {
	return new Promise((r) => setTimeout(r, ms));
}

async function captureFrame(client, framesDir, frames, duration, extraPngPath = null) {
	const shot = await client.call('Page.captureScreenshot', {
		format: 'png',
		fromSurface: true,
		captureBeyondViewport: false
	});
	const buffer = Buffer.from(shot.data, 'base64');
	const index = String(frames.length).padStart(3, '0');
	const filePath = join(framesDir, `frame-${index}.png`);
	await writeFile(filePath, buffer);
	if (extraPngPath) {
		await writeFile(extraPngPath, buffer);
	}
	frames.push({ path: filePath, duration });
}

async function setInputValue(client, value) {
	await evaluate(
		client,
		`(() => {
			const input = document.querySelector('.search-input');
			input.focus();
			input.value = ${JSON.stringify(value)};
			input.setSelectionRange(input.value.length, input.value.length);
			input.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }));
		})()`
	);
}

async function pressKey(client, key, code, keyCode, modifiers = 0) {
	await client.call('Input.dispatchKeyEvent', {
		type: 'keyDown',
		key,
		code,
		windowsVirtualKeyCode: keyCode,
		modifiers
	});
	await client.call('Input.dispatchKeyEvent', {
		type: 'keyUp',
		key,
		code,
		windowsVirtualKeyCode: keyCode,
		modifiers
	});
}

async function recordScenario(client, baseUrl, { file, lang, qaFile }) {
	const zh = lang === 'zh';
	const framesDir = await mkdtemp(join(tmpdir(), `dowse-office-ocr-${lang}-`));
	const frames = [];

	try {
		await client.call('Emulation.setDeviceMetricsOverride', {
			width: GIF_WIDTH,
			height: GIF_HEIGHT,
			deviceScaleFactor: GIF_SCALE,
			mobile: false,
			screenWidth: GIF_WIDTH,
			screenHeight: GIF_HEIGHT
		});
		await client.call('Page.navigate', { url: 'about:blank' });
		const preload = await client.call('Page.addScriptToEvaluateOnNewDocument', {
			source: `(${installOfficeOcrMockRuntime.toString()})(${JSON.stringify(lang)});`
		});
		await client.call('Page.navigate', { url: baseUrl });
		await evaluate(
			client,
			`new Promise(async (resolve) => {
				while (!document.querySelector('.search-input')) await new Promise((r) => setTimeout(r, 25));
				await document.fonts.ready;
				document.querySelector('.search-input').focus();
				await new Promise((r) => setTimeout(r, 220));
				resolve(true);
			})`
		);

		// 1. Summoned overlay with recent searches
		await captureFrame(client, framesDir, frames, 1050);

		// 2. Type query incrementally -> hits #1 screenshot with inline preview
		const typingSteps = zh
			? ['报', '报销', '报销 ', '报销 发', '报销 发票']
			: ['inv', 'invoice', 'invoice ', 'invoice ERR_', 'invoice ERR_TAX_403'];
		for (let i = 0; i < typingSteps.length; i += 1) {
			await setInputValue(client, typingSteps[i]);
			const isLast = i === typingSteps.length - 1;
			await sleep(isLast ? 340 : 140);
			await captureFrame(client, framesDir, frames, isLast ? 2250 : 220);
		}

		// 3. Expand collapsible OCR drawer with highlighted matches (also save QA PNG)
		await evaluate(
			client,
			`(() => {
				const details = document.querySelector('.ocr-details');
				if (details) details.open = true;
			})()`
		);
		await sleep(220);
		await captureFrame(client, framesDir, frames, 3000, join(qaDir, qaFile));

		// 4. Click .image-preview to open full-window zoom viewer
		await evaluate(
			client,
			`(() => {
				document.querySelector('.image-preview')?.click();
			})()`
		);
		await sleep(280);
		await evaluate(client, `if (document.activeElement instanceof HTMLElement) document.activeElement.blur();`);
		await sleep(60);
		await captureFrame(client, framesDir, frames, 2800);

		// 5. Esc closes zoom viewer back to preview
		await evaluate(client, `document.querySelector('dialog[open] button')?.focus();`);
		await pressKey(client, 'Escape', 'Escape', 27);
		await sleep(220);
		const dialogStillOpen = await evaluate(client, `Boolean(document.querySelector('dialog[open]'))`);
		if (dialogStillOpen) {
			throw new Error(`ImageViewer did not close on Escape for ${file}`);
		}
		await captureFrame(client, framesDir, frames, 1000);

		// 6. Focus search input and press ArrowDown -> PDF hit showing highlighted PDF body text
		await evaluate(client, `document.querySelector('.search-input')?.focus();`);
		await pressKey(client, 'ArrowDown', 'ArrowDown', 40);
		await sleep(280);
		const selectedName = await evaluate(
			client,
			`document.querySelector('.row.selected .row-name')?.textContent?.trim() ?? document.querySelector('.preview .name')?.textContent?.trim() ?? ''`
		);
		const expectedPdf = zh ? '2026差旅与报销规范.pdf' : '2026-Expense-Policy.pdf';
		if (!selectedName.includes(expectedPdf)) {
			throw new Error(`Expected ArrowDown to select ${expectedPdf}, got "${selectedName}"`);
		}
		await captureFrame(client, framesDir, frames, 4600);

		const errors = await evaluate(client, `window.__screenshotErrors ?? []`);
		if (errors.length > 0) {
			throw new Error(`Console errors during ${file}: ${errors.join(' | ')}`);
		}

		await client.call('Page.removeScriptToEvaluateOnNewDocument', { identifier: preload.identifier });

		const specPath = join(framesDir, 'spec.json');
		await writeFile(specPath, JSON.stringify(frames));
		const outPath = join(outputDir, file);
		const py = spawnSync('python', ['-c', ENCODE_SCRIPT, specPath, outPath], {
			encoding: 'utf-8'
		});
		if (py.status !== 0) {
			throw new Error(`Python GIF encoder failed: ${py.stderr || py.stdout}`);
		}

		const info = await stat(outPath);
		const totalDurationMs = frames.reduce((sum, item) => sum + item.duration, 0);
		console.log(
			JSON.stringify({
				file: outPath,
				bytes: info.size,
				frames: frames.length,
				totalDurationMs,
				qaPng: join(qaDir, qaFile)
			})
		);
	} finally {
		await rm(framesDir, { recursive: true, force: true });
	}
}

await mkdir(qaDir, { recursive: true });
await withBrowser(async (client, baseUrl) => {
	await recordScenario(client, baseUrl, {
		file: 'demo-ocr-pdf.zh-CN.gif',
		lang: 'zh',
		qaFile: 'qa-ocr-zh-CN.png'
	});
	await recordScenario(client, baseUrl, {
		file: 'demo-ocr-pdf.gif',
		lang: 'en',
		qaFile: 'qa-ocr-en.png'
	});
});
