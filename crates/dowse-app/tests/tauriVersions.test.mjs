import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import {
	checkAppVersionAlignment,
	checkTauriVersionAlignment,
	parseCargoSectionVersion
} from '../scripts/check-tauri-versions.mjs';

test('workspace Cargo.lock and package-lock.json keep all Tauri minor versions aligned', () => {
	const cargoLockText = readFileSync(new URL('../../../Cargo.lock', import.meta.url), 'utf8');
	const packageJson = JSON.parse(
		readFileSync(new URL('../package.json', import.meta.url), 'utf8')
	);
	const packageLock = JSON.parse(
		readFileSync(new URL('../package-lock.json', import.meta.url), 'utf8')
	);

	const result = checkTauriVersionAlignment({ cargoLockText, packageJson, packageLock });
	assert.deepEqual(result.errors, []);
	assert.equal(result.ok, true);
	assert.ok(result.pairs.length >= 4);
});

test('checkTauriVersionAlignment allows patch differences but rejects Rust/npm minor drift', () => {
	const cargoLockText = [
		'[[package]]',
		'name = "tauri"',
		'version = "2.12.7"',
		'',
		'[[package]]',
		'name = "tauri-plugin-dialog"',
		'version = "2.8.4"',
		'',
		'[[package]]',
		'name = "tauri-plugin-opener"',
		'version = "2.7.3"'
	].join('\n');

	const packageJson = {
		dependencies: {
			'@tauri-apps/api': '~2.12.5',
			'@tauri-apps/plugin-dialog': '~2.8.4',
			'@tauri-apps/plugin-opener': '~2.7.3'
		},
		devDependencies: {
			'@tauri-apps/cli': '~2.12.6'
		}
	};

	const alignedLock = {
		packages: {
			'': { ...packageJson },
			'node_modules/@tauri-apps/api': { version: '2.12.5' },
			'node_modules/@tauri-apps/cli': { version: '2.12.6' },
			'node_modules/@tauri-apps/plugin-dialog': { version: '2.8.4' },
			'node_modules/@tauri-apps/plugin-opener': { version: '2.7.3' }
		}
	};

	assert.equal(
		checkTauriVersionAlignment({ cargoLockText, packageJson, packageLock: alignedLock }).ok,
		true
	);

	// Reproduces PR #104: npm bumped @tauri-apps/api to 2.13.0 while Cargo remained on tauri 2.12.7.
	const driftedApiLock = structuredClone(alignedLock);
	driftedApiLock.packages['node_modules/@tauri-apps/api'].version = '2.13.0';
	const driftedApi = checkTauriVersionAlignment({
		cargoLockText,
		packageJson,
		packageLock: driftedApiLock
	});
	assert.equal(driftedApi.ok, false);
	assert.equal(driftedApi.errors.length, 1);
	assert.match(driftedApi.errors[0], /tauri@2\.12\.7.*@tauri-apps\/api@2\.13\.0/);

	// Reproduces v1.3.0 release failure: tauri-plugin-opener 2.7.3 vs @tauri-apps/plugin-opener 2.6.0.
	const driftedPluginLock = structuredClone(alignedLock);
	driftedPluginLock.packages['node_modules/@tauri-apps/plugin-opener'].version = '2.6.0';
	const driftedPlugin = checkTauriVersionAlignment({
		cargoLockText,
		packageJson,
		packageLock: driftedPluginLock
	});
	assert.equal(driftedPlugin.ok, false);
	assert.equal(driftedPlugin.errors.length, 1);
	assert.match(
		driftedPlugin.errors[0],
		/tauri-plugin-opener@2\.7\.3.*@tauri-apps\/plugin-opener@2\.6\.0/
	);
});

test('workspace app manifests (Cargo.toml, tauri.conf.json, package.json, server.json, mcpb/manifest.json) share identical version and declare MCPB prompts', () => {
	const rootCargoTomlText = readFileSync(new URL('../../../Cargo.toml', import.meta.url), 'utf8');
	const cliCargoTomlText = readFileSync(
		new URL('../../dowse/Cargo.toml', import.meta.url),
		'utf8'
	);
	const appCargoTomlText = readFileSync(
		new URL('../src-tauri/Cargo.toml', import.meta.url),
		'utf8'
	);
	const tauriConf = JSON.parse(
		readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8')
	);
	const packageJson = JSON.parse(
		readFileSync(new URL('../package.json', import.meta.url), 'utf8')
	);
	const serverJson = JSON.parse(
		readFileSync(new URL('../../../server.json', import.meta.url), 'utf8')
	);
	const mcpbManifest = JSON.parse(
		readFileSync(new URL('../../../integrations/mcpb/manifest.json', import.meta.url), 'utf8')
	);

	const result = checkAppVersionAlignment({
		rootCargoTomlText,
		cliCargoTomlText,
		appCargoTomlText,
		tauriConf,
		packageJson,
		serverJson,
		mcpbManifest
	});
	assert.deepEqual(result.errors, []);
	assert.equal(result.ok, true);
	assert.equal(result.version, packageJson.version);
	assert.ok(result.entries.length >= 7);

	const promptNames = (mcpbManifest.prompts ?? []).map((p) => p.name);
	assert.deepEqual(promptNames, [
		'inspect-latest-screenshot',
		'weekly-work-digest',
		'deep-doc-research'
	]);
	for (const prompt of mcpbManifest.prompts) {
		assert.equal(typeof prompt.description, 'string');
		assert.ok(prompt.description.length > 0);
		assert.ok(Array.isArray(prompt.arguments) && prompt.arguments.length > 0);
		assert.ok(prompt.arguments.every((arg) => typeof arg === 'string' && arg.length > 0));
		assert.equal(typeof prompt.text, 'string');
		assert.ok(prompt.text.length > 0);
	}
});

