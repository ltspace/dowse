import { spawn, spawnSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import readline from 'node:readline';
import assert from 'node:assert/strict';

const [, , dowseExe, smokeIdx, rootA] = process.argv;
if (!dowseExe || !smokeIdx || !rootA) {
	throw new Error('Usage: node mcp-smoke.mjs <dowseExe> <smokeIdx> <rootA>');
}

const proc = spawn(dowseExe, ['mcp'], {
	env: { ...process.env, DOWSE_INDEX_DIR: smokeIdx },
	stdio: ['pipe', 'pipe', 'pipe'],
	windowsHide: true
});

let stderrBuf = '';
proc.stderr.on('data', (chunk) => {
	stderrBuf += chunk.toString('utf8');
});

const rl = readline.createInterface({ input: proc.stdout });
const pending = new Map();
let nextId = 1;

rl.on('line', (line) => {
	const trimmed = line.trim();
	if (!trimmed) return;
	let msg;
	try {
		msg = JSON.parse(trimmed);
	} catch {
		console.error('Non-JSON stdout from MCP:', trimmed);
		return;
	}
	if (msg.id !== undefined && pending.has(msg.id)) {
		const { resolve, reject } = pending.get(msg.id);
		pending.delete(msg.id);
		if (msg.error) reject(new Error(`RPC error ${msg.error.code}: ${msg.error.message}`));
		else resolve(msg.result);
	}
});

proc.on('error', (err) => {
	for (const { reject } of pending.values()) reject(err);
	pending.clear();
});

function rpc(method, params = undefined) {
	const id = nextId++;
	const payload = { jsonrpc: '2.0', id, method };
	if (params !== undefined) payload.params = params;
	return new Promise((resolve, reject) => {
		const timer = setTimeout(() => {
			if (pending.has(id)) {
				pending.delete(id);
				reject(new Error(`Timeout waiting for ${method} (id=${id})`));
			}
		}, 15000);
		pending.set(id, {
			resolve: (v) => {
				clearTimeout(timer);
				resolve(v);
			},
			reject: (e) => {
				clearTimeout(timer);
				reject(e);
			}
		});
		proc.stdin.write(JSON.stringify(payload) + '\n');
	});
}

function notify(method, params = undefined) {
	const payload = { jsonrpc: '2.0', method };
	if (params !== undefined) payload.params = params;
	proc.stdin.write(JSON.stringify(payload) + '\n');
}

function textOf(result) {
	return (result?.content ?? []).map((c) => c.text ?? '').join('\n');
}

try {
	const initRes = await rpc('initialize', {
		protocolVersion: '2024-11-05',
		capabilities: {},
		clientInfo: { name: 'dowse-smoke', version: '1.0.0' }
	});
	assert.ok(initRes?.serverInfo?.name, 'initialize missing serverInfo');
	console.log('PASS initialize:', initRes.serverInfo.name, initRes.serverInfo.version);

	notify('notifications/initialized');

	const toolsRes = await rpc('tools/list', {});
	const toolNames = (toolsRes?.tools ?? []).map((t) => t.name).sort();
	for (const expected of [
		'index_status',
		'multi_search',
		'preview',
		'read_file_chunk',
		'recent_files',
		'search'
	]) {
		assert.ok(toolNames.includes(expected), `missing tool ${expected}; got ${toolNames.join(',')}`);
	}
	console.log('PASS tools/list:', toolNames.join(', '));

	const statusRes = await rpc('tools/call', { name: 'index_status', arguments: {} });
	assert.notEqual(statusRes.isError, true, `index_status error: ${textOf(statusRes)}`);
	assert.ok(textOf(statusRes).length > 0, 'index_status empty');
	console.log('PASS index_status');

	const searchCsv = await rpc('tools/call', {
		name: 'search',
		arguments: { query: 'billing:ledger', ext: 'go' }
	});
	assert.notEqual(searchCsv.isError, true, `search(csv) error: ${textOf(searchCsv)}`);
	assert.ok(textOf(searchCsv).includes('billing.go'), `search(csv) did not hit billing.go: ${textOf(searchCsv)}`);
	console.log('PASS search ext CSV "go" hit billing.go');

	const searchArr = await rpc('tools/call', {
		name: 'search',
		arguments: { query: 'billing:ledger', ext: ['go'] }
	});
	assert.notEqual(searchArr.isError, true, `search(arr) error: ${textOf(searchArr)}`);
	assert.ok(textOf(searchArr).includes('billing.go'), `search(arr) did not hit billing.go: ${textOf(searchArr)}`);
	console.log('PASS search ext array ["go"] hit billing.go');

	const multiRes = await rpc('tools/call', {
		name: 'multi_search',
		arguments: { queries: ['billing:ledger', ''] }
	});
	assert.notEqual(multiRes.isError, true, `multi_search error: ${textOf(multiRes)}`);
	assert.ok(textOf(multiRes).includes('billing.go'), `multi_search did not hit billing.go: ${textOf(multiRes)}`);
	console.log('PASS multi_search isolated blank subquery and hit billing.go');

	const multiBadSyntax = await rpc('tools/call', {
		name: 'multi_search',
		arguments: { queries: ['billing:ledger', 'mtime:notadate'] }
	});
	assert.notEqual(multiBadSyntax.isError, true, `multi_search(bad mtime) error: ${textOf(multiBadSyntax)}`);
	assert.ok(textOf(multiBadSyntax).includes('billing.go'), `multi_search(bad mtime) did not hit billing.go: ${textOf(multiBadSyntax)}`);
	console.log('PASS multi_search isolated bad mtime subquery and hit billing.go');

	const recentRes = await rpc('tools/call', {
		name: 'recent_files',
		arguments: { limit: 10 }
	});
	assert.notEqual(recentRes.isError, true, `recent_files error: ${textOf(recentRes)}`);
	assert.ok(textOf(recentRes).includes('billing.go'), `recent_files missing billing.go: ${textOf(recentRes)}`);
	console.log('PASS recent_files returned billing.go');

	const searchArrJson = JSON.parse(textOf(searchArr));
	const billingPath = searchArrJson.hits?.[0]?.path ?? join(rootA, 'billing.go');
	const previewRes = await rpc('tools/call', {
		name: 'preview',
		arguments: { path: billingPath, query: 'billing:ledger' }
	});
	assert.notEqual(previewRes.isError, true, `preview error: ${textOf(previewRes)}`);
	const previewText = textOf(previewRes);
	const previewJson = JSON.parse(previewText);
	assert.ok(
		previewText.replace(/[«»]/g, '').includes('billing:ledger') && previewJson.match_count > 0,
		`preview missing highlighted billing:ledger: ${previewText}`
	);
	console.log('PASS preview returned highlighted billing:ledger snippet');

	const chunkRes = await rpc('tools/call', {
		name: 'read_file_chunk',
		arguments: { path: billingPath, offset: 0, limit: 400 }
	});
	assert.notEqual(chunkRes.isError, true, `read_file_chunk error: ${textOf(chunkRes)}`);
	assert.ok(textOf(chunkRes).includes('NewFoo'), `read_file_chunk missing NewFoo: ${textOf(chunkRes)}`);
	console.log('PASS read_file_chunk returned real content');

	// Live cached-Searcher reload: mutate rootA, reconcile via separate CLI process, query SAME live MCP process
	const reloadFile = join(rootA, 'mcp_reload_probe.md');
	writeFileSync(reloadFile, '# Reload Probe\nmcp_live_reload_token_5519\n', 'utf8');
	const rec = spawnSync(dowseExe, ['roots', 'reconcile', rootA], {
		env: { ...process.env, DOWSE_INDEX_DIR: smokeIdx },
		encoding: 'utf8',
		windowsHide: true
	});
	assert.equal(rec.status, 0, `roots reconcile failed (${rec.status}): ${rec.stdout}\n${rec.stderr}`);
	console.log('PASS roots reconcile exit 0');

	const reloadSearch = await rpc('tools/call', {
		name: 'search',
		arguments: { query: 'mcp_live_reload_token_5519' }
	});
	assert.notEqual(reloadSearch.isError, true, `reload search error: ${textOf(reloadSearch)}`);
	assert.ok(
		textOf(reloadSearch).includes('mcp_reload_probe.md'),
		`live cached Searcher missed reconciled file: ${textOf(reloadSearch)}`
	);
	console.log('PASS live cached Searcher reloaded reconciled doc mcp_reload_probe.md');

	proc.stdin.end();
	const exitCode = await new Promise((resolve) => proc.once('exit', (code) => resolve(code)));
	assert.equal(exitCode, 0, `dowse mcp exited with ${exitCode}; stderr=${stderrBuf}`);
	console.log('PASS dowse mcp exited cleanly with code 0');
} catch (err) {
	console.error('MCP SMOKE FAILED:', err);
	if (stderrBuf) console.error('MCP stderr:', stderrBuf);
	proc.kill();
	process.exit(1);
}
