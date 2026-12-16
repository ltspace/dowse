import assert from 'node:assert/strict';
import test from 'node:test';

import {
	buildPathFilterQuery,
	buildRootLabels,
	matchRootForDisplayPath
} from '../src/lib/rootDisplay.js';

test('buildRootLabels extracts concise names and disambiguates duplicates case-insensitively', () => {
	const labeled = buildRootLabels([
		'C:\\Users\\lut\\blog',
		'C:\\Users\\lut\\work\\api',
		'C:\\Users\\lut\\personal\\Api',
		'D:\\',
		'/'
	]);

	assert.deepEqual(
		labeled.map((r) => r.label),
		['blog', 'work\\api', 'personal\\Api', 'D:\\', '/']
	);
	assert.equal(labeled[0].parent, 'C:\\Users\\lut');
	assert.equal(labeled[1].parent, 'C:\\Users\\lut\\work');
	assert.equal(labeled[3].parent, '');
	assert.equal(labeled[4].parent, '');
});

test('buildRootLabels falls back to drive letters when same folder subtree exists on two drives', () => {
	const labeled = buildRootLabels(['C:\\work\\api', 'D:\\work\\api']);
	assert.deepEqual(
		labeled.map((r) => r.label),
		['C:\\work\\api', 'D:\\work\\api']
	);
});

test('buildPathFilterQuery formats unquoted vs quoted path expressions cleanly', () => {
	assert.equal(buildPathFilterQuery('anygate'), 'path:anygate ');
	assert.equal(buildPathFilterQuery('北极星计划'), 'path:北极星计划 ');
	assert.equal(buildPathFilterQuery('My Docs'), 'path:"My Docs" ');
	assert.equal(buildPathFilterQuery('work\\api'), 'path:"work\\api" ');
	assert.equal(buildPathFilterQuery('a,b'), 'path:"a,b" ');
	assert.equal(buildPathFilterQuery('C:\\'), 'path:"C:\\" ');
	assert.equal(buildPathFilterQuery('weird"name'), 'path:weirdname ');
});

test('matchRootForDisplayPath uses longest prefix and strict path separator boundary', () => {
	const labeled = buildRootLabels([
		'C:\\Users\\lut\\anygate',
		'C:\\Users\\lut\\anygate-relay',
		'D:\\'
	]);

	// Must NOT false-match C:\Users\lut\anygate against C:\Users\lut\anygate-relay
	assert.deepEqual(
		matchRootForDisplayPath('C:\\Users\\lut\\anygate-relay\\cmd\\main.go', labeled),
		{ rootLabel: 'anygate-relay', relativeDir: 'cmd' }
	);

	// Direct child of a root has empty relativeDir
	assert.deepEqual(matchRootForDisplayPath('C:\\Users\\lut\\anygate\\Cargo.toml', labeled), {
		rootLabel: 'anygate',
		relativeDir: ''
	});

	// Case-insensitive match and drive-root prefix match
	assert.deepEqual(matchRootForDisplayPath('c:/users/lut/anygate/crates/cli/mod.rs', labeled), {
		rootLabel: 'anygate',
		relativeDir: 'crates/cli'
	});
	assert.deepEqual(matchRootForDisplayPath('D:\\notes\\todo.md', labeled), {
		rootLabel: 'D:\\',
		relativeDir: 'notes'
	});

	// Unmatched path returns null
	assert.equal(matchRootForDisplayPath('E:\\other\\file.txt', labeled), null);
});