test('checkAppVersionAlignment detects version drift across every manifest and supports workspace.package inheritance', () => {
	const baseInputs = {
		rootCargoTomlText: '[workspace]\nmembers = ["crates/dowse"]\n\n[workspace.package]\nedition = "2024"\n',
		cliCargoTomlText: '[package]\nname = "dowse"\nversion = "1.5.2"\n\n[dependencies]\nzip = { version = "9.9.0" }\n',
		appCargoTomlText: '[package]\nname = "dowse-app"\nversion = "1.5.2"\n\n[dependencies]\ntauri = { version = "2" }\n',
		tauriConf: { version: '1.5.2' },
		packageJson: { version: '1.5.2' },
		serverJson: {
			version: '1.5.2',
			packages: [{ identifier: 'dowse', version: '1.5.2' }]
		},
		mcpbManifest: { version: '1.5.2' }
	};

	assert.equal(
		parseCargoSectionVersion(baseInputs.cliCargoTomlText, 'package'),
		'1.5.2'
	);
	assert.equal(checkAppVersionAlignment(baseInputs).ok, true);

	// Drift in src-tauri/Cargo.toml
	const driftedAppCargo = checkAppVersionAlignment({
		...baseInputs,
		appCargoTomlText: '[package]\nname = "dowse-app"\nversion = "1.5.1"\n'
	});
	assert.equal(driftedAppCargo.ok, false);
	assert.match(driftedAppCargo.errors[0], /crates\/dowse-app\/src-tauri\/Cargo\.toml.*"1\.5\.1"/);

	// Drift in tauri.conf.json
	const driftedTauriConf = checkAppVersionAlignment({
		...baseInputs,
		tauriConf: { version: '1.5.3' }
	});
	assert.equal(driftedTauriConf.ok, false);
	assert.match(driftedTauriConf.errors[0], /tauri\.conf\.json.*"1\.5\.3"/);

	// Drift in package.json
	const driftedPkg = checkAppVersionAlignment({
		...baseInputs,
		packageJson: { version: '1.4.0' }
	});
	assert.equal(driftedPkg.ok, false);
	assert.match(driftedPkg.errors[0], /crates\/dowse-app\/package\.json.*"1\.4\.0"/);

	// Drift in server.json top-level and packages[].version
	const driftedServer = checkAppVersionAlignment({
		...baseInputs,
		serverJson: {
			version: '1.5.1',
			packages: [{ identifier: 'dowse', version: '1.5.0' }]
		}
	});
	assert.equal(driftedServer.ok, false);
	assert.equal(driftedServer.errors.length, 2);
	assert.match(driftedServer.errors[0], /server\.json \(version\).*"1\.5\.1"/);
	assert.match(driftedServer.errors[1], /server\.json \(packages\[0:dowse\]\.version\).*"1\.5\.0"/);

	// Drift in integrations/mcpb/manifest.json
	const driftedMcpb = checkAppVersionAlignment({
		...baseInputs,
		mcpbManifest: { version: '1.5.0' }
	});
	assert.equal(driftedMcpb.ok, false);
	assert.match(driftedMcpb.errors[0], /integrations\/mcpb\/manifest\.json.*"1\.5\.0"/);

	// Root [workspace.package] version inheritance & drift detection
	const inheritedOk = checkAppVersionAlignment({
		...baseInputs,
		rootCargoTomlText: '[workspace.package]\nversion = "1.5.2"\n',
		cliCargoTomlText: '[package]\nname = "dowse"\nversion.workspace = true\n',
		appCargoTomlText: '[package]\nname = "dowse-app"\nversion.workspace = true\n'
	});
	assert.equal(inheritedOk.ok, true);
	assert.equal(inheritedOk.version, '1.5.2');
});
