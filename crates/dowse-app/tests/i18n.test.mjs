import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';

test('startup config overrides stale cache even when storage is unavailable', async () => {
	const source = readFileSync(new URL('../src/lib/i18n.ts', import.meta.url), 'utf8');
	const { outputText } = ts.transpileModule(source, {
		compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 }
	});
	const savedNavigator = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
	const savedStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
	let cached = 'zh';
	let blocked = false;
	Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { language: 'zh-CN' } });
	Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
		getItem() { if (blocked) throw new Error('blocked'); return cached; },
		setItem(_key, value) { if (blocked) throw new Error('blocked'); cached = value; }
	} });
	try {
		const dictionary = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString('base64')}`);
		assert.equal(dictionary.t.setTabGeneral, '通用');
		assert.equal(dictionary.t.setTabRules, '索引与规则');
		assert.equal(dictionary.t.setTabMcp, 'AI / MCP');
		assert.equal(dictionary.t.mcpPillSecurity, '只读快照 · 敏感凭据隔离 (.env / .ssh / 私钥)');
		assert.equal(dictionary.t.mcpCopyToml, '复制 TOML');
		assert.equal(dictionary.t.esQuickDesktop, '桌面');
		assert.equal(dictionary.t.esIndexSummary('9,902', 27), '已索引 9,902 篇内容 · 27 个文件夹');
		assert.equal(dictionary.t.esManageFolders, '管理目录');
		assert.equal(dictionary.t.esNeedsRebuildTitle, '索引需要重建。');
		assert.equal(dictionary.t.esRebuildAllFolders(27), '恢复并重建全部 27 个文件夹');
		assert.equal(dictionary.t.setFoldersFilterCount(4, 27), '4 / 27');
		assert.equal(dictionary.t.setEditorLabel, '直达行号编辑器');
		assert.equal(dictionary.t.setEditorAuto('Antigravity IDE'), '自动检测（Antigravity IDE）');
		assert.equal(dictionary.t.setEditorAuto(null), '自动检测（未找到）');
		assert.equal(dictionary.t.setUiScaleLabel, '界面缩放');
		assert.equal(dictionary.t.toastUiScale('120%'), '界面缩放 120%');
		assert.equal(dictionary.t.soUiZoom, '界面缩放');
		assert.equal(
			dictionary.t.esSearchHelp,
			'可搜文件名、文档代码正文与截图里的字；输入多个词会同时满足。'
		);
		assert.equal(dictionary.t.ocrStepBadge, '阶段 2 / 2');
		assert.equal(dictionary.t.fiTitleRebuild, '建库前预估');
		assert.equal(dictionary.t.esPhase1Badge, '阶段 1 / 2 · 建立文件名与文档正文索引');
		assert.equal(dictionary.t.esResetFilter, '改回全部类型');
		assert.equal(dictionary.t.previewPrevMatchHint, '上一处命中 · Alt+↑');
		assert.match(dictionary.t.fiWarnLargeOcr('1,200', 'cache'), /下方/);
		assert.doesNotMatch(dictionary.t.fiWarnLargeOcr('1,200', null), /上方/);
		assert.doesNotMatch(dictionary.t.mcpBeginnerNote, /不上传云端|全程离线/);
		assert.match(dictionary.t.mcpIntroDesc, /全程离线/);
		assert.doesNotMatch(dictionary.t.rpMaxTextFileMbHint, /上方/);
		assert.equal(dictionary.t.rpGroupLimits, '体积与行为');
		assert.equal(
			dictionary.t.rpRespectGitignoreHint,
			'跳过 .gitignore 忽略的文件；.dowseignore 始终生效且优先级更高。'
		);
		dictionary.initializeLanguage('en');
		assert.equal(dictionary.t.setTabGeneral, 'General');
		assert.equal(dictionary.t.setTabRules, 'Index & Rules');
		assert.equal(dictionary.t.setTabMcp, 'AI / MCP');
		assert.equal(dictionary.t.mcpPillSecurity, 'Read-only snapshot · Secret Firewall (.env / .ssh / keys)');
		assert.equal(dictionary.t.mcpCopyToml, 'Copy TOML');
		assert.equal(dictionary.t.esQuickDesktop, 'Desktop');
		assert.equal(dictionary.t.esIndexSummary('9,902', 27), '9,902 indexed items · 27 folders');
		assert.equal(dictionary.t.esIndexSummary('12', 1), '12 indexed items · 1 folder');
		assert.equal(dictionary.t.esManageFolders, 'Manage folders');
		assert.equal(dictionary.t.esNeedsRebuildTitle, 'Index needs rebuild.');
		assert.equal(dictionary.t.esRebuildAllFolders(27), 'Rebuild all 27 folders');
		assert.equal(dictionary.t.esRebuildAllFolders(1), 'Rebuild all 1 folder');
		assert.equal(dictionary.t.mcpCopied, 'Copied ✓');
		assert.equal(dictionary.t.scHide, 'Hide');
		assert.equal(dictionary.t.setEditorLabel, 'Line-jump editor');
		assert.equal(dictionary.t.setEditorAuto('VS Code'), 'Auto (VS Code)');
		assert.equal(dictionary.t.setEditorCustomNamed('Notepad++'), 'Custom (Notepad++)');
		assert.equal(dictionary.t.setUiScaleLabel, 'UI scale');
		assert.equal(dictionary.t.toastUiScale('120%'), 'UI scale 120%');
		assert.equal(dictionary.t.soUiZoom, 'UI zoom');
		assert.equal(dictionary.t.previewPrevMatchHint, 'Previous match · Alt+↑');
		assert.match(dictionary.t.fiWarnLargeOcr('1,200', 'cache'), /below/i);
		assert.doesNotMatch(dictionary.t.fiWarnLargeOcr('1,200', null), /above/i);
		assert.doesNotMatch(dictionary.t.mcpBeginnerNote, /cloud|offline/i);
		assert.match(dictionary.t.mcpIntroDesc, /offline/i);
		assert.doesNotMatch(dictionary.t.rpMaxTextFileMbHint, /above/i);
		assert.equal(dictionary.t.rpGroupLimits, 'Size & behavior');
		assert.equal(cached, 'en');
		dictionary.initializeLanguage('zh');
		assert.equal(dictionary.t.setTabGeneral, '通用');
		blocked = true;
		dictionary.initializeLanguage('en');
		assert.equal(dictionary.t.setTabGeneral, 'General');
		dictionary.initializeLanguage('auto');
		assert.equal(dictionary.t.setTabGeneral, '通用');
		globalThis.navigator.language = 'en-US';
		dictionary.initializeLanguage('auto');
		assert.equal(dictionary.t.setTabGeneral, 'General');
	} finally {
		if (savedNavigator) Object.defineProperty(globalThis, 'navigator', savedNavigator);
		else delete globalThis.navigator;
		if (savedStorage) Object.defineProperty(globalThis, 'localStorage', savedStorage);
		else delete globalThis.localStorage;
	}
});
