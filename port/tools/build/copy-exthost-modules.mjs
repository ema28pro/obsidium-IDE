// Copia a `out-exthost/node_modules` los paquetes que el extension host carga al ejecutarse, solo para esta plataforma.
// Antes era un enlace al arbol de VS Code: en otra PC las extensiones no arrancaban.
// Uso: bun port/tools/build/copy-exthost-modules.mjs [carpeta out-exthost]
import { cpSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, unlinkSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const src = resolve(repo, process.env.VSCODE_SRC ?? 'vendor/vscode');
const target = join(resolve(repo, process.argv[2] ?? 'out-exthost'), 'node_modules');
const platform = `${process.platform}-${process.arch}`;

const roots = [
	// Los que importa `bootstrap-exthost.js`.
	'@vscode/proxy-agent', '@vscode/windows-process-tree', '@vscode/iconv-lite-umd', 'jschardet',
	'http-proxy-agent', 'https-proxy-agent', 'kerberos', 'minimist', 'undici',
	// El que lanza el servidor para buscar (search.rs).
	'@vscode/ripgrep-universal',
	// Los que las extensiones buscan en `vscode.env.appRoot`.
	'node-pty', 'vscode-textmate', 'vscode-oniguruma',
];
// Solo sirven para instalar o compilar el paquete.
const installOnly = new Set(['prebuild-install', 'node-addon-api', 'node-gyp', 'node-gyp-build', 'nan']);

const wanted = (root, path) => {
	const inside = relative(root, path).replaceAll('\\', '/');
	if (inside === '') {
		return true;
	}
	if (/(^|\/)(node_modules|test|tests|\.github|\.vscode|obj|obj\.target|deps|third_party|typings)$/.test(inside)) {
		return false;
	}
	if (/\.(map|pdb|ts|mts|cts|cc|cpp|h|hpp|gyp|gypi|lib|exp|iobj|ipdb|vcxproj|filters|sln|tlog|lastbuildstate|recipe|log)$/.test(inside)) {
		return false;
	}
	const native = inside.match(/^(?:bin|prebuilds)\/([a-z0-9]+-[a-z0-9]+)(?:\/|$)/);
	return !native || native[1] === platform;
};
const find = (name, from) => {
	for (let dir = from; ; dir = dirname(dir)) {
		const path = join(dir, 'node_modules', name);
		if (existsSync(join(path, 'package.json'))) {
			return realpathSync(path);
		}
		if (dirname(dir) === dir) {
			return undefined;
		}
	}
};

if (existsSync(target) || lstatSync(target, { throwIfNoEntry: false })) {
	// Un enlace se quita sin entrar: borrar a traves de el vaciaria el arbol de VS Code.
	if (lstatSync(target).isSymbolicLink()) {
		unlinkSync(target);
	} else {
		rmSync(target, { recursive: true });
	}
}
const placed = new Map();
const copy = (name, from, parent) => {
	const real = find(name, from);
	if (!real) {
		throw new Error(`No se encontro ${name}, que necesita ${parent ?? 'el extension host'}`);
	}
	const manifest = JSON.parse(readFileSync(join(real, 'package.json'), 'utf8'));
	const known = placed.get(name);
	if (known === manifest.version) {
		return;
	}
	// Otra version del mismo paquete va dentro de quien la pide.
	const to = known ? join(parent, 'node_modules', name) : join(target, name);
	if (!known) {
		placed.set(name, manifest.version);
	}
	mkdirSync(dirname(to), { recursive: true });
	cpSync(real, to, { recursive: true, dereference: true, filter: path => wanted(real, path) });
	for (const dependency of Object.keys(manifest.dependencies ?? {})) {
		if (!installOnly.has(dependency)) {
			copy(dependency, real, to);
		}
	}
};
for (const name of roots) {
	copy(name, src);
}
const size = dir => readdirSync(dir, { withFileTypes: true }).reduce((sum, entry) => sum + (entry.isDirectory() ? size(join(dir, entry.name)) : lstatSync(join(dir, entry.name)).size), 0);
console.log(`out-exthost/node_modules: ${placed.size} paquetes, ${(size(target) / 1048576).toFixed(1)} MB`);
