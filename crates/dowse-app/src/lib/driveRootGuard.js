/**
 * 剥除 Windows 扩展长度路径前缀（`\\?\UNC\` / `\\?\`），供路径形态判断与展示使用。
 *
 * @param {string} rawPath
 * @returns {string}
 */
export function stripExtendedPathPrefix(rawPath) {
	if (typeof rawPath !== 'string') return '';
	const trimmed = rawPath.trim();
	if (trimmed.startsWith('\\\\?\\UNC\\')) {
		return `\\\\${trimmed.slice('\\\\?\\UNC\\'.length)}`;
	}
	if (trimmed.startsWith('\\\\?\\')) {
		return trimmed.slice('\\\\?\\'.length);
	}
	return trimmed;
}

/**
 * 判断用户手动选择的路径是否为裸磁盘根目录（例如 `C:\`、`D:`、`\\?\E:\` 或 `/`）。
 * 直接对整块磁盘建索引会把系统目录、缓存与临时文件一并扫入，显著拉长耗时，应先温和确认。
 *
 * @param {string} rawPath
 * @returns {boolean}
 */
export function isBareDriveRoot(rawPath) {
	const cleaned = stripExtendedPathPrefix(rawPath);
	if (!cleaned) return false;
	if (/^\/+$/.test(cleaned)) return true;
	const normalized = cleaned.replace(/\//g, '\\');
	return /^[A-Za-z]:\\*$/.test(normalized);
}

/**
 * 将裸盘符路径格式化为干净的展示形态（如 `\\?\d:` -> `D:\`）。
 *
 * @param {string} rawPath
 * @returns {string}
 */
export function formatDriveRootLabel(rawPath) {
	const cleaned = stripExtendedPathPrefix(rawPath).replace(/\//g, '\\');
	const match = /^([A-Za-z]):\\*$/.exec(cleaned);
	if (match) {
		return `${match[1].toUpperCase()}:\\`;
	}
	return cleaned || String(rawPath ?? '');
}
