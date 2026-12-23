// Extrae de VSCODE_SRC solo los archivos que necesitan los builds de Obsidium hacia vendor/vscode.
// Las extensiones integradas se guardan ya empaquetadas: no las modificamos y sus dependencias de
// compilacion ocupan 700 MB. Requiere build-workbench y build-extensions hechos.
// Uso: bun port/tools/build/extract-vendor.mjs [--check]
import { $, Glob } from 'bun';
import * as esbuild from 'esbuild';
import {
	copyFileSync, cpSync, existsSync, globSync, mkdirSync,
	readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync,
} from 'node:fs';
import { builtinModules } from 'node:module';
import { dirname, isAbsolute, join, relative, resolve } from 'node:path';

const checkOnly = process.argv.includes('--check');
const repo = resolve(import.meta.dirname, '../../..');
const configured = process.env.VSCODE_SRC
	?? readFileSync(join(repo, '.cargo/config.toml'), 'utf8').match(/^VSCODE_SRC\s*=[^"\n]*"([^"]+)"/m)?.[1];
if (!configured) {
	throw new Error('No se encontro VSCODE_SRC en el entorno ni en .cargo/config.toml');
}
const src = resolve(repo, configured);
const target = join(repo, 'vendor/vscode');
const norm = p => (process.platform === 'win32' ? p.toLowerCase() : p);
const posix = p => p.replaceAll('\\', '/');
const isInside = (child, parent) => {
	const rel = relative(norm(parent), norm(child));
	return rel === '' || (!rel.startsWith('..') && !isAbsolute(rel));
};
if (isInside(target, src) || (existsSync(src) && existsSync(target) && isInside(realpathSync(target), realpathSync(src)))) {
	throw new Error(`Destino invalido (${target}): esta dentro del origen (${src})`);
}

const PLATFORM = `${process.platform}-${process.arch}`;
const json = path => JSON.parse(readFileSync(path, 'utf8'));
const builtins = new Set([...builtinModules, ...builtinModules.map(m => `node:${m}`)]);
const files = new Map();
const addFile = (rel, abs = join(src, rel)) => {
	if (existsSync(abs) && statSync(abs).isFile()) {
		files.set(posix(rel), abs);
	}
};

function addTree(dir, destPrefix, skipDir = () => false, skipFile = () => false, onFile) {
	if (!existsSync(dir)) {
		return;
	}
	for (const entry of readdirSync(dir, { withFileTypes: true })) {
		const full = join(dir, entry.name);
		const rel = destPrefix ? `${destPrefix}/${entry.name}` : entry.name;
		let isDir = entry.isDirectory();
		let real = full;
		if (entry.isSymbolicLink()) {
			if (!existsSync(full)) {
				continue;
			}
			real = realpathSync(full);
			isDir = statSync(real).isDirectory();
		}
		if (isDir) {
			if (!skipDir(entry.name, full, rel)) {
				addTree(real, rel, skipDir, skipFile, onFile);
			}
		} else if (!skipFile(entry.name, full, rel)) {
			files.set(rel, real);
			onFile?.(real, rel);
		}
	}
}

function resolvePkg(fromDir, name) {
	for (let dir = resolve(fromDir); ; dir = dirname(dir)) {
		const cand = join(dir, 'node_modules', name);
		if (existsSync(join(cand, 'package.json'))) {
			return realpathSync(cand);
		}
		if (norm(dir) === norm(src) || dirname(dir) === dir) {
			return null;
		}
	}
}

// Incluye hermanos en .pnpm/.../node_modules para capturar dependencias inyectadas por pnpm.
function directDeps(realPkg, pkgName) {
	const deps = new Map();
	const pkg = json(join(realPkg, 'package.json'));
	for (const name of Object.keys({ ...pkg.dependencies, ...pkg.optionalDependencies, ...pkg.peerDependencies })) {
		const found = resolvePkg(realPkg, name);
		if (found) {
			deps.set(name, found);
		}
	}
	if (posix(realPkg).includes('/node_modules/.pnpm/')) {
		const nm = pkgName.startsWith('@') ? dirname(dirname(realPkg)) : dirname(realPkg);
		for (const entry of readdirSync(nm, { withFileTypes: true })) {
			if (entry.name.startsWith('.')) {
				continue;
			}
			const list = entry.name.startsWith('@')
				? readdirSync(join(nm, entry.name)).map(n => `${entry.name}/${n}`)
				: [entry.name];
			for (const name of list) {
				const cand = join(nm, name);
				if (name !== pkgName && !deps.has(name) && existsSync(join(cand, 'package.json'))) {
					deps.set(name, realpathSync(cand));
				}
			}
		}
	}
	return deps;
}

function addPkg(realPkg, pkgName, destNM, placed, ancestors = [], stack = new Set()) {
	if (stack.has(realPkg) || placed.get(pkgName) === realPkg) {
		return;
	}
	const destPkg = `${destNM}/${pkgName}`;
	placed.set(pkgName, realPkg);
	addTree(realPkg, destPkg, (name, _full, rel) => name === '.bin' || (/ripgrep-universal\/bin\/./.test(rel) && !rel.endsWith(PLATFORM)), name => name.endsWith('.map'));
	const nextStack = new Set(stack);
	nextStack.add(realPkg);
	const nested = new Map();
	for (const [dep, depReal] of directDeps(realPkg, pkgName)) {
		if (placed.get(dep) === depReal) {
			continue;
		}
		if (!placed.has(dep)) {
			if (!ancestors.some(a => a.get(dep) === depReal)) {
				addPkg(depReal, dep, destNM, placed, ancestors, nextStack);
			}
		} else {
			addPkg(depReal, dep, `${destPkg}/node_modules`, nested, [placed, ...ancestors], nextStack);
		}
	}
}

const wbEntries = [
	'vs/code/browser/workbench/workbench',
	'vs/editor/common/services/editorWebWorkerMain',
	'vs/workbench/api/worker/extensionHostWorkerMain',
	'vs/workbench/contrib/notebook/common/services/notebookWebWorkerMain',
	'vs/workbench/services/languageDetection/browser/languageDetectionWebWorkerMain',
	'vs/workbench/services/search/worker/localFileSearchMain',
	'vs/workbench/contrib/output/common/outputLinkComputerMain',
	'vs/workbench/services/textMate/browser/backgroundTokenization/worker/textMateTokenizationWorker.workerMain',
	'vs/workbench/services/keybinding/browser/keyboardLayouts/layout.contribution.linux',
	'vs/workbench/services/keybinding/browser/keyboardLayouts/layout.contribution.darwin',
	'vs/workbench/services/keybinding/browser/keyboardLayouts/layout.contribution.win',
];
const baseEsbuild = {
	bundle: true, write: false, metafile: true, format: 'esm', target: ['es2024'],
	packages: 'external', logLevel: 'warning', nodePaths: [join(src, 'node_modules')],
	tsconfigRaw: { compilerOptions: { experimentalDecorators: true, useDefineForClassFields: false } },
};

async function analyzeWorkbench() {
	const result = await esbuild.build({
		...baseEsbuild,
		entryPoints: wbEntries.map(e => ({ in: join(src, 'src', `${e}.ts`), out: e })),
		outdir: join(repo, '.tmp-wb-meta'), absWorkingDir: src, platform: 'neutral', treeShaking: true,
		loader: { '.ttf': 'file', '.svg': 'file', '.png': 'file', '.sh': 'file' },
		plugins: [{
			name: 'wb-meta',
			setup(build) {
				const codicon = join(src, 'node_modules/@vscode/codicons/dist/codicon.ttf');
				build.onResolve({ filter: /codicon\.ttf$/ }, () => ({ path: codicon }));
				build.onLoad({ filter: /[\\/]code-icon\.svg$/ }, () => ({ contents: '<svg/>', loader: 'file' }));
			},
		}],
	});
	return result.metafile;
}

async function analyzeExthost() {
	const tmp = join(repo, '.tmp-vendor');
	const patched = new Set();
	try {
		rmSync(tmp, { recursive: true, force: true });
		mkdirSync(tmp, { recursive: true });
		cpSync(join(src, 'src'), join(tmp, 'src'), { recursive: true });
		for (const patch of [...new Glob('port/patches/src-*.patch').scanSync({ cwd: repo })].sort()) {
			const absPatch = resolve(repo, patch);
			for (const [, rel] of readFileSync(absPatch, 'utf8').matchAll(/^(?:---|\+\+\+) [ab]\/([^\t\r\n]+)/gm)) {
				patched.add(rel);
			}
			await $`patch -s -p1 -d ${tmp} -i ${absPatch}`;
		}
		const result = await esbuild.build({
			...baseEsbuild,
			entryPoints: ['bootstrap-exthost.ts', 'vs/base/node/uncFsGuard.ts'].map(path => join(tmp, 'src', path)),
			outdir: join(tmp, 'out'), absWorkingDir: tmp, platform: 'node',
			plugins: [{
				name: 'eh-meta',
				setup(build) {
					build.onResolve({ filter: /^@vscode\/spdlog$/ }, () => ({ path: resolve(repo, 'port/tools/build/modules/spdlog.mjs') }));
				},
			}],
		});
		return { meta: result.metafile, patched, tmp };
	} finally {
		rmSync(tmp, { recursive: true, force: true });
	}
}

const [wbMeta, eh] = await Promise.all([analyzeWorkbench(), analyzeExthost()]);
const rootPkgs = new Set([
	'@vscode/codicons', 'vscode-oniguruma', 'vscode-textmate', '@vscode/iconv-lite-umd', '@vscode/diff',
	'@vscode/tree-sitter-wasm', '@vscode/vscode-languagedetection', '@xterm/xterm', 'jschardet', 'katex', 'tas-client',
	...['clipboard', 'image', 'ligatures', 'progress', 'search', 'serialize', 'unicode11', 'webgl'].map(n => `@xterm/addon-${n}`),
]);
for (const [meta, base] of [[wbMeta, src], [eh.meta, eh.tmp]]) {
	for (const input of Object.keys(meta.inputs)) {
		if (/^[a-z-]+:/i.test(input) && !/^[a-z]:[\\/]/i.test(input)) {
			continue;
		}
		const abs = resolve(base, input);
		if (isInside(abs, base)) {
			const rel = posix(relative(base, abs));
			if (rel.startsWith('src/')) {
				addFile(rel);
			}
		}
	}
	for (const out of Object.values(meta.outputs)) {
		for (const imp of out.imports) {
			if (imp.external && !builtins.has(imp.path) && !imp.path.startsWith('.') && !isAbsolute(imp.path)) {
				const parts = imp.path.split('/');
				rootPkgs.add(imp.path.startsWith('@') ? `${parts[0]}/${parts[1]}` : parts[0]);
			}
		}
	}
}
for (const rel of eh.patched) {
	addFile(rel);
}
for (const rel of ['package.json', 'product.json', 'LICENSE.txt', 'ThirdPartyNotices.txt',
	// Los decoradores se compilan segun el tsconfig.
	'src/tsconfig.json', 'src/tsconfig.base.json']) {
	addFile(rel);
}
// Recursos que build-workbench.mjs copia directamente desde src/.
for (const pattern of [
	'vs/editor/common/languages/{highlights,injections}/*.scm',
	'vs/workbench/services/extensions/worker/webWorkerExtensionHostIframe.html',
	'vs/workbench/contrib/webview/browser/pre/*.{html,js}',
	'vs/platform/accessibilitySignal/browser/media/*.mp3',
	'vs/workbench/contrib/extensions/browser/media/*.{svg,png}',
	'vs/workbench/services/extensionManagement/common/media/*.{svg,png}',
	'vs/workbench/contrib/welcomeGettingStarted/common/media/**/*.{svg,png}',
]) {
	for (const file of globSync(pattern, { cwd: join(src, 'src') })) {
		addFile(`src/${file}`);
	}
}
const rootPlaced = new Map();
for (const pkg of [...rootPkgs].sort()) {
	const found = resolvePkg(src, pkg);
	if (found) {
		addPkg(found, pkg, 'node_modules', rootPlaced);
	}
}
const extensions = join(repo, 'out-workbench/extensions');
if (!existsSync(join(extensions, 'git/dist/main.js'))) {
	throw new Error('Falta out-workbench/extensions: ejecuta antes build-workbench y build-extensions');
}
addTree(extensions, 'extensions');

function readGitCommit() {
	const head = join(src, '.git/HEAD');
	if (!existsSync(head)) {
		return null;
	}
	const text = readFileSync(head, 'utf8').trim();
	if (!text.startsWith('ref:')) {
		return text;
	}
	const ref = text.slice(4).trim();
	const refFile = join(src, '.git', ref);
	if (existsSync(refFile)) {
		return readFileSync(refFile, 'utf8').trim();
	}
	const packed = join(src, '.git/packed-refs');
	return existsSync(packed) ? readFileSync(packed, 'utf8').match(new RegExp(`^([0-9a-f]+)\\s+${ref}$`, 'm'))?.[1] ?? null : null;
}

const bucketOf = rel => {
	const p = rel.split('/');
	if (p[0] === 'node_modules') {
		return p[1]?.startsWith('@') ? p.slice(0, 3).join('/') : p.slice(0, 2).join('/');
	}
	if (p[0] === 'extensions' && p[1] === 'node_modules') {
		return p[2]?.startsWith('@') ? p.slice(0, 4).join('/') : p.slice(0, 3).join('/');
	}
	if (p[0] === 'extensions') {
		return p.slice(0, 2).join('/');
	}
	return p[0] === 'src' && p[1] === 'vs' ? p.slice(0, 3).join('/') : p.slice(0, 2).join('/');
};

let totalBytes = 0;
const byTopLevel = {};
const buckets = new Map();
for (const [rel, abs] of files) {
	const size = statSync(abs).size;
	totalBytes += size;
	const top = rel.includes('/') ? rel.split('/')[0] : '(root)';
	byTopLevel[top] ??= { files: 0, bytes: 0 };
	byTopLevel[top].files++;
	byTopLevel[top].bytes += size;
	const bucket = bucketOf(rel);
	const entry = buckets.get(bucket) ?? { files: 0, bytes: 0 };
	entry.files++;
	entry.bytes += size;
	buckets.set(bucket, entry);
}

const manifest = {
	version: json(join(src, 'package.json')).version,
	commit: readGitCommit(),
	fileCount: files.size,
	bytes: totalBytes,
	byTopLevel,
};

if (!checkOnly) {
	rmSync(target, { recursive: true, force: true });
	const made = new Set();
	for (const [rel, abs] of files) {
		const dest = join(target, rel);
		const dir = dirname(dest);
		if (!made.has(dir)) {
			mkdirSync(dir, { recursive: true });
			made.add(dir);
		}
		copyFileSync(abs, dest);
	}
	writeFileSync(join(target, 'MANIFEST.json'), JSON.stringify(manifest, null, '\t'));
}

const mb = b => `${(b / 1048576).toFixed(2)} MB`;
console.log(`${checkOnly ? '[check]' : '[escrito]'} VS Code ${manifest.version} (${manifest.commit?.slice(0, 10) ?? 'sin-commit'}) -> ${target}`);
for (const [top, info] of Object.entries(byTopLevel).sort((a, b) => b[1].bytes - a[1].bytes)) {
	console.log(`  ${top.padEnd(14)} ${String(info.files).padStart(6)} archivos  ${mb(info.bytes).padStart(10)}`);
}
console.log(`Total: ${files.size} archivos, ${mb(totalBytes)}`);
console.log('15 entradas mas grandes:');
for (const [name, info] of [...buckets.entries()].sort((a, b) => b[1].bytes - a[1].bytes).slice(0, 15)) {
	console.log(`  ${mb(info.bytes).padStart(10)}  (${String(info.files).padStart(5)} arch)  ${name}`);
}
