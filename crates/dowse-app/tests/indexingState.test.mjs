import assert from 'node:assert/strict';
import test from 'node:test';

import {
	idleIndexingView,
	reduceIndexingView,
	resolveErrorRecovery
} from '../src/lib/indexingState.js';

test('终态快照覆盖 invoke 返回后迟到的文本进度', () => {
	let state = idleIndexingView;

	state = reduceIndexingView(state, {
		type: 'text-progress',
		progress: { processed: 1137, path: 'C:\\Users\\jackyliu\\Documents\\note.txt' }
	});
	assert.equal(state.phase, 'text');

	state = reduceIndexingView(state, {
		type: 'snapshot',
		snapshot: {
			phase: 'idle',
			text_processed: 1137,
			text_current_file: 'C:\\Users\\jackyliu\\Documents\\note.txt',
			ocr_processed: 0,
			ocr_total: 0
		}
	});

	assert.deepEqual(state, idleIndexingView);
});

test('终态快照可以从文本阶段交接到 OCR 进度条', () => {
	const state = reduceIndexingView(
		{
			...idleIndexingView,
			phase: 'text',
			textProcessed: 42,
			textCurrentFile: 'last.png'
		},
		{
			type: 'snapshot',
			snapshot: {
				phase: 'ocr',
				text_processed: 42,
				text_current_file: 'last.png',
				ocr_processed: 3,
				ocr_total: 9
			}
		}
	);

	assert.deepEqual(state, {
		phase: 'ocr',
		textProcessed: 0,
		textCurrentFile: '',
		ocrProcessed: 3,
		ocrTotal: 9
	});
});

test('Issue #80: 已有索引时添加文件夹失败绝不提供覆盖全量重建按钮', () => {
	assert.deepEqual(
		resolveErrorRecovery({ hasIndex: true, rootCount: 4, failedAction: 'add-root' }),
		{ primary: 'add-root', canDismiss: true }
	);
	assert.deepEqual(
		resolveErrorRecovery({ hasIndex: true, rootCount: 4, failedAction: 'rebuild' }),
		{ primary: 'dismiss-only', canDismiss: true }
	);
	assert.deepEqual(
		resolveErrorRecovery({ hasIndex: true, rootCount: 1, failedAction: 'rebuild' }),
		{ primary: 'retry-rebuild', canDismiss: true }
	);
});

test('Issue #80: 尚无索引时首次建索引失败仍允许重新选择目录', () => {
	assert.deepEqual(
		resolveErrorRecovery({ hasIndex: false, rootCount: 0, failedAction: 'rebuild' }),
		{ primary: 'pick-rebuild', canDismiss: false }
	);
	assert.deepEqual(
		resolveErrorRecovery({ hasIndex: false, rootCount: 0, failedAction: 'add-root' }),
		{ primary: 'pick-rebuild', canDismiss: false }
	);
});
