export type CodeTokenKind = 'plain' | 'comment' | 'string' | 'keyword' | 'number' | 'type';

export interface InputTextSegment {
	text: string;
	highlighted?: boolean;
	highlight?: boolean;
}

export interface CodeSegment {
	text: string;
	highlighted: boolean;
	token: CodeTokenKind;
}

interface TokenSpan {
	start: number;
	end: number;
	token: CodeTokenKind;
}

interface HighlightSpan {
	start: number;
	end: number;
	highlighted: boolean;
}

const KEYWORDS = new Set([
	// Rust
	'fn', 'pub', 'let', 'mut', 'const', 'static', 'struct', 'enum', 'impl', 'trait', 'type',
	'use', 'mod', 'crate', 'self', 'Self', 'super', 'where', 'match', 'if', 'else', 'for',
	'while', 'loop', 'in', 'return', 'break', 'continue', 'async', 'await', 'move', 'ref',
	'as', 'unsafe', 'extern', 'dyn', 'true', 'false',
	// TypeScript / JavaScript
	'function', 'var', 'class', 'interface', 'extends', 'implements', 'import', 'export',
	'from', 'default', 'new', 'this', 'typeof', 'instanceof', 'void', 'delete', 'throw',
	'try', 'catch', 'finally', 'switch', 'case', 'yield', 'of', 'readonly', 'private',
	'protected', 'public', 'declare', 'namespace', 'null', 'undefined',
	// Python
	'def', 'elif', 'except', 'lambda', 'pass', 'raise', 'with', 'nonlocal', 'global',
	'and', 'or', 'not', 'is', 'None', 'True', 'False',
	// Go / C / C++ / Java / C# / Shell
	'package', 'func', 'go', 'defer', 'chan', 'select', 'fallthrough', 'range', 'map', 'nil',
	'final', 'abstract', 'synchronized', 'volatile', 'throws', 'virtual', 'override',
	'template', 'typename', 'constexpr', 'nullptr', 'sizeof', 'typedef', 'union', 'goto',
	'auto', 'using', 'then', 'fi', 'esac', 'done', 'do', 'local',
	// SQL
	'SELECT', 'FROM', 'WHERE', 'INSERT', 'INTO', 'VALUES', 'UPDATE', 'SET', 'DELETE',
	'JOIN', 'LEFT', 'RIGHT', 'INNER', 'OUTER', 'ON', 'GROUP', 'ORDER', 'BY', 'HAVING',
	'LIMIT', 'OFFSET', 'AS', 'AND', 'OR', 'NOT', 'NULL', 'IS', 'IN', 'EXISTS', 'CREATE',
	'ALTER', 'DROP', 'TABLE', 'INDEX', 'PRIMARY', 'KEY', 'DISTINCT', 'UNION', 'ALL',
	'CASE', 'WHEN', 'THEN', 'ELSE', 'END'
]);

const NO_HASH_COMMENT_EXTS = new Set([
	'c', 'h', 'cpp', 'hpp', 'cs', 'css', 'html', 'htm', 'js', 'ts', 'jsx', 'tsx', 'java', 'go', 'sql'
]);

function isAsciiDigit(ch: string): boolean {
	const c = ch.charCodeAt(0);
	return c >= 48 && c <= 57;
}

