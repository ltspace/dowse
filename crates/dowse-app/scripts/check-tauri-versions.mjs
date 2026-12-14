import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

/**
 * Parse all `[[package]]` entries from a Cargo.lock string into `Map<name, version[]>`.
 * @param {string} cargoLockText
 * @returns {Map<string, string[]>}
 */
export function parseCargoLockVersions(cargoLockText) {
	const versionsByCrate = new Map();
	const blocks = `\n${cargoLockText}`.split(/\r?\n\[\[package\]\]\r?\n/).slice(1);
	for (const block of blocks) {
		const nameMatch = block.match(/^name\s*=\s*"([^"]+)"/m);
		const versionMatch = block.match(/^version\s*=\s*"([^"]+)"/m);
		if (!nameMatch || !versionMatch) continue;
		const [, name] = nameMatch;
		const [, version] = versionMatch;
		const list = versionsByCrate.get(name) ?? [];
		if (!list.includes(version)) list.push(version);
		versionsByCrate.set(name, list);
	}
	return versionsByCrate;
}

/**
 * @param {string} version
 */
export function parseMajorMinor(version) {
	const match = /^(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$/.exec(String(version).trim());
	if (!match) return null;
	return {
		major: Number(match[1]),
		minor: Number(match[2]),
		patch: Number(match[3]),
		majorMinor: `${match[1]}.${match[2]}`
	};
}

/**
 * Map an `@tauri-apps/*` npm package to its paired Rust crate in Cargo.lock.
 * `tauri build` requires `@tauri-apps/api`, `@tauri-apps/cli`, and every installed
 * `@tauri-apps/plugin-<name>` to share the same `major.minor` as their Rust counterparts.
 *
 * @param {string} npmName
 * @returns {string | null}
 */
export function mapNpmToRustCrate(npmName) {
	if (npmName === '@tauri-apps/api' || npmName === '@tauri-apps/cli') {
		return 'tauri';
	}
	const pluginPrefix = '@tauri-apps/plugin-';
	if (npmName.startsWith(pluginPrefix)) {
		return `tauri-plugin-${npmName.slice(pluginPrefix.length)}`;
	}
	return null;
}

/**
 * Verify `major.minor` alignment between Cargo.lock and crates/dowse-app/package-lock.json
 * for all Tauri core & plugin packages declared in package.json.
 *
 * @param {{
 *   cargoLockText: string,
 *   packageJson: { dependencies?: Record<string, string>, devDependencies?: Record<string, string> },
 *   packageLock: { packages?: Record<string, { version?: string, dependencies?: Record<string, string>, devDependencies?: Record<string, string> }> }
 * }} inputs
 */
export function checkTauriVersionAlignment({ cargoLockText, packageJson, packageLock }) {
	const cargoVersions = parseCargoLockVersions(cargoLockText);
	const declared = {
		...packageJson.dependencies,
		...packageJson.devDependencies
	};
	const lockRoot = packageLock.packages?.[''] ?? {};
	const lockRootSpecs = {
		...lockRoot.dependencies,
		...lockRoot.devDependencies
	};

	const pairs = [];
	const errors = [];

	for (const npmName of Object.keys(declared).sort()) {
		const rustCrate = mapNpmToRustCrate(npmName);
		if (!rustCrate) continue;

		if (lockRootSpecs[npmName] !== declared[npmName]) {
			errors.push(
				`package-lock.json root specifier for ${npmName} (${lockRootSpecs[npmName] ?? 'missing'}) does not match package.json (${declared[npmName]}).`
			);
		}

		const npmLocked = packageLock.packages?.[`node_modules/${npmName}`]?.version;
		if (!npmLocked) {
			errors.push(`Missing locked version for ${npmName} in crates/dowse-app/package-lock.json.`);
			continue;
		}

		const rustLockedList = cargoVersions.get(rustCrate) ?? [];
		if (rustLockedList.length === 0) {
			errors.push(
				`Missing Rust crate "${rustCrate}" in Cargo.lock (paired with ${npmName}@${npmLocked}).`
			);
			continue;
		}
		if (rustLockedList.length > 1) {
			errors.push(
				`Multiple versions of Rust crate "${rustCrate}" found in Cargo.lock (${rustLockedList.join(', ')}).`
			);
			continue;
		}

		const [rustLocked] = rustLockedList;
		const npmParsed = parseMajorMinor(npmLocked);
		const rustParsed = parseMajorMinor(rustLocked);
		if (!npmParsed || !rustParsed) {
			errors.push(
				`Could not parse semver for ${rustCrate}@${rustLocked} or ${npmName}@${npmLocked}.`
			);
			continue;
		}

		pairs.push({
			rustCrate,
			rustVersion: rustLocked,
			npmName,
			npmVersion: npmLocked,
			majorMinor: rustParsed.majorMinor
		});

		if (rustParsed.majorMinor !== npmParsed.majorMinor) {
			errors.push(
				`Tauri minor version mismatch: Rust ${rustCrate}@${rustLocked} (${rustParsed.majorMinor}) !== npm ${npmName}@${npmLocked} (${npmParsed.majorMinor}). Keep Cargo.lock and crates/dowse-app/package-lock.json on the same major.minor before merging or releasing.`
			);
		}
	}

	return { ok: errors.length === 0, pairs, errors };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
	const appDir = resolve(import.meta.dirname, '..');
	const repoRoot = resolve(appDir, '..', '..');
	const cargoLockText = readFileSync(resolve(repoRoot, 'Cargo.lock'), 'utf8');
	const packageJson = JSON.parse(readFileSync(resolve(appDir, 'package.json'), 'utf8'));
	const packageLock = JSON.parse(readFileSync(resolve(appDir, 'package-lock.json'), 'utf8'));

	const result = checkTauriVersionAlignment({ cargoLockText, packageJson, packageLock });
	for (const pair of result.pairs) {
		console.log(
			`[tauri-align] ${pair.rustCrate}@${pair.rustVersion} <-> ${pair.npmName}@${pair.npmVersion}`
		);
	}
	if (!result.ok) {
		for (const err of result.errors) {
			console.error(`[tauri-align] ERROR: ${err}`);
		}
		process.exit(1);
	}
	console.log(`[tauri-align] OK (${result.pairs.length} Tauri Rust/npm pairs aligned).`);
}
