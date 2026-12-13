import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';

async function loadCodeHighlight() {
	const source = readFileSync(new URL('../src/lib/codeHighlight.ts', import.meta.url), 'utf8');
	const { outputText } = ts.transpileModule(source, {
		compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 }
	});
	return import(`data:text/javascript;base64,${Buffer.from(outputText).toString('base64')}`);
}

function highlightedChars(segments) {
	const mask = [];
	for (const seg of segments) {
		const flag = Boolean(seg.highlighted ?? seg.highlight);
		for (const ch of seg.text) {
			mask.push([ch, flag]);
		}
	}
	return mask;
}

test('colorizeCodeSegments preserves exact text and highlight mask when matches split tokens', async () => {
	const { colorizeCodeSegments } = await loadCodeHighlight();

	// Search matches split keyword ("export"), string ("session.compaction"), and comment ("// OpenCode 压缩缓冲")
	const input = [
		{ text: 'ex', highlighted: true },
		{ text: 'port const PRUNE_PROTECT = 40_000; // OpenCode ', highlighted: false },
		{ text: '压缩', highlighted: true },
		{ text: '缓冲 🚀\nconst svc = "session.', highlighted: false },
		{ text: 'compaction', highlighted: true },
		{ text: '";\n/* multi-line ', highlighted: false },
		{ text: 'block', highlighted: true },
		{ text: ' comment */\n', highlighted: false }
	];

	const output = colorizeCodeSegments(input, 'ts');

	assert.equal(
		output.map((s) => s.text).join(''),
		input.map((s) => s.text).join(''),
		'concatenated output must reproduce input character-for-character'
	);
	assert.deepEqual(
		highlightedChars(output),
		highlightedChars(input),
		'every highlighted character must stay highlighted for <mark> rendering'
	);

	// Remaining half of split keyword keeps keyword token
	assert.ok(output.some((s) => s.text === 'ex' && s.highlighted));
	assert.ok(output.some((s) => s.text === 'port' && !s.highlighted && s.token === 'keyword'));
	assert.ok(output.some((s) => s.text === 'const' && !s.highlighted && s.token === 'keyword'));
	assert.ok(output.some((s) => s.text === '40_000' && !s.highlighted && s.token === 'number'));

	// Both halves of the split string stay classified as string while the inner match stays highlighted
	assert.ok(output.some((s) => s.text === '"session.' && !s.highlighted && s.token === 'string'));
	assert.ok(output.some((s) => s.text === 'compaction' && s.highlighted));
	assert.ok(output.some((s) => s.text === '"' && !s.highlighted && s.token === 'string'));

	// Both halves of split line/block comments stay classified as comment
	assert.ok(output.some((s) => s.text.startsWith('// OpenCode ') && !s.highlighted && s.token === 'comment'));
	assert.ok(output.some((s) => s.text === '压缩' && s.highlighted));
	assert.ok(output.some((s) => s.text === '缓冲 🚀' && !s.highlighted && s.token === 'comment'));
	assert.ok(output.some((s) => s.text === '/* multi-line ' && !s.highlighted && s.token === 'comment'));
	assert.ok(output.some((s) => s.text === 'block' && s.highlighted));
	assert.ok(output.some((s) => s.text === ' comment */' && !s.highlighted && s.token === 'comment'));
});

test('colorizeCodeSegments classifies Rust lifetimes, PascalCase types, numbers, and multi-language comments', async () => {
	const { colorizeCodeSegments } = await loadCodeHighlight();

	const rustInput = [
		{
			text: 'pub fn slice_window<\'a, \'b>(doc: &\'a PreviewWindow, cap: usize) -> Option<&\'b str> {\n    let mask = 0x0800_0000u32;\n    let ch = \'x\';\n}\n',
			highlighted: false
		}
	];
	const rustOut = colorizeCodeSegments(rustInput, 'rs');
	assert.equal(rustOut.map((s) => s.text).join(''), rustInput[0].text);
	// Multiple Rust lifetimes on one line must NOT swallow code between quotes as a string!
	assert.ok(rustOut.some((s) => s.text === 'PreviewWindow' && s.token === 'type'));
	assert.ok(rustOut.some((s) => s.text === 'Option' && s.token === 'type'));
	assert.ok(rustOut.some((s) => s.text === '0x0800_0000u32' && s.token === 'number'));
	assert.ok(rustOut.some((s) => s.text === "'x'" && s.token === 'string'));

	const pySqlHtml = [
		{
			text: '# python comment\ndef load():\n    return """multi\nline"""\n<!-- html note -->\n',
			highlighted: false
		}
	];
	const pyOut = colorizeCodeSegments(pySqlHtml, 'py');
	assert.equal(pyOut.map((s) => s.text).join(''), pySqlHtml[0].text);
	assert.ok(pyOut.some((s) => s.text === '# python comment' && s.token === 'comment'));
	assert.ok(pyOut.some((s) => s.text === 'def' && s.token === 'keyword'));
	assert.ok(pyOut.some((s) => s.text === '"""multi\nline"""' && s.token === 'string'));
	assert.ok(pyOut.some((s) => s.text === '<!-- html note -->' && s.token === 'comment'));

	assert.deepEqual(colorizeCodeSegments([]), []);
});
