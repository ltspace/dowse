import { stripExtendedPathPrefix } from './driveRootGuard.js';

/**
 * @typedef {{ path: string; label: string; parent: string }} LabeledRoot
 * @typedef {{ rootLabel: string; relativeDir: string }} RootPathMatch
 */

/**
 * @param {string} rawPath
 * @returns {{ clean: string; sep: string; prefix: string; segments: string[] }}
 */
function parsePathParts(rawPath) {
	const clean = stripExtendedPathPrefix(rawPath);
	if (!clean) {
		return { clean: '', sep: '\\', prefix: '', segments: [] };
	}

	const sep = clean.includes('\\') || /^[A-Za-z]:/.test(clean) ? '\\' : '/';
	const normalized = clean.replace(/[\\/]+/g, sep);

	const driveMatch = /^([A-Za-z]:)(?:\\(.*))?$/.exec(normalized);
	if (driveMatch) {
		const drive = `${driveMatch[1].toUpperCase()}`;
		const rest = (driveMatch[2] ?? '').replace(/^\\+|\\+$/g, '');
		const segments = rest ? rest.split('\\').filter(Boolean) : [];
		return { clean, sep: '\\', prefix: drive, segments };
	}

	if (normalized.startsWith('\\\\')) {
		const rest = normalized.slice(2).replace(/^\\+|\\+$/g, '');
		const segments = rest ? rest.split('\\').filter(Boolean) : [];
		return { clean, sep: '\\', prefix: '\\\\', segments };
	}

	if (normalized.startsWith('/')) {
		const rest = normalized.replace(/^\/+|\/+$/g, '');
		const segments = rest ? rest.split('/').filter(Boolean) : [];
		return { clean, sep: '/', prefix: '/', segments };
	}

	const trimmed = normalized.replace(new RegExp(`\\${sep}+$`), '');
	const segments = trimmed ? trimmed.split(sep).filter(Boolean) : [];
	return { clean, sep, prefix: '', segments };
}

/**
 * @param {ReturnType<typeof parsePathParts>} parts
 * @returns {string}
 */
function parentPathOf(parts) {
	if (parts.segments.length === 0) return '';
	if (parts.segments.length === 1) {
		if (parts.prefix === '/') return '/';
		if (parts.prefix === '\\\\') return '\\\\';
		if (parts.prefix) return `${parts.prefix}\\`;
		return '';
	}
	const parentSegs = parts.segments.slice(0, -1).join(parts.sep);
	if (parts.prefix === '/') return `/${parentSegs}`;
	if (parts.prefix === '\\\\') return `\\\\${parentSegs}`;
	if (parts.prefix) return `${parts.prefix}\\${parentSegs}`;
	return parentSegs;
}

/**
 * @param {ReturnType<typeof parsePathParts>} parts
 * @param {number} depth
 * @returns {{ text: string; exhausted: boolean }}
 */
function formatLabelAtDepth(parts, depth) {
	if (parts.segments.length === 0) {
		if (parts.prefix === '/') return { text: '/', exhausted: true };
		if (parts.prefix === '\\\\') return { text: '\\\\', exhausted: true };
		if (parts.prefix) return { text: `${parts.prefix}\\`, exhausted: true };
		return { text: parts.clean, exhausted: true };
	}

	if (depth <= parts.segments.length) {
		const slice = parts.segments.slice(parts.segments.length - depth);
		return {
			text: slice.join(parts.sep),
			exhausted: depth === parts.segments.length && !parts.prefix
		};
	}

	const joined = parts.segments.join(parts.sep);
	if (parts.prefix === '/') return { text: `/${joined}`, exhausted: true };
	if (parts.prefix === '\\\\') return { text: `\\\\${joined}`, exhausted: true };
	if (parts.prefix) return { text: `${parts.prefix}\\${joined}`, exhausted: true };
	return { text: joined, exhausted: true };
}

/**
 * 为已注册的多根目录生成克制的短显示名与父路径；重名目录自动向上补齐父级段以消歧。
 *
 * @param {readonly string[]} roots
 * @returns {LabeledRoot[]}
 */
