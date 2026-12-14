import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { checkTauriVersionAlignment } from '../scripts/check-tauri-versions.mjs';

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
