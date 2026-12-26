// Empaqueta el workbench web real de VS Code en out-workbench/ (con marca Obsidium).
// Uso: bun port/tools/build/build-workbench.mjs   (lee VSCODE_SRC y OBSIDIUM_DEFER)
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync, globSync } from 'node:fs';
import { createRequire } from 'node:module';
import { createHash } from 'node:crypto';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { builtinPanelEdits } from './builtin-panel.mjs';
import { buildThemePack, themePackId } from './theme-pack.mjs';
import { createDeferPlugin, injectDeferredCssLoaders, parseDeferGroups } from './defer-plugin.mjs';
import { createNls } from './nls-plugin.mjs';

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const src = resolve(repo, process.env.VSCODE_SRC
	?? readFileSync(join(repo, '.cargo/config.toml'), 'utf8').match(/^VSCODE_SRC\s*=[^"\n]*"([^"]+)"/m)[1]);

// Valor por defecto de OBSIDIUM_DEFER (chat = chat + sessions + agenthost en su propio chunk).
const DEFER_DEFAULT = 'chat';
const deferGroups = parseDeferGroups(process.env.OBSIDIUM_DEFER ?? DEFER_DEFAULT);
const ownWebMainModules = ['zoomActions.ts', 'importActions.ts', 'startupProgress.ts', 'performanceSettings.ts', 'chatAvailability.ts', 'disableAllExtensions.ts', 'copilotMode.ts', 'gitRepositories.ts'];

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

import { VSCODE_NAME } from './product-name.mjs';

// --- Fuentes
const workbenchEntry = 'vs/code/browser/workbench/workbench';
const workerEntries = [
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
const deferPlugin = createDeferPlugin({ repo, src, deferGroups, ownWebMainModules });
const nls = createNls({ repo, src });

// Cambia un archivo de VS Code por texto propio: falla si el original ya no contiene lo esperado.
const rewrite = (path, edits, label) => {
	let text = readFileSync(path, 'utf8').replaceAll('\r\n', '\n');
	for (const [from, to] of edits) {
		if (!text.includes(from)) {
			throw new Error(`${label} ya no contiene: ${from}`);
		}
		text = text.replace(from, () => to);
	}
	return text;
};

// Todos los parches pasan por `nls.wrap`: con esbuild solo corre el primer `onLoad` que devuelve codigo.
const createObsidiumPlugin = options => nls.wrap(createObsidiumPluginRaw(options));
// Lo decide startupChat.ts antes de crear la ventana.
const chatLoaded = '(globalThis as { __OBSIDIUM_CHAT_ENABLED__?: boolean }).__OBSIDIUM_CHAT_ENABLED__ !== false';
const createObsidiumPluginRaw = ({ handleWebMain }) => ({
	name: 'obsidium',
	setup(build) {
		const portWorkbench = resolve(repo, 'port/workbench');
		const codicon = realpathSync(join(src, 'node_modules/@vscode/codicons/dist/codicon.ttf'));
		build.onResolve({ filter: /codicon\.ttf$/ }, () => ({ path: codicon }));
		build.onResolve({ filter: /^vs\// }, args => {
			if (resolve(args.resolveDir).startsWith(portWorkbench) || resolve(args.importer).startsWith(portWorkbench)) {
				return { path: join(src, 'src', args.path.replace(/\.js$/, '.ts')) };
			}
		});
		build.onLoad({ filter: /[\\/]platform[\\/]product[\\/]common[\\/]product\.ts$/ }, args => {
			const text = readFileSync(args.path, 'utf8');
			injected = text.includes(productMarker);
			return { contents: text.replace(productMarker, () => JSON.stringify(product).slice(1, -1)), loader: 'ts' };
		});
		if (handleWebMain) {
			build.onLoad({ filter: /[\\/]workbench[\\/]workbench\.web\.main\.ts$/ }, args => {
				const text = readFileSync(args.path, 'utf8');
				const own = ownWebMainModules
					.map(name => `import ${JSON.stringify(join(portWorkbench, name).replaceAll('\\', '/'))};\n`);
				return { contents: `${text}\n${own.join('')}`, loader: 'ts' };
			});
		}
		build.onLoad({ filter: /[\\/]workbench[\\/]services[\\/]dialogs[\\/]browser[\\/]fileDialogService\.ts$/ }, () => ({
			contents: readFileSync(join(portWorkbench, 'fileDialogService.ts'), 'utf8'),
			loader: 'ts',
			resolveDir: portWorkbench,
		}));
		// Ajustes, atajos y fragmentos en archivos normales (userFiles.ts).
		build.onLoad({ filter: /[\\/]workbench[\\/]browser[\\/]web\.main\.ts$/ }, args => ({
			contents: `import { connectUserFiles, createUserFiles, resetUserFiles } from ${JSON.stringify(join(portWorkbench, 'userFiles.ts').replaceAll('\\', '/'))};\n${rewrite(args.path, [
				['fileService.registerProvider(Schemas.vscodeUserData, userDataProvider);', 'fileService.registerProvider(Schemas.vscodeUserData, this._register(createUserFiles(userDataProvider, logService)));'],
				['this._register(RemoteFileSystemProviderClient.register(remoteAgentService, fileService, logService));', 'this._register(RemoteFileSystemProviderClient.register(remoteAgentService, fileService, logService));\n\t\tconnectUserFiles(fileService, remoteAgentService, logService);'],
				['await provider?.reset();', 'await resetUserFiles();\n\t\t\t\t\t\tawait provider?.reset();'],
			], 'web.main.ts')}`,
			loader: 'ts',
		}));
		// El servidor es este mismo equipo: `Local`, como en el escritorio, y no 127.0.0.1:28549.
		build.onLoad({ filter: /[\\/]services[\\/]label[\\/]common[\\/]labelService\.ts$/ }, args => {
			const text = readFileSync(args.path, 'utf8');
			const from = "formatter?.workspaceSuffix || authority || ''";
			if (!text.includes(from)) {
				throw new Error('labelService.ts ya no contiene la etiqueta del equipo');
			}
			const to = `formatter?.workspaceSuffix || (scheme === 'vscode-remote' && authority ? 'Local' : authority) || ''`;
			return { contents: text.replace(from, () => to), loader: 'ts' };
		});
		// El motor de extensiones de dentro de la ventana solo arranca si alguna lo necesita, como en el escritorio.
		build.onLoad({ filter: /[\\/]services[\\/]extensions[\\/]browser[\\/]extensionService\.ts$/ }, args => {
			let text = readFileSync(args.path, 'utf8');
			for (const [from, to] of [
				[/isInitialStart\s*\? ExtensionHostStartup\.EagerManualStart\s*: ExtensionHostStartup\.EagerAutoStart/, 'ExtensionHostStartup.LazyAutoStart'],
				['this._createLocalExtensionHostDataProvider(runningLocations, runningLocation, isInitialStart)', 'this._createLocalExtensionHostDataProvider(runningLocations, runningLocation, false)'],
			]) {
				if (text.split(from).length !== 2) {
					throw new Error('extensionService.ts ya no contiene: ' + from);
				}
				text = text.replace(from, () => to);
			}
			return { contents: text, loader: 'ts' };
		});
		// Las tareas esperaban a los dos motores: sin el de la ventana, la lista no llegaba nunca. Basta el principal.
		build.onLoad({ filter: /[\\/]tasks[\\/]browser[\\/]abstractTaskService\.ts$/ }, args => {
			const text = readFileSync(args.path, 'utf8');
			const from = 'return infosCount > 1;';
			if (text.split(from).length !== 2) {
				throw new Error('abstractTaskService.ts ya no contiene: ' + from);
			}
			return { contents: text.replace(from, () => 'return infosCount > 0 && Array.from(this._taskSystemInfos.values()).flat().some(info => info.platform !== Platform.Platform.Web);'), loader: 'ts' };
		});
		// Con servidor remoto VS Code pide recargar la ventana. El nuestro es local: basta con reiniciar las extensiones, como en el escritorio.
		build.onLoad({ filter: /[\\/]extensions[\\/]browser[\\/]extensionsWorkbenchService\.ts$/ }, args => {
			return {
				contents: rewrite(args.path, [
					[
						'this.extensionManagementServerService.remoteExtensionManagementServer ? ExtensionRuntimeActionType.ReloadWindow : ExtensionRuntimeActionType.RestartExtensions',
						'ExtensionRuntimeActionType.RestartExtensions as ExtensionRuntimeActionType',
					],
					[
						'bundled with Visual Studio Code. It can be disabled but not uninstalled.',
						`bundled with Obsidium. It \${this.identifier.id.toLowerCase() === '${themePackId}' ? 'cannot be disabled or uninstalled' : 'can be disabled but not uninstalled'}.`,
					],
				], 'extensionsWorkbenchService.ts'),
				loader: 'ts',
			};
		});
		// "Recommended" no se entera de los archivos que se abren despues que el panel. En el escritorio casi nunca se queda vacia; aqui si.
		const recommendationEdits = {
			fileBasedRecommendations: [
				[/^import \{ localize \}/m, "import { Emitter } from '../../../../base/common/event.js';\n$&"],
				['private readonly fileBasedImportantRecommendations = new Set<string>();', '$&\n\tprivate readonly _onDidChangeRecommendations = this._register(new Emitter<void>());\n\treadonly onDidChangeRecommendations = this._onDidChangeRecommendations.event;'],
				['// Update file based recommendations', 'const added = [...fileBasedRecommendations].some(id => !this.fileBasedRecommendations.has(id));'],
				[/this\.storeCachedRecommendations\(\);(?=\s+if \(this\.extensionRecommendationNotificationService)/, '$&\n\t\tif (added) { this._onDidChangeRecommendations.fire(); }'],
			],
			extensionRecommendationsService: [
				['Event.any(this.workspaceRecommendations.onDidChangeRecommendations,', '$& this.fileBasedRecommendations.onDidChangeRecommendations,'],
			],
		};
		build.onLoad({ filter: /[\\/]extensions[\\/]browser[\\/](fileBasedRecommendations|extensionRecommendationsService)\.ts$/ }, args => {
			let text = readFileSync(args.path, 'utf8');
			for (const [from, to] of recommendationEdits[basename(args.path, '.ts')]) {
				if (text.search(from instanceof RegExp ? from : from.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')) < 0) {
					throw new Error(`${basename(args.path)} ya no contiene: ${from}`);
				}
				text = text.replace(from, to);
			}
			return { contents: text, loader: 'ts' };
		});
		// Al abrir varios repositorios quedan todos seleccionados, y cerrar uno con el menu los cerraba todos: actua solo sobre el pulsado.
		build.onLoad({ filter: /[\\/]scm[\\/]browser[\\/]scmRepositoriesViewPane\.ts$/ }, args => ({
			contents: rewrite(args.path, [
				['new RepositoryActionRunner(() => {\n\t\t\t\treturn this.getTreeSelection();\n\t\t\t})', 'new RepositoryActionRunner(() => [])'],
			], 'scmRepositoriesViewPane.ts'),
			loader: 'ts',
		}));
		// El servidor de Antigravity solo deja que lo incrusten `localhost` y 127.0.0.1, no `<id>.localhost`. Solo su panel cambia de
		// origen: los de las demas extensiones siguen aislados entre si.
		build.onLoad({ filter: /[\\/]webview[\\/]browser[\\/]webviewElement\.ts$/ }, args => {
			const from = `webviewExternalEndpoint.replace('{{uuid}}', encodedWebviewOrigin)`;
			const text = readFileSync(args.path, 'utf8');
			if (!text.includes(from) || !text.includes('protected webviewContentEndpoint(')) {
				throw new Error('webviewElement.ts ya no contiene la direccion de las webviews');
			}
			return {
				contents: text
					.replace(from, `(this._plainLocalhost ??= this.extension?.id.value.toLowerCase() === 'google.google-antigravity') ? webviewExternalEndpoint.replace('{{uuid}}.', '') : ${from}`)
					.replace('protected webviewContentEndpoint(', 'private _plainLocalhost: boolean | undefined;\n\n\t$&'),
				loader: 'ts',
			};
		});
		// Los textos de pantalla nombran a Obsidium. Se cambia al traducir, no en el codigo, donde `VS Code` tambien es identificador.
		build.onLoad({ filter: /[\\/]src[\\/]vs[\\/]nls\.ts$/ }, args => {
			const from = 'function _format(message: string, args: (string | number | boolean | undefined | null)[]): string {\n';
			const text = readFileSync(args.path, 'utf8').replaceAll('\r\n', '\n');
			if (!text.includes(from)) {
				throw new Error('nls.ts ya no contiene: ' + from);
			}
			return { contents: text.replace(from, () => from + `\tif (message.includes('V')) { message = message.replace(${VSCODE_NAME}, 'Obsidium'); }\n`), loader: 'ts' };
		});
		// Al elegir un idioma que no esta instalado, el servidor local lo instala desde la tienda antes de recargar (la version web solo guarda la cookie).
		build.onLoad({ filter: /[\\/]localization[\\/]browser[\\/]localeService\.ts$/ }, args => ({
			contents: rewrite(args.path, [
				["import { ILogService } from '../../../../platform/log/common/log.js';\n", `import { ILogService } from '../../../../platform/log/common/log.js';
import { IExtensionManagementService } from '../../../../platform/extensionManagement/common/extensionManagement.js';
import { ILanguagePackService } from '../../../../platform/languagePacks/common/languagePacks.js';
import { IProgressService, ProgressLocation } from '../../../../platform/progress/common/progress.js';
`],
				['\t\t@IProductService private readonly productService: IProductService\n\t) { }\n', `\t\t@IProductService private readonly productService: IProductService,
		@IExtensionManagementService private readonly extensionManagementService: IExtensionManagementService,
		@ILanguagePackService private readonly languagePackService: ILanguagePackService,
		@IProgressService private readonly progressService: IProgressService
	) { }
`],
				['\t\tif (locale) {\n\t\t\tlocaleStorage.setLocale(locale);', `\t\tif (locale && languagePackItem.galleryExtension && !(await this.languagePackService.getInstalledLanguages()).some(installed => installed.id === locale)) {
			if (languagePackItem.galleryExtension.publisher.toLowerCase() !== 'ms-ceintl') {
				await this.dialogService.info(localize('installDisplayLanguagePack', "Install the language pack extension {0} first.", languagePackItem.extensionId ?? locale));
				return;
			}
			await this.progressService.withProgress(
				{ location: ProgressLocation.Notification, title: localize('installingDisplayLanguage', "Installing {0} language support...", languagePackItem.label) },
				() => this.extensionManagementService.installFromGallery(languagePackItem.galleryExtension!, { isMachineScoped: false })
			);
		}
		if (locale) {
			localeStorage.setLocale(locale);`],
			], 'localeService.ts'),
			loader: 'ts',
		}));
		// La version web da por vacia la lista de idiomas instalados: se leen de las extensiones instaladas, que son las del servidor local.
		build.onLoad({ filter: /[\\/]languagePacks[\\/]browser[\\/]languagePacks\.ts$/ }, args => ({
			contents: rewrite(args.path, [
				["import { ILogService } from '../../log/common/log.js';\n", `import { ILogService } from '../../log/common/log.js';
import { IExtensionManagementService } from '../../extensionManagement/common/extensionManagement.js';
import { ExtensionType } from '../../extensions/common/extensions.js';
`],
				['\t\t@ILogService private readonly logService: ILogService\n\t) {', `\t\t@ILogService private readonly logService: ILogService,
		@IExtensionManagementService private readonly extensionManagementService: IExtensionManagementService
	) {`],
				['\tgetInstalledLanguages(): Promise<ILanguagePackItem[]> {\n\t\treturn Promise.resolve([]);\n\t}', `\tasync getInstalledLanguages(): Promise<ILanguagePackItem[]> {
		const items: ILanguagePackItem[] = [];
		for (const extension of await this.extensionManagementService.getInstalled(ExtensionType.User)) {
			for (const localization of extension.manifest.contributes?.localizations ?? []) {
				items.push({ ...this.createQuickPickItem(localization.languageId, localization.localizedLanguageName ?? localization.languageName), extensionId: extension.identifier.id });
			}
		}
		return items;
	}`],
			], 'languagePacks.ts'),
			loader: 'ts',
		}));
		// En la version web todas las ventanas sin carpeta comparten identidad y heredan los paneles de la anterior.
		// En el escritorio empiezan limpias: aqui, solo con el Explorador. Al recargar se conserva lo que hubiera.
		build.onLoad({ filter: /[\\/]workbench[\\/]browser[\\/]layout\.ts$/ }, args => {
			const from = '\t\t// Apply legacy settings\n';
			const text = readFileSync(args.path, 'utf8').replaceAll('\r\n', '\n');
			if (text.split(from).length !== 2) {
				throw new Error('layout.ts ya no contiene: ' + from);
			}
			const clean = `		const navigation = mainWindow.performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
		if (this.contextService.getWorkbenchState() === WorkbenchState.EMPTY && navigation?.type !== 'reload') {
			this.stateCache.set(LayoutStateKeys.SIDEBAR_HIDDEN.name, false);
			this.stateCache.set(LayoutStateKeys.AUXILIARYBAR_HIDDEN.name, true);
			this.stateCache.set(LayoutStateKeys.PANEL_HIDDEN.name, true);
			this.stateCache.set(LayoutStateKeys.EDITOR_HIDDEN.name, false);
			for (const key of [SidebarPart.activeViewletSettingsKey, AuxiliaryBarPart.activeViewSettingsKey, PanelPart.activePanelSettingsKey]) {
				this.storageService.remove(key, StorageScope.WORKSPACE);
			}
		}

`;
			// Sin el chat, la barra derecha de un perfil nuevo saldria vacia.
			const aiOn = '!this.configurationService.getValue<boolean>(ChatAIDisabledSettingId)';
			if (!text.includes(aiOn)) {
				throw new Error('layout.ts ya no contiene: ' + aiOn);
			}
			return { contents: text.replace(from, () => clean + from).replace(aiOn, `${aiOn} && ${chatLoaded}`), loader: 'ts' };
		});
		// Nuestro servidor aun no tiene el canal `agentHostProxy`: si se da por disponible, el chat espera esa conexion y no envia nada.
		build.onLoad({ filter: /[\\/]webAgentHostEnablementService\.ts$/ }, args => {
			const from = 'super(!!environmentService.remoteAuthority,';
			const text = readFileSync(args.path, 'utf8');
			if (!text.includes(from)) {
				throw new Error('webAgentHostEnablementService.ts ya no contiene: ' + from);
			}
			return { contents: text.replace(from, 'super(false,'), loader: 'ts' };
		});
		// Si el usuario no instalo Copilot, el servidor anula `defaultChatAgent`: ocultamos toda la UI de Copilot y no bloqueamos la cuenta por defecto.
		build.onLoad({ filter: /[\\/]services[\\/]chat[\\/]common[\\/]chatEntitlementService\.ts$/ }, args => ({
			contents: rewrite(args.path, [[
				'\t\tif (!productService.defaultChatAgent) {\n\t\t\treturn; // we need a default chat agent configured going forward from here\n\t\t}',
				'\t\tif (!productService.defaultChatAgent) {\n\t\t\tChatEntitlementContextKeys.Setup.hidden.bindTo(this.contextKeyService).set(true);\n\t\t\treturn;\n\t\t}',
			], [
				'if (this._forceHidden || ',
				// Copilot solo con autocompletado: el chat no esta, asi que sus botones tampoco.
				`if (this._forceHidden || !(${chatLoaded}) || `,
			]], 'chatEntitlementService.ts'),
			loader: 'ts',
		}));
		// Al activar Copilot se calcula dos veces seguidas si puede dar sugerencias, y la respuesta vieja podia pisar a la nueva.
		build.onLoad({ filter: /[\\/]inlineCompletions[\\/]common[\\/]inlineCompletionsUnification\.ts$/ }, args => ({
			contents: rewrite(args.path, [[
				'\tprivate async _update(): Promise<void> {\n',
				'\tprivate _lastUpdate = 0;\n\n\tprivate async _update(): Promise<void> {\n\t\tconst update = ++this._lastUpdate;\n',
			], [
				'\t\tif (this._state.equals(newState)) {',
				'\t\tif (update !== this._lastUpdate || this._state.equals(newState)) {',
			]], 'inlineCompletionsUnification.ts'),
			loader: 'ts',
		}));
		// El icono de Copilot de la barra inferior tambien deja elegir el modo.
		build.onLoad({ filter: /[\\/]chatStatus[\\/]chatStatusDashboard\.ts$/ }, args => ({
			contents: rewrite(args.path, [[
				'\t\t// New to Chat / Signed out\n\t\tthis.renderSetupSection();',
				'\t\tif (this.options?.showLevelUp) {\n\t\t\tthis.renderCopilotMode();\n\t\t}\n\n\t\t// New to Chat / Signed out\n\t\tthis.renderSetupSection();',
			], [
				'\tprivate renderSetupSection(): void {',
				`	private renderCopilotMode(): void {
		const entry = this.element.appendChild($('button.collapsible-header.level-up-entry.obsidium-copilot-mode'));
		entry.appendChild($('span.collapsible-label', undefined, localize('obsidium.copilot.modeEntry', "Copilot Mode: Chat and Suggestions")));
		entry.appendChild($(\`span.collapsible-chevron\${ThemeIcon.asCSSSelector(Codicon.chevronRightCompact)}\`));
		this._store.add(addDisposableListener(entry, EventType.CLICK, () => this.runCommandAndClose('obsidium.copilot.chooseMode')));
	}

	private renderSetupSection(): void {`,
			]], 'chatStatusDashboard.ts'),
			loader: 'ts',
		}));
		// Sin sesion, el icono no abria el panel: el clic sigue iniciando sesion y el panel sale al pasar el raton.
		build.onLoad({ filter: /[\\/]chatStatus[\\/]chatStatusEntry\.ts$/ }, args => ({
			contents: rewrite(args.path, [[
				'\t\t\tkind: undefined,\n\t\t\tcontent: this.entryAnchor,\n',
				'\t\t\tkind: undefined,\n\t\t\tcontent: this.entryAnchor,\n\t\t\ttooltip: this.dashboardTooltip,\n',
			]], 'chatStatusEntry.ts'),
			loader: 'ts',
		}));
		// "Chat Debug" no pinta nada en la barra lateral si el chat no se cargo.
		build.onLoad({ filter: /[\\/]api[\\/]browser[\\/]viewsExtensionPoint\.ts$/ }, args => ({
			contents: rewrite(args.path, [[
				'when: ContextKeyExpr.deserialize(item.when),',
				`when: item.id === 'copilot-chat' && !(${chatLoaded}) ? ContextKeyExpr.false() : ContextKeyExpr.deserialize(item.when),`,
			]], 'viewsExtensionPoint.ts'),
			loader: 'ts',
		}));
		build.onLoad({ filter: /[\\/]services[\\/]accounts[\\/]browser[\\/]defaultAccount\.ts$/ }, args => ({
			contents: rewrite(args.path, [
				[
					'function toDefaultAccountConfig(defaultChatAgent: IDefaultChatAgent): IDefaultAccountConfig {\n\treturn {',
					'function toDefaultAccountConfig(defaultChatAgent?: IDefaultChatAgent | null): IDefaultAccountConfig {\n\tif (!defaultChatAgent) {\n\t\treturn { preferredExtensions: [], authenticationProvider: { default: { id: \'\', name: \'\' }, enterprise: { id: \'\', name: \'\' }, enterpriseProviderConfig: \'\', scopes: [[]] }, entitlementUrl: \'\', tokenEntitlementUrl: \'\', mcpRegistryDataUrl: \'\', managedSettingsUrl: \'\' };\n\t}\n\treturn {',
				],
				[
					'\t\tthis.defaultAccountConfig = toDefaultAccountConfig(productService.defaultChatAgent);\n\t}',
					'\t\tthis.defaultAccountConfig = toDefaultAccountConfig(productService.defaultChatAgent);\n\t\tif (!productService.defaultChatAgent) {\n\t\t\tthis.initBarrier.open();\n\t\t}\n\t}',
				],
				[
					'\t\tsuper();\n\t\tconst defaultAccountProvider = this._register(instantiationService.createInstance(DefaultAccountProvider, toDefaultAccountConfig(productService.defaultChatAgent)));',
					'\t\tsuper();\n\t\tif (!productService.defaultChatAgent) {\n\t\t\treturn;\n\t\t}\n\t\tconst defaultAccountProvider = this._register(instantiationService.createInstance(DefaultAccountProvider, toDefaultAccountConfig(productService.defaultChatAgent)));',
				],
			], 'defaultAccount.ts'),
			loader: 'ts',
		}));
		// Las extensiones viven todas en el servidor local: sin el apartado `Browser` de la version web.
		build.onLoad({ filter: /[\\/]extensionManagement[\\/]common[\\/]extensionManagementServerService\.ts$/ }, args => {
			let text = readFileSync(args.path, 'utf8');
			for (const [from, to] of [
				['if (isWeb) {', 'if (isWeb && !remoteAgentConnection) {'],
				['throw new Error(`Invalid Extension', 'if (this.remoteExtensionManagementServer) { return this.remoteExtensionManagementServer; }\n\t\tthrow new Error(`Invalid Extension'],
			]) {
				if (!text.includes(from)) {
					throw new Error('extensionManagementServerService.ts ya no contiene: ' + from);
				}
				text = text.replace(from, () => to);
			}
			return { contents: text, loader: 'ts' };
		});
		// Sin ese apartado, VS Code daria por desactivadas las extensiones que solo tienen version web.
		build.onLoad({ filter: /[\\/]extensionManagement[\\/]browser[\\/]extensionEnablementService\.ts$/ }, args => {
			const text = readFileSync(args.path, 'utf8');
			const from = 'if (this.extensionManagementServerService.webExtensionManagementServer /* web */) {';
			if (text.split(from).length !== 2) {
				throw new Error('extensionEnablementService.ts ya no contiene: ' + from);
			}
			// El paquete de temas no se puede desactivar: sin el, la ventana se queda sin tema ni iconos de archivo.
			const lock = 'if (this.isDefaultOrSettingsSyncAuthProviderExtension(extension.manifest)) {';
			if (!text.includes(lock)) {
				throw new Error('extensionEnablementService.ts ya no contiene: ' + lock);
			}
			return {
				contents: text
					.replace(from, () => 'if (installLocation !== ExtensionInstallLocation.Local) {')
					.replace(lock, () => `if (extension.isBuiltin && extension.identifier.id.toLowerCase() === '${themePackId}' && this.isEnabled(extension)) {
			throw new Error(localize('obsidium.themePack', "The theme pack cannot be disabled because Obsidium needs it."));
		}
		${lock}`),
				loader: 'ts',
			};
		});
		build.onLoad({ filter: /[\\/]contrib[\\/]extensions[\\/]browser[\\/](extensionsViews|extensionsViewlet|extensionsList|extensionsActions)\.ts$/ }, args => {
			const name = basename(args.path, '.ts');
			return { contents: rewrite(args.path, builtinPanelEdits[name], name), loader: 'ts' };
		});
		// Los iconos de archivo por defecto van ahora en el paquete de temas.
		build.onLoad({ filter: /[\\/]services[\\/]themes[\\/]browser[\\/]workbenchThemeService\.ts$/ }, args => ({
			contents: rewrite(args.path, [["'vscode.vscode-theme-seti-vs-seti'", `'${themePackId}-vs-seti'`]], 'workbenchThemeService.ts'),
			loader: 'ts',
		}));
		// El logo de VS Code es marca registrada: en su lugar va el icono de Obsidium.
		const icon = readFileSync(join(repo, 'src-tauri/icons/icon.png')).toString('base64');
		build.onLoad({ filter: /[\\/]code-icon\.svg$/ }, () => ({
			contents: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><image width="64" height="64" href="data:image/png;base64,${icon}"/></svg>`,
			loader: 'file',
		}));
	},
});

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

let wbResult;
let workerResult;
if (deferPlugin.chunkGroups.length > 0) {
	// Cuando hay chunks diferidos, empaquetar el workbench con splitting separado de los workers
	// para que los workers sigan siendo archivos autocontenidos.
	wbResult = await esbuild.build({
		...commonBuildOptions,
		splitting: true,
		chunkNames: 'chunks/[name]-[hash]',
		entryPoints: [{ in: join(src, 'src', `${workbenchEntry}.ts`), out: workbenchEntry }],
		plugins: [nls.wrap(deferPlugin.plugin), createObsidiumPlugin({ handleWebMain: false }), nls.plugin],
	});
	workerResult = await esbuild.build({
		...commonBuildOptions,
		entryPoints: workerEntries.map(entry => ({ in: join(src, 'src', `${entry}.ts`), out: entry })),
		plugins: [createObsidiumPlugin({ handleWebMain: true }), nls.plugin],
	});
	await injectDeferredCssLoaders({
		esbuild,
		src,
		out,
		metafile: wbResult.metafile,
		obsidiumPlugin: createObsidiumPlugin({ handleWebMain: false }),
	});
} else {
	wbResult = await esbuild.build({
		...commonBuildOptions,
		entryPoints: [workbenchEntry, ...workerEntries].map(entry => ({ in: join(src, 'src', `${entry}.ts`), out: entry })),
		plugins: [
			createObsidiumPlugin({ handleWebMain: true }),
			nls.plugin,
		],
	});
}

if (!injected) {
	throw new Error('product.ts ya no contiene el marcador de configuracion');
}

// Textos traducibles: indices definitivos en todos los JS (workers incluidos) y tablas para el servidor.
nls.finalize(out, [wbResult, workerResult].filter(Boolean).flatMap(result => Object.keys(result.metafile.outputs)).filter(file => file.endsWith('.js')).map(file => resolve(src, file)));

// Combinar metafiles para los informes.
const meta = workerResult
	? {
		inputs: { ...workerResult.metafile.inputs, ...wbResult.metafile.inputs },
		outputs: { ...workerResult.metafile.outputs, ...wbResult.metafile.outputs },
	}
	: wbResult.metafile;

// --- Informe de peso, tamano de carga inicial, chunks diferidos y cadenas de importacion estatica.
{
	const outputs = Object.entries(meta.outputs);
	const lines = [];
	for (const [file, info] of outputs) {
		if (!file.endsWith('.js')) {
			continue;
		}
		const groups = new Map();
		for (const [input, { bytesInOutput }] of Object.entries(info.inputs)) {
			const m = input.replaceAll('\\', '/').match(/src\/vs\/(workbench\/(?:contrib|services|api)\/[^/]+|[^/]+\/[^/]+)/);
			const key = m ? m[1] : input.includes('node_modules') ? 'node_modules' : 'other';
			groups.set(key, (groups.get(key) ?? 0) + bytesInOutput);
		}
		lines.push(`${file} ${(info.bytes / 1048576).toFixed(2)} MB`);
		for (const [key, bytes] of [...groups].sort((a, b) => b[1] - a[1]).slice(0, 60)) {
			lines.push(`  ${(bytes / 1048576).toFixed(3)} MB  ${key}`);
		}
	}
	if (existsSync(join(repo, '.agent'))) writeFileSync(join(repo, '.agent/peso-workbench.txt'), lines.join('\n'));
	if (existsSync(join(repo, '.agent'))) writeFileSync(join(repo, '.agent/meta-workbench.json'), JSON.stringify(meta));

	// Calcular carga inicial (workbench.js + imports estaticos) y chunks diferidos.
	const wbMeta = wbResult.metafile;
	const wbOutKey = Object.keys(wbMeta.outputs).find(k => k.replaceAll('\\', '/').endsWith('/vs/code/browser/workbench/workbench.js'));
	if (wbOutKey) {
		const initialOutputs = new Set([wbOutKey]);
		const queue = [wbOutKey];
		const dynamicRoots = new Set();
		while (queue.length) {
			const cur = queue.shift();
			const info = wbMeta.outputs[cur];
			if (!info) continue;
			for (const imp of info.imports ?? []) {
				if (imp.external || !wbMeta.outputs[imp.path]) continue;
				if (imp.kind === 'dynamic-import') {
					dynamicRoots.add(imp.path);
				} else if (!initialOutputs.has(imp.path)) {
					initialOutputs.add(imp.path);
					queue.push(imp.path);
				}
			}
		}
		const initialBytes = [...initialOutputs].reduce((s, k) => s + wbMeta.outputs[k].bytes, 0);
		const wbCssKey = wbMeta.outputs[wbOutKey]?.cssBundle;
		const initialCssBytes = wbCssKey ? (wbMeta.outputs[wbCssKey]?.bytes ?? 0) : 0;
		const deferLabel = deferGroups.size ? [...deferGroups].join(',') : '(ninguno)';
		console.log(`OBSIDIUM_DEFER=${deferLabel}`);
		console.log(`carga inicial: ${(initialBytes / 1048576).toFixed(2)} MB JS (${initialOutputs.size} archivo(s)) + ${(initialCssBytes / 1048576).toFixed(2)} MB CSS`);
		const accountedDeferred = new Set();
		for (const dyn of [...dynamicRoots].sort()) {
			const seen = new Set([dyn]);
			const dq = [dyn];
			while (dq.length) {
				const c = dq.shift();
				for (const imp of wbMeta.outputs[c]?.imports ?? []) {
					if (!imp.external && wbMeta.outputs[imp.path] && imp.kind !== 'dynamic-import' && !initialOutputs.has(imp.path) && !seen.has(imp.path)) {
						seen.add(imp.path);
						dq.push(imp.path);
					}
				}
			}
			for (const s of seen) accountedDeferred.add(s);
			const dynBytes = wbMeta.outputs[dyn].bytes;
			const totalWithDeps = [...seen].reduce((s, k) => s + wbMeta.outputs[k].bytes, 0);
			const cssBytes = [...seen].reduce((s, k) => s + (wbMeta.outputs[k].cssBundle ? (wbMeta.outputs[wbMeta.outputs[k].cssBundle]?.bytes ?? 0) : 0), 0);
			const extra = seen.size > 1 ? ` (con deps compartidas: ${(totalWithDeps / 1048576).toFixed(2)} MB en ${seen.size} archivo(s))` : '';
			const cssNote = cssBytes > 0 ? ` + ${(cssBytes / 1048576).toFixed(2)} MB CSS` : '';
			console.log(`  chunk diferido ${dyn.split('/').pop()}: ${(dynBytes / 1048576).toFixed(2)} MB JS${extra}${cssNote}`);
		}
		const allDeferredUniqueBytes = [...accountedDeferred].reduce((s, k) => s + wbMeta.outputs[k].bytes, 0);
		if (accountedDeferred.size > 0) {
			console.log(`total diferido (unico): ${(allDeferredUniqueBytes / 1048576).toFixed(2)} MB JS en ${accountedDeferred.size} archivo(s)`);
			// Desglose por grupo dentro de los chunks diferidos
			const normPath = p => p.replaceAll('\\', '/');
			const groupPreds = {
				chat: p => /src\/vs\/workbench\/contrib\/(chat|chatWindow|inlineChat|agentsVoice|imageCarousel|terminalContrib\/(?:chat|chatAgentTools|voice))\//.test(p) || /mainThread(Chat|LanguageModel|AgentEditor)/.test(p),
				sessions: p => /src\/vs\/workbench\/contrib\/(sessions|sessionChanges)\//.test(p),
				agenthost: p => /src\/vs\/(platform|workbench\/services)\/agentHost\//.test(p) || /mainThread(BrowserTunnelProxy|RemoteAgentHosts)/.test(p),
				notebook: p => /src\/vs\/workbench\/contrib\/(notebook|interactive|replNotebook)\//.test(p) || /mainThread(Notebook|Interactive)/.test(p),
				debug: p => /src\/vs\/workbench\/contrib\/debug\//.test(p) || /mainThreadDebug/.test(p),
				testing: p => /src\/vs\/workbench\/contrib\/testing\//.test(p) || /mainThreadTesting/.test(p),
				mcp: p => /src\/vs\/(workbench\/contrib|workbench\/services|platform)\/mcp\//.test(p) || /mainThreadMcp/.test(p),
			};
			const deferredByGroup = new Map();
			let otherDeferredBytes = 0;
			for (const outKey of accountedDeferred) {
				for (const [inp, { bytesInOutput }] of Object.entries(wbMeta.outputs[outKey].inputs)) {
					const np = normPath(inp);
					let matched = false;
					for (const [g, pred] of Object.entries(groupPreds)) {
						if (pred(np)) {
							deferredByGroup.set(g, (deferredByGroup.get(g) ?? 0) + bytesInOutput);
							matched = true;
							break;
						}
					}
					if (!matched) {
						otherDeferredBytes += bytesInOutput;
					}
				}
			}
			for (const [g, bytes] of [...deferredByGroup.entries()].sort((a, b) => b[1] - a[1])) {
				console.log(`    desglose ${g}: ${(bytes / 1048576).toFixed(2)} MB`);
			}
			if (otherDeferredBytes > 10240) {
				console.log(`    desglose otros exclusivos (transitivos): ${(otherDeferredBytes / 1048576).toFixed(2)} MB`);
			}
		}

		// Analizar aristas de frontera en wbMeta.inputs para los grupos candidatos a diferir.
		const initialInputs = new Set();
		const initialInputBytes = new Map();
		for (const outKey of initialOutputs) {
			for (const [inp, { bytesInOutput }] of Object.entries(wbMeta.outputs[outKey].inputs)) {
				initialInputs.add(inp);
				initialInputBytes.set(inp, (initialInputBytes.get(inp) ?? 0) + bytesInOutput);
			}
		}
		const norm = p => p.replaceAll('\\', '/');
		const groups = {
			chat: p => /src\/vs\/workbench\/contrib\/(chat|chatWindow|inlineChat|agentsVoice|imageCarousel)\//.test(p),
			sessions: p => /src\/vs\/workbench\/contrib\/(sessions|sessionChanges)\//.test(p),
			agentHost: p => /src\/vs\/(platform|workbench\/services)\/agentHost\//.test(p),
			mcp: p => /src\/vs\/(workbench\/contrib|workbench\/services|platform)\/mcp\//.test(p),
			notebook: p => /src\/vs\/workbench\/contrib\/(notebook|interactive|replNotebook)\//.test(p),
			debug: p => /src\/vs\/workbench\/contrib\/debug\//.test(p),
			testing: p => /src\/vs\/workbench\/contrib\/testing\//.test(p),
		};
		const chainLines = [];
		for (const [name, pred] of Object.entries(groups)) {
			let groupBytes = 0;
			let groupFiles = 0;
			for (const inp of initialInputs) {
				if (pred(norm(inp))) {
					groupBytes += initialInputBytes.get(inp) ?? 0;
					groupFiles++;
				}
			}
			const edges = new Map();
			for (const inp of initialInputs) {
				const nInp = norm(inp);
				if (pred(nInp)) continue;
				for (const imp of wbMeta.inputs[inp]?.imports ?? []) {
					if (imp.external || imp.kind === 'dynamic-import') continue;
					if (initialInputs.has(imp.path) && pred(norm(imp.path))) {
						if (!edges.has(nInp)) edges.set(nInp, new Set());
						edges.get(nInp).add(norm(imp.path));
					}
				}
			}
			chainLines.push(`\n=== GROUP ${name}: ${(groupBytes / 1048576).toFixed(3)} MB (${groupFiles} files in initial load), ${edges.size} external importers ===`);
			const topFiles = [...initialInputs]
				.filter(inp => pred(norm(inp)))
				.map(inp => [norm(inp), initialInputBytes.get(inp) ?? 0])
				.sort((a, b) => b[1] - a[1])
				.slice(0, 15);
			if (topFiles.length) {
				chainLines.push('  TOP FILES STILL IN INITIAL LOAD:');
				for (const [f, b] of topFiles) {
					chainLines.push(`    ${(b / 1024).toFixed(1).padStart(7)} KB  ${f}`);
				}
			}
			for (const [importer, targets] of [...edges.entries()].sort((a, b) => a[0].localeCompare(b[0]))) {
				chainLines.push(`  IMPORTER: ${importer}`);
				for (const t of [...targets].sort()) {
					chainLines.push(`    -> ${t}`);
				}
			}
		}
		if (existsSync(join(repo, '.agent'))) writeFileSync(join(repo, '.agent/import-chains.txt'), chainLines.join('\n'));
	}
}

// --- Recursos que se cargan por URL
const copy = (from, to) => { mkdirSync(dirname(to), { recursive: true }); cpSync(realpathSync(from), to, { recursive: true, dereference: true }); };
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
// Las webviews comprueban su propia direccion: se admite tambien `localhost` (ver webviewElement.ts), solo desde nuestra ventana.
// La pagina autoriza su script por huella, asi que hay que recalcularla.
{
	const page = join(out, 'vs/workbench/contrib/webview/browser/pre/index.html');
	const html = readFileSync(page, 'utf8').replaceAll('\r\n', '\n');
	const check = 'if (hostname === parentOriginHash ||';
	const hash = text => `sha256-${createHash('sha256').update(text.match(/<script async type="module">(.*?)<\/script>/s)?.[1] ?? '').digest('base64')}`;
	if (!html.includes(check) || !html.includes(hash(html))) {
		throw new Error('webview/browser/pre/index.html ha cambiado');
	}
	const patched = html.replace(check, "if ((hostname === 'localhost' && parentOrigin === `http://127.0.0.1:${location.port}`) || hostname === parentOriginHash ||");
	writeFileSync(page, patched.replace(hash(html), () => hash(patched)));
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
