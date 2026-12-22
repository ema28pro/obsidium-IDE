// Empaqueta el workbench web real de VS Code en out-workbench/ (con marca Obsidium).
// Uso: bun port/tools/build/build-workbench.mjs   (lee VSCODE_SRC; por defecto el de .cargo/config.toml)
import * as esbuild from 'esbuild';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync, globSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const src = resolve(repo, process.env.VSCODE_SRC
	?? readFileSync(join(repo, '.cargo/config.toml'), 'utf8').match(/VSCODE_SRC\s*=\s*"([^"]+)"/)[1]);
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
	extensionsGallery: {
		serviceUrl: 'https://open-vsx.org/vscode/gallery',
		itemUrl: 'https://open-vsx.org/vscode/item',
		resourceUrlTemplate: 'https://open-vsx.org/vscode/unpkg/{publisher}/{name}/{version}/{path}',
	},
};
for (const key of ['commit', 'quality', 'updateUrl', 'downloadUrl', 'releaseNotesUrl', 'webEndpointUrlTemplate', 'webviewContentExternalBaseUrlTemplate']) {
	delete product[key];
}

// --- Fuentes
const entries = [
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
const productMarker = '/*BUILD->INSERT_PRODUCT_CONFIGURATION*/';
let injected = false;
await esbuild.build({
	entryPoints: entries.map(entry => ({ in: join(src, 'src', `${entry}.ts`), out: entry })),
	outdir: out, absWorkingDir: src,
	bundle: true, minify: true, treeShaking: true,
	format: 'esm', platform: 'neutral', target: ['es2024'], packages: 'external',
	legalComments: 'none', logLevel: 'warning',
	loader: { '.ttf': 'file', '.svg': 'file', '.png': 'file', '.sh': 'file' },
	assetNames: 'media/[name]',
	tsconfigRaw: { compilerOptions: { experimentalDecorators: true, useDefineForClassFields: false } },
	plugins: [{
		name: 'obsidium',
		setup(build) {
			const codicon = realpathSync(join(src, 'node_modules/@vscode/codicons/dist/codicon.ttf'));
			build.onResolve({ filter: /codicon\.ttf$/ }, () => ({ path: codicon }));
			build.onLoad({ filter: /[\\/]platform[\\/]product[\\/]common[\\/]product\.ts$/ }, args => {
				const text = readFileSync(args.path, 'utf8');
				injected = text.includes(productMarker);
				return { contents: text.replace(productMarker, () => JSON.stringify(product).slice(1, -1)), loader: 'ts' };
			});
			// El logo de VS Code es marca registrada: en su lugar va el icono de Obsidium.
			const icon = readFileSync(join(repo, 'src-tauri/icons/icon.png')).toString('base64');
			build.onLoad({ filter: /[\\/]code-icon\.svg$/ }, () => ({
				contents: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><image width="64" height="64" href="data:image/png;base64,${icon}"/></svg>`,
				loader: 'file',
			}));
		},
	}],
});
if (!injected) {
	throw new Error('product.ts ya no contiene el marcador de configuracion');
}

// --- Recursos que se cargan por URL
const copy = (from, to) => { mkdirSync(dirname(to), { recursive: true }); cpSync(from, to, { recursive: true, dereference: true }); };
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
		copy(join(src, 'src', file), join(out, file));
	}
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
writeFileSync(join(root, 'product.json'), JSON.stringify(product, null, '\t'));
console.log(`out-workbench listo: ${extensions} extensiones declarativas`);
