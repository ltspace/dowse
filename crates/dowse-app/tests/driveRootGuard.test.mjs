import assert from 'node:assert/strict';
import test from 'node:test';

import {
	formatDriveRootLabel,
	isBareDriveRoot,
	stripExtendedPathPrefix
} from '../src/lib/driveRootGuard.js';

test('stripExtendedPathPrefix removes Windows verbatim prefixes cleanly', () => {
	assert.equal(stripExtendedPathPrefix('\\\\?\\D:\\code\\dowse'), 'D:\\code\\dowse');
	assert.equal(
		stripExtendedPathPrefix('\\\\?\\UNC\\nas\\share\\docs'),
		'\\\\nas\\share\\docs'
	);
	assert.equal(stripExtendedPathPrefix('C:\\Users\\dev\\Desktop'), 'C:\\Users\\dev\\Desktop');
});

test('isBareDriveRoot detects bare Windows and POSIX roots but allows subfolders', () => {
	for (const bare of ['C:\\', 'c:\\', 'D:', 'E:/', '\\\\?\\C:\\', '\\\\?\\d:', '/']) {
		assert.equal(isBareDriveRoot(bare), true, `expected bare root: ${bare}`);
	}
	for (const normal of [
		'',
		'C:\\Users',
		'D:\\code\\dowse',
		'\\\\?\\D:\\Docs\\notes',
		'C:/Users/dev/Desktop',
		'\\\\nas\\share\\team'
	]) {
		assert.equal(isBareDriveRoot(normal), false, `expected non-root folder: ${normal}`);
	}
});

test('formatDriveRootLabel normalizes bare drive letter display', () => {
	assert.equal(formatDriveRootLabel('\\\\?\\c:'), 'C:\\');
	assert.equal(formatDriveRootLabel('d:/'), 'D:\\');
	assert.equal(formatDriveRootLabel('E:\\'), 'E:\\');
});