function isIdentStart(ch: string): boolean {
	const c = ch.charCodeAt(0);
	return (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95 || c === 36;
}

function isIdentContinue(ch: string): boolean {
	return isIdentStart(ch) || isAsciiDigit(ch);
}

function isPascalCaseType(word: string): boolean {
	const first = word.charCodeAt(0);
	if (first < 65 || first > 90 || word.length < 2) return false;
	for (let k = 1; k < word.length; k += 1) {
		const c = word.charCodeAt(k);
		if (c >= 97 && c <= 122) return true;
	}
	return false;
}

function scanTokens(full: string, ext = ''): TokenSpan[] {
	const lowerExt = ext.toLowerCase();
	const spans: TokenSpan[] = [];
	const n = full.length;
	const pushSpan = (start: number, end: number, token: CodeTokenKind) => {
		if (start >= end) return;
		const prev = spans[spans.length - 1];
		if (prev && prev.token === token && prev.end === start) {
			prev.end = end;
		} else {
			spans.push({ start, end, token });
		}
	};

	let i = 0;
	while (i < n) {
		const ch = full[i];

		if (ch === '<' && full.startsWith('<!--', i)) {
			const close = full.indexOf('-->', i + 4);
			const end = close === -1 ? n : close + 3;
			pushSpan(i, end, 'comment');
			i = end;
			continue;
		}
		if (ch === '/' && full[i + 1] === '*') {
			const close = full.indexOf('*/', i + 2);
			const end = close === -1 ? n : close + 2;
			pushSpan(i, end, 'comment');
			i = end;
			continue;
		}
		if (ch === '/' && full[i + 1] === '/' && (i === 0 || full[i - 1] !== ':')) {
			const nl = full.indexOf('\n', i + 2);
			const end = nl === -1 ? n : nl;
			pushSpan(i, end, 'comment');
			i = end;
			continue;
		}
		if (ch === '-' && full[i + 1] === '-' && (lowerExt === 'sql' || lowerExt === 'lua')) {
			const nl = full.indexOf('\n', i + 2);
			const end = nl === -1 ? n : nl;
			pushSpan(i, end, 'comment');
			i = end;
			continue;
		}
		if (
			ch === '#' &&
			full[i + 1] !== '[' &&
			full[i + 1] !== '!' &&
			!NO_HASH_COMMENT_EXTS.has(lowerExt)
		) {
			const nl = full.indexOf('\n', i + 1);
			const end = nl === -1 ? n : nl;
			pushSpan(i, end, 'comment');
			i = end;
			continue;
		}

		if ((ch === '"' && full.startsWith('"""', i)) || (ch === "'" && full.startsWith("'''", i))) {
			const delim = full.slice(i, i + 3);
			let j = i + 3;
			while (j < n) {
				if (full[j] === '\\') {
					j = Math.min(n, j + 2);
				} else if (full.startsWith(delim, j)) {
					j += 3;
					break;
				} else {
					j += 1;
				}
			}
			pushSpan(i, j, 'string');
			i = j;
			continue;
		}

		if (ch === '"' || ch === '`') {
			let j = i + 1;
			while (j < n) {
				if (full[j] === '\\') {
					j = Math.min(n, j + 2);
				} else if (full[j] === ch) {
					j += 1;
					break;
				} else if (ch === '"' && full[j] === '\n') {
					break;
				} else {
					j += 1;
				}
			}
			pushSpan(i, j, 'string');
			i = j;
			continue;
		}

		if (ch === "'") {
			if (i + 1 < n && isIdentStart(full[i + 1])) {
				let k = i + 2;
				while (k < n && isIdentContinue(full[k])) k += 1;
				if (
					full[k] !== "'" &&
					(lowerExt === 'rs' || (i > 0 && (full[i - 1] === '&' || full[i - 1] === '<')))
				) {
					pushSpan(i, k, 'type');
					i = k;
					continue;
				}
			}
			let j = i + 1;
			let closed = false;
			while (j < n && full[j] !== '\n') {
				if (full[j] === '\\') {
					j = Math.min(n, j + 2);
				} else if (full[j] === "'") {
					closed = true;
					j += 1;
					break;
				} else {
					j += 1;
				}
			}
			if (closed) {
				pushSpan(i, j, 'string');
				i = j;
				continue;
			}
			pushSpan(i, i + 1, 'plain');
			i += 1;
			continue;
		}

		if (isAsciiDigit(ch) && (i === 0 || !isIdentContinue(full[i - 1]))) {
			const rest = full.slice(i);
			const numMatch =
				/^(?:0[xX][0-9a-fA-F_]+|0[bBoO][0-9_]+|\d[\d_]*(?:\.[\d_]+)?(?:[eE][+-]?[\d_]+)?)(?:u(?:8|16|32|64|128|size)|i(?:8|16|32|64|128|size)|f(?:32|64)|n)?/.exec(
					rest
				);
			const len = numMatch ? numMatch[0].length : 1;
			pushSpan(i, i + len, 'number');
			i += len;
			continue;
		}

		if (isIdentStart(ch)) {
			let j = i + 1;
			while (j < n && isIdentContinue(full[j])) j += 1;
			const word = full.slice(i, j);
			const kind: CodeTokenKind = KEYWORDS.has(word)
				? 'keyword'
				: isPascalCaseType(word)
					? 'type'
					: 'plain';
			pushSpan(i, j, kind);
			i = j;
			continue;
		}

		pushSpan(i, i + 1, 'plain');
		i += 1;
	}

	return spans;
}

/**
 * 在完整拼接后的代码片段上做单趟词法切分，再与搜索高亮区间求精确交集：
 * 1) 输出片段拼接后 100% 逐字符等于输入原文；
 * 2) 所有命中高亮字符始终保有 `highlighted: true`，即使命中词劈开关键字/字符串/注释也不会漏掉 `<mark>`。
 */
export function colorizeCodeSegments(segments: InputTextSegment[], ext = ''): CodeSegment[] {
	if (segments.length === 0) return [];
	const hlIntervals: HighlightSpan[] = [];
	const parts: string[] = [];
	let cursor = 0;

	for (const seg of segments) {
		const text = seg.text ?? '';
		const highlighted = Boolean(seg.highlighted ?? seg.highlight);
		if (text.length === 0) continue;
		parts.push(text);
		const end = cursor + text.length;
		const prev = hlIntervals[hlIntervals.length - 1];
		if (prev && prev.highlighted === highlighted) {
			prev.end = end;
		} else {
			hlIntervals.push({ start: cursor, end, highlighted });
		}
		cursor = end;
	}

	const full = parts.join('');
	if (full.length === 0) {
		return segments.map((s) => ({
			text: s.text ?? '',
			highlighted: Boolean(s.highlighted ?? s.highlight),
			token: 'plain'
		}));
	}

	const tokSpans = scanTokens(full, ext);
	const out: CodeSegment[] = [];
	let hi = 0;
	let ti = 0;

	while (hi < hlIntervals.length && ti < tokSpans.length) {
		const h = hlIntervals[hi];
		const tk = tokSpans[ti];
		const start = Math.max(h.start, tk.start);
		const end = Math.min(h.end, tk.end);
		if (start < end) {
			const text = full.slice(start, end);
			const prev = out[out.length - 1];
			if (prev && prev.highlighted === h.highlighted && prev.token === tk.token) {
				prev.text += text;
			} else {
				out.push({ text, highlighted: h.highlighted, token: tk.token });
			}
		}
		if (h.end <= tk.end) hi += 1;
		if (tk.end <= h.end) ti += 1;
	}

	return out;
}
