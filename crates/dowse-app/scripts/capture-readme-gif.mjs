import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { evaluate, installMockRuntime, withBrowser } from './capture-readme-screenshots.mjs';

const GIF_WIDTH = 860;
const GIF_HEIGHT = 560;
const GIF_SCALE = 2;
const appDir = resolve(import.meta.dirname, '..');
const outputDir = resolve(appDir, '..', '..', 'docs', 'screenshots');

const ENCODE_SCRIPT = `
import json, sys
from PIL import Image

spec_path, out_path = sys.argv[1], sys.argv[2]
with open(spec_path, 'r', encoding='utf-8') as f:
    frames_spec = json.load(f)

rgb_frames = [Image.open(item['path']).convert('RGB') for item in frames_spec]
durations = [int(item['duration']) for item in frames_spec]

# Build a single crisp 256-color palette from representative scenes
# (light search UI, dark diagram preview, enlarged viewer, settings)
# so delta-frame optimization has zero palette flicker and zero speckled dithering.
sample_indices = sorted(set([
    0,
    len(rgb_frames) // 4,
    len(rgb_frames) // 2,
    (len(rgb_frames) * 3) // 4,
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

async function sleep(ms) {
	return new Promise((r) => setTimeout(r, ms));
}

async function captureFrame(client, framesDir, frames, duration) {
	const shot = await client.call('Page.captureScreenshot', {
		format: 'png',
		fromSurface: true,
		captureBeyondViewport: false
	});
	const index = String(frames.length).padStart(3, '0');
	const filePath = join(framesDir, `frame-${index}.png`);
	await writeFile(filePath, Buffer.from(shot.data, 'base64'));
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

async function recordScenario(client, baseUrl, { file, lang }) {
	const zh = lang === 'zh';
	const framesDir = await mkdtemp(join(tmpdir(), `dowse-gif-${lang}-`));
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
			source: `(${installMockRuntime.toString()})(${JSON.stringify(lang)}, 'gif', 'light');`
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

		// 1. Summoned overlay with local recent searches
		await captureFrame(client, framesDir, frames, 750);

		// 2. As-you-type search narrowing live
		const typingSteps = zh
			? ['op', 'open', 'opencode', 'opencode ', 'opencode 压', 'opencode 压缩']
			: ['c', 'co', 'comp', 'compa', 'compact', 'compacti', 'compaction'];
		for (let i = 0; i < typingSteps.length; i += 1) {
			await setInputValue(client, typingSteps[i]);
			await sleep(i === typingSteps.length - 1 ? 260 : 120);
			const isLast = i === typingSteps.length - 1;
			await captureFrame(client, framesDir, frames, isLast ? 1600 : 130);
		}

		// 3. Keyboard down -> 2nd hit (code preview: compaction.ts in EN / overflow.ts in ZH)
		await pressKey(client, 'ArrowDown', 'ArrowDown', 40);
		await sleep(220);
		await captureFrame(client, framesDir, frames, 1250);

		// 4. Keyboard down -> 3rd hit (opencode-compaction-flow.png inline diagram)
		await pressKey(client, 'ArrowDown', 'ArrowDown', 40);
		await sleep(260);
		await captureFrame(client, framesDir, frames, 1100);

		// 5. Expand collapsible OCR text drawer underneath diagram
		await evaluate(
			client,
			`(() => {
				const details = document.querySelector('.ocr-details');
				if (details) details.open = true;
			})()`
		);
		await sleep(180);
		await captureFrame(client, framesDir, frames, 1450);

		// 6. Click "Enlarge image" -> full-window Image Viewer
		await evaluate(
			client,
			`(() => {
				document.querySelector('.image-preview')?.click();
			})()`
		);
		await sleep(220);
		await evaluate(client, `if (document.activeElement instanceof HTMLElement) document.activeElement.blur();`);
		await sleep(40);
		await captureFrame(client, framesDir, frames, 1450);

		// 7. Esc closes Image Viewer back to preview
		await evaluate(client, `document.querySelector('dialog[open] button')?.focus();`);
		await pressKey(client, 'Escape', 'Escape', 27);
		await sleep(180);
		await captureFrame(client, framesDir, frames, 450);

		// 8. Click Settings gear button -> Settings General (starts in Framed Sheet)
		await evaluate(client, `document.querySelector('button.settings')?.click();`);
		await sleep(240);
		await evaluate(client, `if (document.activeElement instanceof HTMLElement) document.activeElement.blur();`);
		await sleep(40);
		await captureFrame(client, framesDir, frames, 950);

		// 8b. Live-switch theme to Smoked Mica right inside Settings!
		await evaluate(
			client,
			`(() => {
				const target = ${zh ? "'烟熏云母'" : "'Smoked Mica'"};
				const btn = Array.from(document.querySelectorAll('.seg-btn')).find((b) => b.textContent.trim() === target);
				if (btn) btn.click();
			})()`
		);
		await sleep(240);
		await evaluate(client, `if (document.activeElement instanceof HTMLElement) document.activeElement.blur();`);
		await sleep(40);
		await captureFrame(client, framesDir, frames, 1250);

		// 9. Switch to Index rules tab (shows Skip cloud-only placeholders in Smoked Mica)
		await evaluate(
			client,
			`(() => {
				const tabs = Array.from(document.querySelectorAll('.tab'));
				if (tabs[1]) tabs[1].click();
			})()`
		);
		await sleep(220);
		await evaluate(client, `if (document.activeElement instanceof HTMLElement) document.activeElement.blur();`);
		await sleep(40);
		await captureFrame(client, framesDir, frames, 1250);

		// 10. Esc closes Settings back to Smoked Mica search window
		await evaluate(client, `document.querySelector('.card')?.focus();`);
		await pressKey(client, 'Escape', 'Escape', 27);
		await sleep(180);
		await captureFrame(client, framesDir, frames, 950);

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
		console.log(`Captured ${file} (${frames.length} frames) -> ${outPath}`);
	} finally {
		await rm(framesDir, { recursive: true, force: true });
	}
}

await withBrowser(async (client, baseUrl) => {
	await recordScenario(client, baseUrl, { file: 'demo.gif', lang: 'en' });
	await recordScenario(client, baseUrl, { file: 'demo.zh-CN.gif', lang: 'zh' });
});
