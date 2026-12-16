import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';

async function loadSearchHistoryModule() {
	const source = readFileSync(new URL('../src/lib/searchHistory.ts', import.meta.url), 'utf8');
	const { outputText } = ts.transpileModule(source, {
		compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 }
	});
	return import(`data:text/javascript;base64,${Buffer.from(outputText).toString('base64')}`);
}

test('applyRecordHistory deduplicates newest-first, trims whitespace, and caps at 10 entries', async () => {
	const mod = await loadSearchHistoryModule();
	let list = [];
	for (let i = 1; i <= 12; i++) {
		list = mod.applyRecordHistory(list, `q${i}`);
	}
	assert.equal(list.length, 10);
	assert.equal(list[0], 'q12');
	assert.equal(list[9], 'q3');

	// Re-recording an existing entry moves it to front without duplicating
	list = mod.applyRecordHistory(list, '  q5  ');
	assert.equal(list.length, 10);
	assert.equal(list[0], 'q5');
	assert.equal(list.filter((x) => x === 'q5').length, 1);

	// Blank input is ignored without mutating
	assert.deepEqual(mod.applyRecordHistory(list, '   '), list);
});

test('applyRemoveHistoryEntry removes exact match without mutating input array', async () => {
	const mod = await loadSearchHistoryModule();
	const original = ['alpha', 'beta', 'gamma'];
	const updated = mod.applyRemoveHistoryEntry(original, 'beta');
	assert.deepEqual(updated, ['alpha', 'gamma']);
	assert.deepEqual(original, ['alpha', 'beta', 'gamma']);
});
