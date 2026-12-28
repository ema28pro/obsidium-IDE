// Empaqueta en out-workbench/ la interfaz de obsidium-vscode, con la marca de Obsidium. Los cambios sobre VS Code estan alli.
// Uso: bun port/tools/build/build-workbench.mjs   (lee VSCODE_SRC)
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync, globSync } from 'node:fs';
import { createRequire } from 'node:module';
import { createHash } from 'node:crypto';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { buildThemePack } from './theme-pack.mjs';
import { injectDeferredCss } from './deferred-css.mjs';
import { createNls } from './nls-plugin.mjs';
import { vscodeSrc as src } from '../lib/vscode-src.mjs';

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');

const findEsbuildBinary = () => {
	if (process.env.ESBUILD_BINARY_PATH && existsSync(process.env.ESBUILD_BINARY_PATH)) {
		return process.env.ESBUILD_BINARY_PATH;
	}
	const candidates = [
		join(repo, 'node_modules/@esbuild/win32-x64/esbuild.exe'),
		join(src, 'node_modules/.pnpm/@esbuild+win32-x64@0.28.1/node_modules/@esbuild/win32-x64/esbuild.exe'),
		join(src, 'extensions/node_modules/@esbuild/win32-x64/esbuild.exe'),
	];
	for (const candidate of candidates) {
		try {
			if (existsSync(candidate)) {
				return candidate;
			}
		} catch {}
	}
	return undefined;
};
const loadEsbuild = () => {
	const bin = findEsbuildBinary();
	if (bin) {
		process.env.ESBUILD_BINARY_PATH = bin;
	}
	for (const base of [join(repo, 'package.json'), join(src, 'extensions/package.json'), join(src, 'package.json')]) {
		if (!existsSync(base)) {
			continue;
		}
		try {
			return createRequire(base)('esbuild');
		} catch (error) {
			console.warn(`esbuild no cargo desde ${base}: ${error?.message ?? error}`);
		}
	}
	throw new Error('No se encontro esbuild en node_modules ni en VSCODE_SRC/extensions');
};
const esbuild = loadEsbuild();
const root = join(repo, 'out-workbench');
const out = join(root, 'out');
const json = path => JSON.parse(readFileSync(path, 'utf8'));
rmSync(root, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

// --- Producto: el de VS Code con nuestro nombre y Open VSX como tienda.
const { release: _release, ...port } = json(join(repo, 'port/product.json'));
const product = {
	...json(join(src, 'product.json')), ...port,
	nameShort: 'Obsidium', nameLong: 'Obsidium', dataFolderName: '.obsidium', urlProtocol: 'obsidium',
	version: json(join(src, 'package.json')).version,
	enableTelemetry: false,
	// Copilot Chat viene integrado: no se busca en la tienda, donde no esta.
	builtInExtensionsEnabledWithAutoUpdates: ['GitHub.copilot-chat'],
	extensionsGallery: {
		serviceUrl: 'https://open-vsx.org/vscode/gallery',
		itemUrl: 'https://open-vsx.org/vscode/item',
		resourceUrlTemplate: 'https://open-vsx.org/vscode/unpkg/{publisher}/{name}/{version}/{path}',
	},
};
// La lista de product.json manda sobre lo que pide la extension: Copilot va integrado, asi que se usa la de su propia version.
const copilotManifest = join(src, 'extensions/copilot/package.json');
if (existsSync(copilotManifest)) {
	product.extensionEnabledApiProposals['GitHub.copilot-chat'] = json(copilotManifest).enabledApiProposals.map(name => name.split('@')[0]);
}
for (const key of ['commit', 'quality', 'updateUrl', 'downloadUrl', 'releaseNotesUrl', 'webEndpointUrlTemplate', 'webviewContentExternalBaseUrlTemplate']) {
	delete product[key];
}

// --- Fuentes
const workbenchEntry = 'vs/code/browser/workbench/workbench';
const workerEntries = [
	'vs/editor/common/services/editorWebWorkerMain',
	'vs/workbench/api/worker/extensionHostWorkerMain',
	'vs/workbench/contrib/notebook/common/services/notebookWebWorkerMain',
	'vs/workbench/services/languageDetection/browser/languageDetectionWebWorkerMain',
	'vs/workbench/services/search/worker/localFileSearchMain',
	'vs/workbench/contrib/output/common/outputLinkComputerMain',
	'vs/workbench/contrib/mediaPreview/browser/imageEncoderWorkerMain',
	'vs/workbench/services/textMate/browser/backgroundTokenization/worker/textMateTokenizationWorker.workerMain',
	'vs/workbench/services/keybinding/browser/keyboardLayouts/layout.contribution.linux',
	'vs/workbench/services/keybinding/browser/keyboardLayouts/layout.contribution.darwin',
	'vs/workbench/services/keybinding/browser/keyboardLayouts/layout.contribution.win',
];
const productMarker = '/*BUILD->INSERT_PRODUCT_CONFIGURATION*/';
let injected = false;
const nls = createNls({ repo, src });

// El buscador de Rust aprovecha codigo de VS Code escrito para Node: lo que solo existe alli se queda vacio, porque no se llama.
const NODE_ONLY = `export const spawn = undefined, rgDiskPath = undefined;
export class EventEmitter { }
export class Readable { }
export class StringDecoder { write(text) { return text; } }`;

const obsidiumPlugin = {
	name: 'obsidium',
	setup(build) {
		const codicon = realpathSync(join(src, 'node_modules/@vscode/codicons/dist/codicon.ttf'));
		build.onResolve({ filter: /codicon\.ttf$/ }, () => ({ path: codicon }));
		build.onResolve({ filter: /^(child_process|events|stream|string_decoder)$|[\\/]base[\\/]node[\\/]ripgrep\.js$/ }, args =>
			/[\\/]services[\\/]search[\\/]node[\\/]/.test(args.importer) ? { path: args.path, namespace: 'node-only' } : undefined);
		// Los demas paquetes van fuera porque se cargan por URL; este lo importa el buscador directamente.
		build.onResolve({ filter: /^vscode-regexpp$/ }, () => ({ path: join(realpathSync(join(src, 'node_modules/vscode-regexpp')), 'index.mjs') }));
		build.onLoad({ filter: /.*/, namespace: 'node-only' }, () => ({ contents: NODE_ONLY, loader: 'js' }));
		build.onLoad({ filter: /[\\/]platform[\\/]product[\\/]common[\\/]product\.ts$/ }, args => {
			const text = readFileSync(args.path, 'utf8');
			injected = text.includes(productMarker);
			return { contents: text.replace(productMarker, () => JSON.stringify(product).slice(1, -1)), loader: 'ts' };
		});
	},
};

const commonBuildOptions = {
	metafile: true,
	outdir: out, absWorkingDir: src,
	bundle: true, minify: true, treeShaking: true,
	format: 'esm', platform: 'neutral', target: ['es2024'], packages: 'external',
	legalComments: 'none', logLevel: 'warning',
	loader: { '.ttf': 'file', '.svg': 'file', '.png': 'file', '.sh': 'file' },
	assetNames: 'media/[name]',
	tsconfigRaw: { compilerOptions: { experimentalDecorators: true, useDefineForClassFields: false } },
};

// Con `splitting`, el chat queda en un trozo aparte (src/vs/obsidium/chat.ts). Los workers van sin el: cada uno en un solo archivo.
const plugins = [obsidiumPlugin, nls.plugin];
const workbench = await esbuild.build({
	...commonBuildOptions,
	splitting: true,
	chunkNames: 'chunks/[name]-[hash]',
	entryPoints: [{ in: join(src, 'src', `${workbenchEntry}.ts`), out: workbenchEntry }],
	plugins,
});
const workers = await esbuild.build({
	...commonBuildOptions,
	entryPoints: workerEntries.map(entry => ({ in: join(src, 'src', `${entry}.ts`), out: entry })),
	plugins,
});
await injectDeferredCss({ esbuild, src, out, metafile: workbench.metafile, plugins: [obsidiumPlugin] });

// El navegador no sabe donde esta un paquete importado por su nombre: el trozo que lo pide no carga nunca.
{
	const missing = [workbench, workers].flatMap(({ metafile }) => Object.entries(metafile.outputs)).flatMap(([file, { imports }]) =>
		imports.filter(({ external, kind, path }) => external && kind === 'import-statement' && !/^[./]/.test(path)).map(({ path }) => `${path} (en ${file})`));
	if (missing.length) {
		throw new Error(`Paquetes sin incluir en la interfaz: ${missing.join(', ')}`);
	}
}

if (!injected) {
	throw new Error('product.ts ya no contiene el marcador de configuracion');
}

// Textos traducibles: indices definitivos en todos los JS (workers incluidos) y tablas para el servidor.
await nls.finalize(out, [workbench, workers].flatMap(result => Object.keys(result.metafile.outputs)).filter(file => file.endsWith('.js')).map(file => resolve(src, file)));

// --- Tamano de lo que se carga al abrir y de lo que espera.
{
	const { outputs } = workbench.metafile;
	const initial = new Set(Object.keys(outputs).filter(file => file.endsWith(`${workbenchEntry}.js`)));
	for (const file of initial) {
		outputs[file].imports.filter(({ kind, external }) => !external && kind !== 'dynamic-import').forEach(({ path }) => initial.add(path));
	}
	const size = files => (files.reduce((sum, file) => sum + outputs[file].bytes, 0) / 1048576).toFixed(2);
	console.log(`al abrir: ${size([...initial])} MB; aparte: ${size(Object.keys(outputs).filter(file => file.endsWith('.js') && !initial.has(file)))} MB`);
}

// --- Recursos que se cargan por URL
const copy = (from, to) => { mkdirSync(dirname(to), { recursive: true }); cpSync(realpathSync(from), to, { recursive: true, dereference: true }); };
for (const pattern of [
	'vs/editor/common/languages/highlights/*.scm',
	'vs/editor/common/languages/injections/*.scm',
	'vs/workbench/services/extensions/worker/webWorkerExtensionHostIframe.html',
	'vs/workbench/contrib/webview/browser/pre/*.{html,js}',
	'vs/platform/accessibilitySignal/browser/media/*.mp3',
	'vs/workbench/contrib/extensions/browser/media/*.{svg,png}',
	'vs/workbench/contrib/welcomeGettingStarted/common/media/**/*.{svg,png}',
]) {
	const files = globSync(pattern, { cwd: join(src, 'src') });
	if (!files.length) {
		throw new Error(`Falta en obsidium-vscode: src/${pattern}`);
	}
	for (const file of files) {
		copy(join(src, 'src', file), join(out, file));
	}
}
// La pagina de las webviews autoriza su script por huella, calculada con saltos de linea de Unix. Si no cuadra, saldrian vacias.
{
	const page = join(out, 'vs/workbench/contrib/webview/browser/pre/index.html');
	const html = readFileSync(page, 'utf8').replaceAll('\r\n', '\n');
	const hash = `sha256-${createHash('sha256').update(html.match(/<script async type="module">(.*?)<\/script>/s)?.[1] ?? '').digest('base64')}`;
	if (!html.includes(hash)) {
		throw new Error(`webview/browser/pre/index.html: la huella de su script debe ser ${hash}`);
	}
	writeFileSync(page, html);
}
for (const file of [
	'vscode-oniguruma/release', 'vscode-textmate/release', '@vscode/iconv-lite-umd/lib', '@vscode/diff/dist',
	'@vscode/tree-sitter-wasm/wasm', '@vscode/vscode-languagedetection', '@xterm/xterm/lib', 'jschardet/dist',
	'katex/dist', 'tas-client/dist',
	...['clipboard', 'image', 'ligatures', 'progress', 'search', 'serialize', 'unicode11', 'webgl'].map(name => `@xterm/addon-${name}/lib`),
]) {
	copy(join(src, 'node_modules', file), join(root, 'node_modules', file));
}
for (const map of globSync('node_modules/**/*.map', { cwd: root })) {
	rmSync(join(root, map));
}

// --- Extensiones integradas. Por ahora las declarativas (temas y gramaticas); las que traen codigo necesitan compilarse.
let extensions = 0;
for (const name of readdirSync(join(src, 'extensions'))) {
	const manifest = join(src, 'extensions', name, 'package.json');
	if (!existsSync(manifest) || /^vscode-(colorize|api|test)|copilot/.test(name)) {
		continue;
	}
	const { main, browser, contributes } = json(manifest);
	if (!main && !browser && contributes) {
		copy(join(src, 'extensions', name), join(root, 'extensions', name));
		extensions++;
	}
}
const themes = buildThemePack(join(root, 'extensions'));
writeFileSync(join(root, 'product.json'), JSON.stringify(product, null, '\t'));
// `env.appRoot` es out-exthost: hay extensiones que leen ahi el product.json.
if (existsSync(join(repo, 'out-exthost'))) {
	writeFileSync(join(repo, 'out-exthost/product.json'), JSON.stringify(product, null, '\t'));
}
console.log(`out-workbench listo: ${extensions - themes + 1} extensiones declarativas (${themes} de temas en una)`);
