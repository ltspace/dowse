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

/**
 * Extract `version = "..."` (or `version.workspace = true`) from a specific TOML section
 * such as `[package]` or `[workspace.package]`, ignoring unrelated sections like `[dependencies]`.
 *
 * @param {string} cargoTomlText
 * @param {'package' | 'workspace.package'} [sectionName]
 * @param {string | null} [workspaceVersion]
 * @returns {string | null}
 */
export function parseCargoSectionVersion(
	cargoTomlText,
	sectionName = 'package',
	workspaceVersion = null
) {
	if (typeof cargoTomlText !== 'string') return null;
	const escapedSection = sectionName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
	const headerRe = new RegExp(`^\\[${escapedSection}\\]\\s*(?:#.*)?$`, 'm');
	const headerMatch = headerRe.exec(cargoTomlText);
	if (!headerMatch) return null;

	const afterHeader = cargoTomlText.slice(headerMatch.index + headerMatch[0].length);
	const nextSectionIdx = afterHeader.search(/^\s*\[/m);
	const sectionBody = nextSectionIdx === -1 ? afterHeader : afterHeader.slice(0, nextSectionIdx);

	const literalMatch = sectionBody.match(/^\s*version\s*=\s*"([^"]+)"/m);
	if (literalMatch) return literalMatch[1].trim();

	if (/^\s*version\.workspace\s*=\s*true\b/m.test(sectionBody)) {
		return workspaceVersion;
	}
	return null;
}

/**
 * Verify strict application version equality across all repository manifests:
 * - root `Cargo.toml` (`[workspace.package].version`, when declared) or `crates/dowse/Cargo.toml`
 * - `crates/dowse-app/src-tauri/Cargo.toml`
 * - `crates/dowse-app/src-tauri/tauri.conf.json`
 * - `crates/dowse-app/package.json`
 * - `server.json` (top-level `version` and every `packages[].version`)
 * - `integrations/mcpb/manifest.json`
 *
 * @param {{
 *   rootCargoTomlText?: string,
 *   cliCargoTomlText: string,
 *   appCargoTomlText: string,
 *   tauriConf: { version?: string },
 *   packageJson: { version?: string },
 *   serverJson: { version?: string, packages?: Array<{ identifier?: string, version?: string }> },
 *   mcpbManifest: { version?: string }
 * }} inputs
 */
