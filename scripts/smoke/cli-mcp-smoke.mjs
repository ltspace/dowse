import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

const scriptDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(scriptDir, '..', '..');

const args = process.argv.slice(2);
let binArg = null;
let requireOcr = false;
for (let i = 0; i < args.length; i++) {
	if (args[i] === '--bin' && args[i + 1]) {
		binArg = args[++i];
	} else if (args[i] === '--require-ocr') {
		requireOcr = true;
	}
}

const defaultRelease = join(repoRoot, 'target', 'release', 'dowse.exe');
const defaultDebug = join(repoRoot, 'target', 'debug', 'dowse.exe');
const dowseExe = resolve(binArg ?? (existsSync(defaultRelease) ? defaultRelease : defaultDebug));
assert.ok(existsSync(dowseExe), `dowse binary not found: ${dowseExe}`);
console.log(`Using dowse binary: ${dowseExe}`);

const sandbox = mkdtempSync(join(tmpdir(), `dowse-smoke-${process.pid}-`));
const smokeIdx = join(sandbox, 'smoke-idx');
const rootA = join(sandbox, 'fixtures', 'root_a');
const rootB = join(sandbox, 'fixtures', 'root_b');
mkdirSync(rootA, { recursive: true });
mkdirSync(rootB, { recursive: true });

function runDowse(cliArgs, { isolated = true } = {}) {
	// The assertions below match the Chinese messages, whatever the host language is.
	const env = { ...process.env, DOWSE_LANG: 'zh' };
	if (isolated) env.DOWSE_INDEX_DIR = smokeIdx;
	else delete env.DOWSE_INDEX_DIR;
	return spawnSync(dowseExe, cliArgs, {
		env,
		encoding: 'utf8',
		windowsHide: true
	});
}

function combined(res) {
	return `${res.stdout ?? ''}\n${res.stderr ?? ''}`;
}

function parseGlobalCounts(statusOutput) {
	const docsMatch = statusOutput.match(/文档总数:\s*(\d+)/);
	const roots = statusOutput
		.split(/\r?\n/)
		.filter((line) => /^\s{2}[A-Za-z]:\\/.test(line)).length;
	return { docs: docsMatch ? Number(docsMatch[1]) : null, roots };
}