export function buildRootLabels(roots) {
	const items = roots.map((path) => {
		const parts = parsePathParts(path);
		const parent = parentPathOf(parts);
		return {
			path,
			parts,
			parent,
			depth: 1,
			label: formatLabelAtDepth(parts, 1).text,
			exhausted: false
		};
	});

	for (let guard = 0; guard < 32; guard++) {
		/** @type {Map<string, typeof items>} */
		const groups = new Map();
		for (const item of items) {
			const key = item.label.toLowerCase();
			const bucket = groups.get(key);
			if (bucket) bucket.push(item);
			else groups.set(key, [item]);
		}

		let changed = false;
		for (const group of groups.values()) {
			if (group.length <= 1) continue;
			for (const item of group) {
				if (item.exhausted) continue;
				const nextDepth = item.depth + 1;
				const formatted = formatLabelAtDepth(item.parts, nextDepth);
				if (formatted.text !== item.label || !item.exhausted) {
					item.depth = nextDepth;
					if (formatted.text !== item.label) {
						item.label = formatted.text;
						changed = true;
					}
					item.exhausted = formatted.exhausted;
				}
			}
		}

		if (!changed) break;
	}

	return items.map(({ path, label, parent }) => ({ path, label, parent }));
}

/**
 * 把目录短标签格式化成合法的 `path:` 内联查询前缀（带尾随空格，方便用户继续输入关键词）。
 *
 * @param {string} label
 * @returns {string}
 */
export function buildPathFilterQuery(label) {
	const clean = String(label ?? '')
		.replace(/"/g, '')
		.trim();
	if (!clean) return '';
	if (/[\s,，"\/\\]/.test(clean)) {
		return `path:"${clean}" `;
	}
	return `path:${clean} `;
}

/**
 * @param {string} rawPath
 * @returns {{ normalized: string; trimmed: string }}
 */
function normalizeForPrefixMatch(rawPath) {
	const clean = stripExtendedPathPrefix(rawPath).replace(/\//g, '\\');
	const isBareDrive = /^[A-Za-z]:\\*$/.test(clean);
	const isPosixRoot = /^\\+$/.test(clean);
	if (isBareDrive) {
		const driveRoot = `${clean[0]}:\\`;
		return { normalized: driveRoot, trimmed: driveRoot };
	}
	if (isPosixRoot) {
		return { normalized: '\\', trimmed: '\\' };
	}
	const trimmed = clean.replace(/\\+$/, '');
	return { normalized: clean, trimmed };
}

/**
 * 为结果路径匹配所属的最长索引根目录，并拆出相对目录。
 * 严格校验路径分隔符边界，避免 `anygate` 误匹配 `anygate-relay`。
 *
 * @param {string} displayPath
 * @param {readonly { path: string; label: string }[]} labeledRoots
 * @returns {RootPathMatch | null}
 */
export function matchRootForDisplayPath(displayPath, labeledRoots) {
	if (!displayPath || !Array.isArray(labeledRoots) || labeledRoots.length === 0) {
		return null;
	}

	const pathClean = stripExtendedPathPrefix(displayPath);
	const pathSlashNormalized = pathClean.replace(/\//g, '\\');
	const pathLower = pathSlashNormalized.toLowerCase();

	let bestRoot = null;
	let bestMatchedLen = -1;

	for (const root of labeledRoots) {
		const { trimmed } = normalizeForPrefixMatch(root.path);
		if (!trimmed) continue;
		const rootLower = trimmed.toLowerCase();
		const endsWithSep = trimmed.endsWith('\\');

		let matches = false;
		if (endsWithSep) {
			matches = pathLower.startsWith(rootLower);
		} else if (pathLower.startsWith(rootLower)) {
			const nextChar = pathSlashNormalized[trimmed.length];
			matches = nextChar === undefined || nextChar === '\\';
		}

		if (matches && trimmed.length > bestMatchedLen) {
			bestMatchedLen = trimmed.length;
			bestRoot = { root, endsWithSep };
		}
	}

	if (!bestRoot) return null;

	let remainder = pathClean.slice(bestMatchedLen).replace(/^[\\/]+/, '');
	const lastSlash = Math.max(remainder.lastIndexOf('/'), remainder.lastIndexOf('\\'));
	const relativeDir = lastSlash > 0 ? remainder.slice(0, lastSlash) : '';
	return {
		rootLabel: bestRoot.root.label,
		relativeDir
	};
}
