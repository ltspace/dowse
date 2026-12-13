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
		textStage: 'scanning',
		textProcessed: 0,
		textTotal: null,
		textCurrentFile: '',
		ocrProcessed: 3,
		ocrTotal: 9
	});
});

test('Issue #71: 分阶段进度按 scanning -> indexing -> committing -> merging 推进并保留 total', () => {
	let state = idleIndexingView;

	state = reduceIndexingView(state, {
		type: 'text-progress',
		progress: { stage: 'scanning', processed: 400, total: null, path: 'D:\\docs\\a.md' }
	});
	assert.equal(state.phase, 'text');
	assert.equal(state.textStage, 'scanning');
	assert.equal(state.textProcessed, 400);
	assert.equal(state.textTotal, null);

	state = reduceIndexingView(state, {
		type: 'text-progress',
		progress: { stage: 'indexing', processed: 250, total: 1200, path: 'D:\\docs\\b.pdf' }
	});
	assert.equal(state.textStage, 'indexing');
	assert.equal(state.textProcessed, 250);
	assert.equal(state.textTotal, 1200);

	state = reduceIndexingView(state, {
		type: 'text-progress',
		progress: { stage: 'committing', processed: 1200, total: 1200, path: '' }
	});
	assert.equal(state.textStage, 'committing');
	assert.equal(state.textProcessed, 1200);
	assert.equal(state.textTotal, 1200);

	state = reduceIndexingView(state, {
		type: 'snapshot',
		snapshot: {
			phase: 'text',
			text_stage: 'merging',
			text_processed: 1200,
			text_total: 1200,
			text_current_file: '',
			ocr_processed: 0,
			ocr_total: 0
		}
	});
	assert.equal(state.textStage, 'merging');
	assert.equal(state.textTotal, 1200);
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
	assert.deepEqual(
		resolveErrorRecovery({ hasIndex: true, rootCount: 4, failedAction: 'rebuild-all' }),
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