function createOcrSamplePng(outPath) {
	if (process.platform !== 'win32') return false;
	const psScript = [
		'Add-Type -AssemblyName System.Drawing',
		'$bmp = New-Object System.Drawing.Bitmap(640, 160)',
		'$g = [System.Drawing.Graphics]::FromImage($bmp)',
		'$g.Clear([System.Drawing.Color]::White)',
		'$g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit',
		'$font = New-Object System.Drawing.Font("Arial", 32, [System.Drawing.FontStyle]::Bold)',
		'$g.DrawString("SMOKE OCR 2026", $font, [System.Drawing.Brushes]::Black, 24, 52)',
		`$bmp.Save('${outPath.replace(/'/g, "''")}', [System.Drawing.Imaging.ImageFormat]::Png)`,
		'$font.Dispose(); $g.Dispose(); $bmp.Dispose()'
	].join('; ');
	const res = spawnSync(
		'powershell.exe',
		['-NoProfile', '-NonInteractive', '-Command', psScript],
		{ encoding: 'utf8', windowsHide: true }
	);
	return res.status === 0 && existsSync(outPath);
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let baselineGlobal = null;

try {
	// Baseline real global status (read-only; tolerates runners without an existing global index)
	const baseline = runDowse(['status'], { isolated: false });
	if (baseline.status === 0 && baseline.stdout.includes('文档总数:')) {
		baselineGlobal = parseGlobalCounts(baseline.stdout);
		console.log(`BASELINE global index: docs=${baselineGlobal.docs}, roots=${baselineGlobal.roots}`);
	} else {
		console.log('BASELINE global index: none present on this machine');
	}

	// Prepare fixtures
	const goContent = [
		'package billing',
		'',
		'import "net/http"',
		'',
		'// 中文贸易合同审阅条款',
		'const LedgerKey = "billing:ledger"',
		'const ClusterLedgerKey = "{billing}:ledger"',
		'const SampleIPv6 = "2605:52c0:2:872"',
		'',
		'func NewFoo(v any) any {',
		'    return v',
		'}',
		'',
		'var _ = NewFoo(nil)',
		'',
		'func Register(r interface{ GET(string, http.HandlerFunc) }) {',
		'    r.GET("/health", func(w http.ResponseWriter, req *http.Request) {})',
		'}'
	].join('\n');
	writeFileSync(join(rootA, 'billing.go'), goContent, 'utf8');
	writeFileSync(join(rootA, '.env'), 'SECRET_API_TOKEN=super_secret_probe_999\n', 'utf8');
	writeFileSync(join(rootB, 'notes.md'), '# Second Root\nsecond_root_marker_4412\n', 'utf8');
	const hasOcrPng = createOcrSamplePng(join(rootA, 'ocr_sample.png'));

	// 2A. Global Index Overwrite Guard
	console.log('\n=== 2A. GLOBAL INDEX OVERWRITE GUARD ===');
	const tempProbe = mkdtempSync(join(tmpdir(), 'dowse-guard-probe-'));
	try {
		writeFileSync(join(tempProbe, 'probe.txt'), 'guard probe\n', 'utf8');
		const guardTemp = runDowse(['index', tempProbe], { isolated: false });
		assert.notEqual(guardTemp.status, 0, 'temp guard unexpectedly exited 0');
		assert.ok(
			combined(guardTemp).includes('拒绝将临时目录写入全局 Dowse 索引'),
			`unexpected temp guard message: ${combined(guardTemp)}`
		);
		console.log('PASS 2A-1 temp dir guard rejected unisolated global index write');
	} finally {
		rmSync(tempProbe, { recursive: true, force: true });
	}

	if (baselineGlobal && baselineGlobal.roots >= 2) {
		const outsideProbe = resolve(repoRoot, 'crates', 'dowse', 'tests');
		const guardMulti = runDowse(['index', outsideProbe], { isolated: false });
		assert.notEqual(guardMulti.status, 0, 'multi-root guard unexpectedly exited 0');
		assert.ok(
			combined(guardMulti).includes('拒绝覆盖全局多根目录索引'),
			`unexpected multi-root guard message: ${combined(guardMulti)}`
		);
		console.log(`PASS 2A-2 multi-root guard protected ${baselineGlobal.roots} global roots`);
	} else {
		console.log('SKIP 2A-2 multi-root guard (host has < 2 global roots)');
	}

	// 2B. Isolated Multi-Root, Inspect, Code Symbols, Secret Firewall, WinRT OCR
	console.log('\n=== 2B. ISOLATED MULTI-ROOT, CODE SYMBOLS, SECRET FIREWALL, OCR ===');
	const inspectRes = runDowse(['inspect', rootA, '--json']);
	assert.equal(inspectRes.status, 0, `inspect failed: ${combined(inspectRes)}`);
	const inspectJson = JSON.parse(inspectRes.stdout);
	assert.ok(inspectJson && typeof inspectJson === 'object', 'inspect JSON invalid');
	console.log('PASS 2B-1 inspect --json');

	const idxRes = runDowse(['index', rootA]);
	assert.equal(idxRes.status, 0, `isolated index failed: ${combined(idxRes)}`);
	console.log('PASS 2B-2 indexed root_a');

	const addRes = runDowse(['add', rootB]);
	assert.equal(addRes.status, 0, `isolated add root_b failed: ${combined(addRes)}`);
	const rootsList = runDowse(['roots', 'list']);
	assert.equal(rootsList.status, 0, `roots list failed: ${combined(rootsList)}`);
	assert.ok(
		rootsList.stdout.includes('root_a') && rootsList.stdout.includes('root_b'),
		`roots list missing roots: ${rootsList.stdout}`
	);
	console.log('PASS 2B-3 added root_b and verified roots list');

	const zhSearch = runDowse(['search', '中文贸易合同']);
	assert.equal(zhSearch.status, 0, `zh search failed: ${combined(zhSearch)}`);
	assert.ok(zhSearch.stdout.includes('billing.go'), `zh search missed billing.go: ${zhSearch.stdout}`);
	console.log('PASS 2B-4 Chinese query hit billing.go');

	if (hasOcrPng) {
		const ocrSearch = runDowse(['search', 'SMOKE OCR 2026']);
		assert.equal(ocrSearch.status, 0, `OCR search failed: ${combined(ocrSearch)}`);
		if (ocrSearch.stdout.includes('ocr_sample.png')) {
			console.log('PASS 2B-5 WinRT OCR hit ocr_sample.png');
		} else if (requireOcr) {
			throw new Error(`WinRT OCR required but ocr_sample.png not matched: ${ocrSearch.stdout}`);
		} else {
			console.log('SKIP 2B-5 WinRT OCR (no OCR language pack recognized text on this runner)');
		}
	} else if (requireOcr) {
		throw new Error('Could not generate OCR sample PNG on this platform');
	} else {
		console.log('SKIP 2B-5 WinRT OCR (PNG generation skipped on non-Windows)');
	}

	const secretSearch = runDowse(['search', 'super_secret_probe_999']);
	assert.equal(secretSearch.status, 0, `secret search failed: ${combined(secretSearch)}`);
	assert.ok(!secretSearch.stdout.includes('.env'), `SECRET FIREWALL LEAK: ${secretSearch.stdout}`);
	console.log('PASS 2B-6 .env secret firewall blocked super_secret_probe_999');

	for (const q of ['billing:ledger', '{billing}:ledger', '2605:52c0:2:872', 'NewFoo(nil', 'r.GET("/health"']) {
		const r = runDowse(['search', q]);
		assert.equal(r.status, 0, `code-symbol search "${q}" failed: ${combined(r)}`);
		assert.ok(r.stdout.includes('billing.go'), `code-symbol search "${q}" missed billing.go: ${r.stdout}`);
		console.log(`PASS 2B-7 code-symbol query hit billing.go: ${q}`);
	}

	// 2C. notify Watcher + Missing-Root Tolerance
	console.log('\n=== 2C. WATCHER + MISSING-ROOT TOLERANCE ===');
	rmSync(rootB, { recursive: true, force: true });
	assert.ok(!existsSync(rootB), 'root_b should be removed before watch test');

	let watchOut = '';
	const watchProc = spawn(dowseExe, ['watch'], {
		env: { ...process.env, DOWSE_INDEX_DIR: smokeIdx },
		stdio: ['ignore', 'pipe', 'pipe'],
		windowsHide: true
	});
	watchProc.stdout.on('data', (d) => { watchOut += d.toString('utf8'); });
	watchProc.stderr.on('data', (d) => { watchOut += d.toString('utf8'); });

	try {
		await sleep(2000);
		assert.equal(watchProc.exitCode, null, `watch exited early (${watchProc.exitCode}): ${watchOut}`);
		console.log('PASS 2C-1 watch stayed alive with deleted root_b');

		const liveFile = join(rootA, 'live_watch_probe.txt');
		writeFileSync(liveFile, 'notify9_live_token_9942\n', 'utf8');
		let hit1 = false;
		// Under elevated Administrator shells on multi-million-record NTFS volumes, initial
		// MFT FrnTable bootstrap in `dowse watch` can take 15-20s before USN catchup/live watch begins.
		for (let i = 0; i < 50; i++) {
			await sleep(600);
			const s = runDowse(['search', 'notify9_live_token_9942']);
			if (s.status === 0 && s.stdout.includes('live_watch_probe.txt')) { hit1 = true; break; }
		}
		assert.ok(hit1, `watch did not index new file. watchOut=${watchOut}`);
		console.log('PASS 2C-2 watch indexed newly created file');

		writeFileSync(liveFile, 'notify9_updated_token_7731\n', 'utf8');
		let hit2 = false;
		for (let i = 0; i < 20; i++) {
			await sleep(600);
			const s = runDowse(['search', 'notify9_updated_token_7731']);
			if (s.status === 0 && s.stdout.includes('live_watch_probe.txt')) { hit2 = true; break; }
		}
		assert.ok(hit2, `watch did not index updated file. watchOut=${watchOut}`);
		console.log('PASS 2C-3 watch indexed updated content');
	} finally {
		watchProc.kill();
		await new Promise((r) => watchProc.once('exit', () => r()));
	}

	// 2D. MCP Stdio Smoke
	console.log('\n=== 2D. MCP STDIO SMOKE ===');
	const mcpRes = spawnSync(
		process.execPath,
		[join(scriptDir, 'mcp-smoke.mjs'), dowseExe, smokeIdx, rootA],
		{ encoding: 'utf8', windowsHide: true }
	);
	if (mcpRes.stdout?.trim()) console.log(mcpRes.stdout.trim());
	if (mcpRes.stderr?.trim()) console.error(mcpRes.stderr.trim());
	assert.equal(mcpRes.status, 0, `mcp-smoke.mjs exited with ${mcpRes.status}`);

	// Verify real global index stayed untouched
	if (baselineGlobal) {
		const post = runDowse(['status'], { isolated: false });
		assert.equal(post.status, 0, `post-smoke status failed: ${combined(post)}`);
		const postCounts = parseGlobalCounts(post.stdout);
		assert.equal(postCounts.roots, baselineGlobal.roots, `global root count changed: ${baselineGlobal.roots} -> ${postCounts.roots}`);
		assert.equal(postCounts.docs, baselineGlobal.docs, `global doc count changed: ${baselineGlobal.docs} -> ${postCounts.docs}`);
		console.log(`PASS global index untouched: docs=${postCounts.docs}, roots=${postCounts.roots}`);
	}

	console.log('\nALL CLI/GUARD/WATCH/MCP SMOKE CHECKS PASSED');
} finally {
	rmSync(sandbox, { recursive: true, force: true });
}
