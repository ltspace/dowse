/** @typedef {import('./types.js').IndexingPhase} IndexingPhase */
/** @typedef {import('./types.js').IndexingSnapshot} IndexingSnapshot */
/** @typedef {import('./types.js').IndexProgress} IndexProgress */

/**
 * @typedef {object} IndexingViewState
 * @property {IndexingPhase} phase
 * @property {number} textProcessed
 * @property {string} textCurrentFile
 * @property {number} ocrProcessed
 * @property {number} ocrTotal
 */

/**
 * @typedef {{ type: 'text-progress', progress: IndexProgress }
 *   | { type: 'snapshot', snapshot: IndexingSnapshot }} IndexingViewEvent
 */

/** @type {IndexingViewState} */
export const idleIndexingView = {
	phase: 'idle',
	textProcessed: 0,
	textCurrentFile: '',
	ocrProcessed: 0,
	ocrTotal: 0
};

/**
 * 把实时进度和后端权威快照归并成同一份前端状态。
 *
 * 重建命令的返回值和 `dowse://rebuild-progress` 不走同一条 IPC 通道，最后一条
 * progress 可能晚于 invoke 返回抵达。后端会在所有 progress 之后通过事件通道
 * 再发一份终态 snapshot；这个 reducer 让它完整覆盖旧的文本阶段，避免完成报告
 * 一直挡住已经搜到的结果。
 *
 * @param {IndexingViewState} state
 * @param {IndexingViewEvent} event
 * @returns {IndexingViewState}
 */
export function reduceIndexingView(state, event) {
	if (event.type === 'text-progress') {
		return {
			...state,
			phase: 'text',
			textProcessed: event.progress.processed,
			textCurrentFile: event.progress.path
		};
	}

	const snapshot = event.snapshot;
	return {
		phase: snapshot.phase,
		textProcessed: snapshot.phase === 'text' ? snapshot.text_processed : 0,
		textCurrentFile: snapshot.phase === 'text' ? snapshot.text_current_file : '',
		ocrProcessed: snapshot.phase === 'ocr' ? snapshot.ocr_processed : 0,
		ocrTotal: snapshot.phase === 'ocr' ? snapshot.ocr_total : 0
	};
}

/**
 * @typedef {'rebuild' | 'add-root' | null} FailedIndexingAction
 * @typedef {'pick-rebuild' | 'add-root' | 'retry-rebuild' | 'dismiss-only'} ErrorPrimaryAction
 */

/**
 * 根据当前是否已有完好索引和失败的操作类型，决定错误页上允许哪些恢复按钮。
 *
 * 核心安全不变量（Issue #80）：只要磁盘上仍有已注册的索引目录
 * （`hasIndex === true && rootCount > 0`），绝不返回破坏性的 `pick-rebuild`
 * （调用 `rebuild_index` 会清空整个索引目录并抹掉其它根）。
 *
 * @param {{ hasIndex: boolean | null, rootCount: number, failedAction: FailedIndexingAction }} params
 * @returns {{ primary: ErrorPrimaryAction, canDismiss: boolean }}
 */
export function resolveErrorRecovery({ hasIndex, rootCount, failedAction }) {
	const hasExistingRoots = hasIndex === true && rootCount > 0;
	if (failedAction === 'add-root' && hasIndex !== false) {
		return { primary: 'add-root', canDismiss: hasIndex === true };
	}
	if (hasExistingRoots) {
		if (failedAction === 'rebuild' && rootCount === 1) {
			return { primary: 'retry-rebuild', canDismiss: true };
		}
		return { primary: 'dismiss-only', canDismiss: true };
	}
	return { primary: 'pick-rebuild', canDismiss: hasIndex === true };
}
