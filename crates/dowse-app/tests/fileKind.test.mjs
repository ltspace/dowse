import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');

test('every language indexed by dowse has the code icon', async () => {
	const { outputText } = ts.transpileModule(read('../src/lib/fileKind.ts'), {
		compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 }
	});
	const { kindOf } = await import(
		`data:text/javascript;base64,${Buffer.from(outputText).toString('base64')}`
	);
	const table = read('../../dowse/src/ext_groups.rs').match(/const LANGUAGES[^=]*= &\[([^;]*)\];/)[1];
	const exts = [...table.matchAll(/\("[^"]*",\s*&\[([^\]]*)\]/g)].flatMap(([, list]) =>
		[...list.matchAll(/"([^"]+)"/g)].map(([, ext]) => ext)
	);
	assert.ok(exts.length > 100 && exts.includes('pl'));
	assert.deepEqual(
		exts.filter((ext) => kindOf(`a.${ext}`) !== 'code'),
		[]
	);
});