export function checkAppVersionAlignment({
	rootCargoTomlText = '',
	cliCargoTomlText,
	appCargoTomlText,
	tauriConf,
	packageJson,
	serverJson,
	mcpbManifest
}) {
	const workspaceVersion = parseCargoSectionVersion(rootCargoTomlText, 'workspace.package', null);
	const cliVersion = parseCargoSectionVersion(cliCargoTomlText, 'package', workspaceVersion);
	const appCargoVersion = parseCargoSectionVersion(appCargoTomlText, 'package', workspaceVersion);

	/** @type {Array<{ source: string, version: string | null }>} */
	const entries = [];
	if (workspaceVersion !== null) {
		entries.push({ source: 'Cargo.toml ([workspace.package])', version: workspaceVersion });
	}
	entries.push(
		{ source: 'crates/dowse/Cargo.toml', version: cliVersion },
		{ source: 'crates/dowse-app/src-tauri/Cargo.toml', version: appCargoVersion },
		{
			source: 'crates/dowse-app/src-tauri/tauri.conf.json',
			version: typeof tauriConf?.version === 'string' ? tauriConf.version.trim() : null
		},
		{
			source: 'crates/dowse-app/package.json',
			version: typeof packageJson?.version === 'string' ? packageJson.version.trim() : null
		},
		{
			source: 'server.json (version)',
			version: typeof serverJson?.version === 'string' ? serverJson.version.trim() : null
		}
	);

	const serverPackages = Array.isArray(serverJson?.packages) ? serverJson.packages : [];
	const errors = [];
	if (serverPackages.length === 0) {
		errors.push('Missing packages[] array in server.json.');
	} else {
		serverPackages.forEach((pkg, idx) => {
			const label = pkg?.identifier ? `${pkg.identifier}` : `#${idx}`;
			entries.push({
				source: `server.json (packages[${idx}:${label}].version)`,
				version: typeof pkg?.version === 'string' ? pkg.version.trim() : null
			});
		});
	}

	entries.push({
		source: 'integrations/mcpb/manifest.json',
		version: typeof mcpbManifest?.version === 'string' ? mcpbManifest.version.trim() : null
	});

	const canonicalSource =
		workspaceVersion !== null ? 'Cargo.toml ([workspace.package])' : 'crates/dowse/Cargo.toml';
	const canonicalVersion = workspaceVersion ?? cliVersion;

	if (!canonicalVersion || !parseMajorMinor(canonicalVersion)) {
		errors.push(
			`Missing or invalid canonical semver version in ${canonicalSource} (${canonicalVersion ?? 'missing'}).`
		);
		return { ok: false, version: canonicalVersion, entries, errors };
	}

	for (const entry of entries) {
		if (!entry.version) {
			errors.push(`Missing version in ${entry.source} (expected ${canonicalVersion}).`);
		} else if (entry.version !== canonicalVersion) {
			errors.push(
				`Application version mismatch: ${entry.source} has "${entry.version}", expected "${canonicalVersion}" (from ${canonicalSource}).`
			);
		}
	}

	return {
		ok: errors.length === 0,
		version: canonicalVersion,
		entries,
		errors
	};
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
	const appDir = resolve(import.meta.dirname, '..');
	const repoRoot = resolve(appDir, '..', '..');
	const cargoLockText = readFileSync(resolve(repoRoot, 'Cargo.lock'), 'utf8');
	const rootCargoTomlText = readFileSync(resolve(repoRoot, 'Cargo.toml'), 'utf8');
	const cliCargoTomlText = readFileSync(resolve(repoRoot, 'crates/dowse/Cargo.toml'), 'utf8');
	const appCargoTomlText = readFileSync(
		resolve(appDir, 'src-tauri/Cargo.toml'),
		'utf8'
	);
	const tauriConf = JSON.parse(
		readFileSync(resolve(appDir, 'src-tauri/tauri.conf.json'), 'utf8')
	);
	const packageJson = JSON.parse(readFileSync(resolve(appDir, 'package.json'), 'utf8'));
	const packageLock = JSON.parse(readFileSync(resolve(appDir, 'package-lock.json'), 'utf8'));
	const serverJson = JSON.parse(readFileSync(resolve(repoRoot, 'server.json'), 'utf8'));
	const mcpbManifest = JSON.parse(
		readFileSync(resolve(repoRoot, 'integrations/mcpb/manifest.json'), 'utf8')
	);

	const result = checkTauriVersionAlignment({ cargoLockText, packageJson, packageLock });
	for (const pair of result.pairs) {
		console.log(
			`[tauri-align] ${pair.rustCrate}@${pair.rustVersion} <-> ${pair.npmName}@${pair.npmVersion}`
		);
	}

	const appVersionResult = checkAppVersionAlignment({
		rootCargoTomlText,
		cliCargoTomlText,
		appCargoTomlText,
		tauriConf,
		packageJson,
		serverJson,
		mcpbManifest
	});
	for (const entry of appVersionResult.entries) {
		console.log(`[app-version] ${entry.source} = ${entry.version ?? 'missing'}`);
	}

	const allErrors = [...result.errors, ...appVersionResult.errors];
	if (allErrors.length > 0) {
		for (const err of allErrors) {
			console.error(`[version-check] ERROR: ${err}`);
		}
		process.exit(1);
	}
	console.log(
		`[tauri-align] OK (${result.pairs.length} Tauri Rust/npm pairs aligned; ${appVersionResult.entries.length} app manifests at v${appVersionResult.version}).`
	);
}
