// Plugin de esbuild para diferir grupos de contribuciones de VS Code tras el primer pintado.
// Controlado por OBSIDIUM_DEFER (lista separada por comas:
//   chat, sessions, agenthost, notebook, debug, testing, mcp, exthost).
import { readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';

export const KNOWN_DEFER_GROUPS = new Set(['chat', 'sessions', 'agenthost', 'notebook', 'debug', 'testing', 'mcp', 'exthost']);

export function parseDeferGroups(raw) {
	const groups = new Set();
	for (const part of String(raw ?? '').split(',')) {
		const name = part.trim().toLowerCase();
		if (!name) {
			continue;
		}
		if (!KNOWN_DEFER_GROUPS.has(name)) {
			console.warn(`[obsidium-defer] grupo desconocido ignorado: "${name}" (validos: ${[...KNOWN_DEFER_GROUPS].join(', ')})`);
			continue;
		}
		groups.add(name);
	}
	return groups;
}

// Importaciones de efectos secundarios movidas al chunk diferido por grupo.
export const GROUP_SIDE_EFFECT_IMPORTS = {
	sessions: [
		{
			file: /^workbench\/workbench\.common\.main\.ts$/,
			imports: [
				'./contrib/sessions/browser/editorWindow/editorWindowSessions.contribution.js',
				'./contrib/sessions/browser/agentFeedback/editorWindowAgentFeedback.contribution.js',
				'./contrib/sessionChanges/browser/sessionChanges.contribution.js',
				'./contrib/sessions/browser/sessionInputBanners/sessionWorktreeCleanup.contribution.js',
				'./contrib/sessions/browser/chatView/chatViewOpenInChatPart.contribution.js',
				'./contrib/sessions/providers/agentsView/browser/agentsViewProviders.contribution.js',
				'./contrib/sessions/browser/agentsView/agentHostWorktreeComposerFolders.js',
				'./contrib/sessions/browser/agentsView/agentHostWorktreeChatResolver.contribution.js',
				'./contrib/sessions/browser/chatView/chatViewSessionsList.contribution.js',
				'./contrib/sessions/browser/openOn/sessionOpenOn.contribution.js',
				'./contrib/sessions/browser/sessionPorts/editorWindowSessionPorts.contribution.js',
				'./contrib/sessions/providers/remoteAgentHost/browser/editorCloudSandboxPorts.contribution.js',
			],
		},
	],
	testing: [
		{
			file: /^workbench\/workbench\.common\.main\.ts$/,
			imports: [
				'./contrib/testing/browser/testing.contribution.js',
			],
		},
		{
			file: /^workbench\/api\/browser\/extensionHost\.contribution\.ts$/,
			imports: [
				'./mainThreadTesting.js',
			],
		},
	],
	debug: [
		{
			file: /^workbench\/workbench\.common\.main\.ts$/,
			imports: [
				'./contrib/debug/browser/debug.contribution.js',
				'./contrib/debug/browser/debugEditorContribution.js',
				'./contrib/debug/browser/breakpointEditorContribution.js',
				'./contrib/debug/browser/callStackEditorContribution.js',
				'./contrib/debug/browser/repl.js',
				'./contrib/debug/browser/debugViewlet.js',
			],
		},
		{
			file: /^workbench\/workbench\.web\.main\.ts$/,
			imports: [
				'./contrib/debug/browser/extensionHostDebugService.js',
			],
		},
		{
			file: /^workbench\/api\/browser\/extensionHost\.contribution\.ts$/,
			imports: [
				'./mainThreadDebugService.js',
			],
		},
	],
	notebook: [
		{
			file: /^workbench\/workbench\.common\.main\.ts$/,
			imports: [
				'./contrib/notebook/browser/notebook.contribution.js',
				'./contrib/interactive/browser/interactive.contribution.js',
				'./contrib/replNotebook/browser/repl.contribution.js',
			],
		},
		{
			file: /^workbench\/api\/browser\/extensionHost\.contribution\.ts$/,
			imports: [
				'./mainThreadNotebook.js',
				'./mainThreadNotebookKernels.js',
				'./mainThreadNotebookDocumentsAndEditors.js',
				'./mainThreadNotebookRenderers.js',
				'./mainThreadNotebookSaveParticipant.js',
				'./mainThreadInteractive.js',
			],
		},
	],
	mcp: [
		{
			file: /^workbench\/workbench\.common\.main\.ts$/,
			imports: [
				'../platform/mcp/common/mcpResourceScannerService.js',
				'./contrib/mcp/browser/mcp.contribution.js',
				'./contrib/mcp/browser/mcp.view.contribution.js',
			],
		},
		{
			file: /^workbench\/workbench\.web\.main\.ts$/,
			imports: [
				'./services/mcp/browser/mcpWorkbenchManagementService.js',
			],
		},
		{
			file: /^workbench\/api\/browser\/extensionHost\.contribution\.ts$/,
			imports: [
				'./mainThreadMcp.js',
			],
		},
	],
	agenthost: [
		{
			file: /^workbench\/workbench\.common\.main\.ts$/,
			imports: [
				'./services/agentHost/common/agentHostResourceService.js',
				'../platform/agentHost/browser/agentHostConnectionsService.js',
				'../platform/agentHost/browser/remoteAgentHostLocationPreferenceService.js',
			],
		},
		{
			file: /^workbench\/workbench\.web\.main\.ts$/,
			imports: [
				'./services/agentHost/browser/webAgentHostEnablementService.js',
			],
		},
		{
			file: /^workbench\/api\/browser\/extensionHost\.contribution\.ts$/,
			imports: [
				'./mainThreadBrowserTunnelProxy.js',
				'./mainThreadRemoteAgentHosts.js',
			],
		},
	],
	chat: [
		{
			file: /^workbench\/workbench\.common\.main\.ts$/,
			imports: [
				'./contrib/chat/browser/chat.shared.contribution.js',
				'./contrib/chat/browser/sessionObserver/sessionObserver.contribution.js',
				'./contrib/chat/browser/chat.contribution.js',
				'./contrib/chat/browser/agentSessions/agentHost/agentHost.contribution.js',
				'./contrib/chat/browser/remoteAgentHost/remoteAgentHost.contribution.js',
				'./contrib/chat/browser/chat.view.contribution.js',
				'./contrib/inlineChat/browser/inlineChat.contribution.js',
				'./contrib/agentsVoice/browser/agentsVoice.contribution.js',
				'./contrib/chat/browser/chatSessions/chatSessions.contribution.js',
				'./contrib/chat/browser/agentSessions/agentHost/agentHostWorktree.contribution.js',
				'./contrib/chat/browser/contextContrib/chatContext.contribution.js',
				'./contrib/imageCarousel/browser/imageCarousel.contribution.js',
				'./contrib/chat/browser/onboarding/modelPickerTryout.contribution.js',
				'./contrib/chat/browser/onboarding/agentsWindowTryouts.contribution.js',
				'./contrib/chat/browser/onboarding/chatInputSpotlightTour.js',
				'./contrib/chat/browser/onboarding/agentPickerSpotlight.contribution.js',
			],
		},
		{
			file: /^workbench\/api\/browser\/extensionHost\.contribution\.ts$/,
			imports: [
				'./mainThreadAgentEditorComments.js',
				'./mainThreadLanguageModels.js',
				'./mainThreadChatAgents2.js',
				'./mainThreadChatArtifactIntegrations.js',
				'./mainThreadChatCodeMapper.js',
				'./mainThreadLanguageModelTools.js',
				'./mainThreadChatContext.js',
				'./mainThreadChatDebug.js',
				'./mainThreadChatStatus.js',
				'./mainThreadChatQuota.js',
				'./mainThreadChatInputNotification.js',
				'./mainThreadChatOutputRenderer.js',
				'./mainThreadChatSessions.js',
			],
		},
		{
			file: /^workbench\/contrib\/terminal\/terminal\.all\.ts$/,
			imports: [
				'../terminalContrib/chatAgentTools/browser/terminal.chatAgentTools.contribution.js',
				'../terminalContrib/chat/browser/terminal.chat.contribution.js',
				'../terminalContrib/voice/browser/terminal.voice.contribution.js',
			],
		},
	],
};

function mustReplace(text, target, replacement, label) {
	if (text.includes(target)) {
		return text.replace(target, () => replacement);
	}
	const crlfTarget = target.replaceAll('\n', '\r\n');
	if (text.includes(crlfTarget)) {
		return text.replace(crlfTarget, () => replacement.replaceAll('\n', '\r\n'));
	}
	throw new Error(`[obsidium-defer] no se encontro el patron esperado en ${label}`);
}

function stripSideEffectImport(text, spec, label) {
	const escaped = spec.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
	const re = new RegExp(`^\\s*import\\s+['"]${escaped}['"];?\\s*$`, 'm');
	if (!re.test(text)) {
		throw new Error(`[obsidium-defer] no se encontro "import '${spec}'" en ${label}`);
	}
	return text.replace(re, `// [obsidium-defer] diferido: ${spec}`);
}

function stripLine(text, exactLine, label) {
	return mustReplace(text, exactLine, `// [obsidium-defer] diferido: ${exactLine}`, label);
}

export function createDeferPlugin({ repo, src, deferGroups }) {
	const chunkGroups = [...deferGroups].filter(g => g !== 'exthost' && GROUP_SIDE_EFFECT_IMPORTS[g]);
	const deferExthost = deferGroups.has('exthost');
	const hasAnyDefer = chunkGroups.length > 0 || deferExthost;

	const srcVs = resolve(src, 'src/vs');
	const portWorkbench = resolve(repo, 'port/workbench');
	const runtimePath = join(portWorkbench, 'deferredRuntime.ts').replaceAll('\\', '/');

	// Nombre del chunk combinado (un unico chunk dinamico evita fragmentar la carga inicial en decenas de archivos).
	const bundleSlug = `defer-${chunkGroups.join('-')}`;

	const stripByFile = new Map();
	for (const group of chunkGroups) {
		for (const rule of GROUP_SIDE_EFFECT_IMPORTS[group]) {
			const key = rule.file.source;
			if (!stripByFile.has(key)) {
				stripByFile.set(key, { re: rule.file, specs: [] });
			}
			const entry = stripByFile.get(key);
			for (const spec of rule.imports) {
				entry.specs.push({ spec, group });
			}
		}
	}

	const toVsRelative = absPath => relative(srcVs, absPath).replaceAll('\\', '/');

	const buildVirtualGroupCode = group => {
		const rules = GROUP_SIDE_EFFECT_IMPORTS[group] ?? [];
		const lines = [];
		for (const rule of rules) {
			let baseRel;
			if (rule.file.source.includes('workbench\\.common\\.main')) {
				baseRel = 'workbench/workbench.common.main.ts';
			} else if (rule.file.source.includes('workbench\\.web\\.main')) {
				baseRel = 'workbench/workbench.web.main.ts';
			} else if (rule.file.source.includes('extensionHost\\.contribution')) {
				baseRel = 'workbench/api/browser/extensionHost.contribution.ts';
			} else if (rule.file.source.includes('terminal\\.all')) {
				baseRel = 'workbench/contrib/terminal/terminal.all.ts';
			} else {
				throw new Error(`[obsidium-defer] base desconocida para ${rule.file}`);
			}
			const baseDir = dirname(join(srcVs, baseRel));
			for (const spec of rule.imports) {
				const absTarget = resolve(baseDir, spec.replace(/\.js$/, '.ts')).replaceAll('\\', '/');
				lines.push(`import ${JSON.stringify(absTarget)};`);
			}
		}

		const extPath = join(srcVs, 'platform/instantiation/common/extensions.ts').replaceAll('\\', '/');
		if (group === 'chat') {
			const expPath = join(srcVs, 'workbench/contrib/chat/browser/actions/exportAgentHostDebugLogsAction.ts').replaceAll('\\', '/');
			lines.push(`import { InstantiationType as __IT_c, registerSingleton as __RS_c } from ${JSON.stringify(extPath)};`);
			lines.push(`import { BrowserAgentHostDebugLogsExportService as __BAHDLES, IAgentHostDebugLogsExportService as __IAHDLES } from ${JSON.stringify(expPath)};`);
			lines.push(`__RS_c(__IAHDLES, __BAHDLES, __IT_c.Delayed);`);
		}
		if (group === 'mcp') {
			const mgmtPath = join(srcVs, 'platform/mcp/common/mcpManagement.ts').replaceAll('\\', '/');
			const galPath = join(srcVs, 'platform/mcp/common/mcpGalleryService.ts').replaceAll('\\', '/');
			const allowPath = join(srcVs, 'platform/mcp/common/allowedMcpServersService.ts').replaceAll('\\', '/');
			const manIdPath = join(srcVs, 'platform/mcp/common/mcpGalleryManifest.ts').replaceAll('\\', '/');
			const manImplPath = join(srcVs, 'workbench/services/mcp/browser/mcpGalleryManifestService.ts').replaceAll('\\', '/');
			lines.push(`import { InstantiationType as __IT_m, registerSingleton as __RS_m } from ${JSON.stringify(extPath)};`);
			lines.push(`import { IAllowedMcpServersService as __IAMS, IMcpGalleryService as __IMGS } from ${JSON.stringify(mgmtPath)};`);
			lines.push(`import { McpGalleryService as __MGS } from ${JSON.stringify(galPath)};`);
			lines.push(`import { AllowedMcpServersService as __AMSS } from ${JSON.stringify(allowPath)};`);
			lines.push(`import { IMcpGalleryManifestService as __IMGMS } from ${JSON.stringify(manIdPath)};`);
			lines.push(`import { WorkbenchMcpGalleryManifestService as __WMGMS } from ${JSON.stringify(manImplPath)};`);
			lines.push(`__RS_m(__IMGS, __MGS, __IT_m.Delayed);`);
			lines.push(`__RS_m(__IAMS, __AMSS, __IT_m.Delayed);`);
			lines.push(`__RS_m(__IMGMS, __WMGMS, __IT_m.Delayed);`);
		}
		if (group === 'agenthost') {
			const oauthPath = join(srcVs, 'platform/agentHost/common/agentHostMcpOAuthMetadataService.ts').replaceAll('\\', '/');
			const agentSvcPath = join(srcVs, 'platform/agentHost/common/agentService.ts').replaceAll('\\', '/');
			const clientPath = join(srcVs, 'workbench/services/agentHost/browser/editorRemoteAgentHostServiceClient.ts').replaceAll('\\', '/');
			const remIdPath = join(srcVs, 'platform/agentHost/common/remoteAgentHostService.ts').replaceAll('\\', '/');
			const remImplPath = join(srcVs, 'platform/agentHost/browser/remoteAgentHostServiceImpl.ts').replaceAll('\\', '/');
			lines.push(`import { InstantiationType as __IT_a, registerSingleton as __RS_a } from ${JSON.stringify(extPath)};`);
			lines.push(`import { AgentHostMcpOAuthMetadataService as __AHMOMS, IAgentHostMcpOAuthMetadataService as __IAHMOMS } from ${JSON.stringify(oauthPath)};`);
			lines.push(`import { IAgentHostService as __IAHS } from ${JSON.stringify(agentSvcPath)};`);
			lines.push(`import { EditorRemoteAgentHostServiceClient as __ERAHSC } from ${JSON.stringify(clientPath)};`);
			lines.push(`import { IRemoteAgentHostService as __IRAHS } from ${JSON.stringify(remIdPath)};`);
			lines.push(`import { EditorWindowRemoteAgentHostService as __EWRAHS } from ${JSON.stringify(remImplPath)};`);
			lines.push(`__RS_a(__IAHMOMS, __AHMOMS, __IT_a.Delayed);`);
			lines.push(`__RS_a(__IAHS, __ERAHSC, __IT_a.Delayed);`);
			lines.push(`__RS_a(__IRAHS, __EWRAHS, __IT_a.Delayed);`);
		}
		return lines;
	};

	return {
		hasAnyDefer,
		chunkGroups,
		plugin: {
			name: 'obsidium-defer',
			setup(build) {
				if (!hasAnyDefer) {
					return;
				}

				// Modulo virtual del chunk diferido combinado
				build.onResolve({ filter: /^obsidium-defer:/ }, args => ({
					path: args.path.slice('obsidium-defer:'.length),
					namespace: 'obsidium-defer',
				}));

				build.onLoad({ filter: /.*/, namespace: 'obsidium-defer' }, () => {
					const allLines = [];
					for (const group of chunkGroups) {
						allLines.push(`// --- grupo diferido: ${group} ---`);
						allLines.push(...buildVirtualGroupCode(group));
					}
					return {
						contents: allLines.join('\n') + '\n',
						loader: 'ts',
						resolveDir: srcVs,
					};
				});

				if (chunkGroups.length > 0) {
					// 1a. Hook registerSingleton -> inyecta servicios tardios en el root ServiceCollection
					build.onLoad({ filter: /[\\/]platform[\\/]instantiation[\\/]common[\\/]extensions\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = `import { notifyLateSingleton as __obsidiumNotifyLateSingleton } from ${JSON.stringify(runtimePath)};\n` + text;
						text = mustReplace(
							text,
							'_registry.push([id, ctorOrDescriptor]);',
							'_registry.push([id, ctorOrDescriptor]);\n\t__obsidiumNotifyLateSingleton(id, ctorOrDescriptor);',
							'instantiation/common/extensions.ts'
						);
						return { contents: text, loader: 'ts' };
					});

					// 1b. Hook InstantiationService -> proxy diferido transparente si un consumidor temprano
					// solicita un servicio antes de que terminen de cargar los chunks diferidos.
					build.onLoad({ filter: /[\\/]platform[\\/]instantiation[\\/]common[\\/]instantiationService\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = `import { getDeferredServiceProxy as __obsidiumGetDeferredServiceProxy, isDeferredGroupsReady as __obsidiumIsDeferredGroupsReady } from ${JSON.stringify(runtimePath)};\n` + text;
						text = mustReplace(
							text,
							`		const instanceOrDesc = this._services.get(id);
		if (!instanceOrDesc && this._parent) {
			return this._parent._getServiceInstanceOrDescriptor(id);
		} else {
			return instanceOrDesc;
		}`,
							`		const instanceOrDesc = this._services.get(id);
		if (!instanceOrDesc && this._parent) {
			return this._parent._getServiceInstanceOrDescriptor(id);
		}
		if (!instanceOrDesc && !this._parent && !__obsidiumIsDeferredGroupsReady()) {
			return __obsidiumGetDeferredServiceProxy(id);
		}
		return instanceOrDesc;`,
							'instantiationService.ts'
						);
						return { contents: text, loader: 'ts' };
					});

					// 2. Hook WorkbenchContributionsRegistry -> agrupa contribuciones diferidas hasta evaluar todo el chunk
					// y espera los chunks diferidos antes de instanciar contribuciones AfterRestored/Eventually.
					build.onLoad({ filter: /[\\/]workbench[\\/]common[\\/]contributions\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = `import { isDeferringContributions as __obsidiumIsDeferringContributions, queueDeferredContribution as __obsidiumQueueDeferredContribution, registerContributionsFlusher as __obsidiumRegisterContributionsFlusher, whenDeferredGroupsReady as __obsidiumWhenDeferredGroupsReady } from ${JSON.stringify(runtimePath)};\n` + text;
						text = mustReplace(
							text,
							'const contribution: IWorkbenchContributionRegistration = { id, ctor };',
							'if (__obsidiumIsDeferringContributions()) { __obsidiumQueueDeferredContribution(id, ctor, instantiation); return; }\n\t\tconst contribution: IWorkbenchContributionRegistration = { id, ctor };',
							'workbench/common/contributions.ts'
						);
						text = mustReplace(
							text,
							`					if (phase === LifecyclePhase.Eventually) {
						await this.pendingRestoredContributions.p;
					}`,
							`					if (phase === LifecyclePhase.Restored) {
						await __obsidiumWhenDeferredGroupsReady();
					}
					if (phase === LifecyclePhase.Eventually) {
						await this.pendingRestoredContributions.p;
					}`,
							'workbench/common/contributions.ts (Restored gate)'
						);
						text += `\n__obsidiumRegisterContributionsFlusher((id, ctor, instantiation) => WorkbenchContributionsRegistry.INSTANCE.registerWorkbenchContribution2(id as any, ctor as any, instantiation as any));\n`;
						return { contents: text, loader: 'ts' };
					});

					// 3. Hook WorkbenchKeybindingService -> refresca el resolver al terminar la carga diferida
					build.onLoad({ filter: /[\\/]workbench[\\/]services[\\/]keybinding[\\/]browser[\\/]keybindingService\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = `import { registerKeybindingRefresher as __obsidiumRegisterKeybindingRefresher } from ${JSON.stringify(runtimePath)};\n` + text;
						text = mustReplace(
							text,
							'this._cachedResolver = null;',
							'this._cachedResolver = null;\n\t\tthis._register({ dispose: __obsidiumRegisterKeybindingRefresher(() => this.updateResolver()) });',
							'keybindingService.ts'
						);
						return { contents: text, loader: 'ts' };
					});

					// 4. Hook CodeEditorContributions & CodeEditorWidget -> acopla contribuciones/acciones tardias a editores ya abiertos
					build.onLoad({ filter: /[\\/]editor[\\/]browser[\\/]widget[\\/]codeEditor[\\/]codeEditorContributions\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = mustReplace(
							text,
							'\tpublic get(id: string): IEditorContribution | null {',
							`\tpublic _obsidiumAddLateContributions(contributions: readonly IEditorContributionDescription[]): void {
		if (!this._editor || !this._instantiationService) {
			return;
		}
		for (const desc of contributions) {
			if (this._instances.has(desc.id) || this._pending.has(desc.id)) {
				continue;
			}
			this._pending.set(desc.id, desc);
			if (this._finishedInstantiation[desc.instantiation]) {
				this._instantiateById(desc.id);
			}
		}
	}

	public get(id: string): IEditorContribution | null {`,
							'codeEditorContributions.ts'
						);
						return { contents: text, loader: 'ts' };
					});

					build.onLoad({ filter: /[\\/]editor[\\/]browser[\\/]widget[\\/]codeEditor[\\/]codeEditorWidget\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = `import { registerCodeEditorRefresher as __obsidiumRegisterCodeEditorRefresher } from ${JSON.stringify(runtimePath)};\n` + text;
						text = mustReplace(
							text,
							'this._codeEditorService.addCodeEditor(this);',
							`if (!codeEditorWidgetOptions.contributions) {
			this._register({
				dispose: __obsidiumRegisterCodeEditorRefresher(() => {
					(this._contributions as unknown as { _obsidiumAddLateContributions?: (c: readonly IEditorContributionDescription[]) => void })._obsidiumAddLateContributions?.(EditorExtensionsRegistry.getEditorContributions());
					for (const action of EditorExtensionsRegistry.getEditorActions()) {
						if (this._actions.has(action.id)) {
							continue;
						}
						this._actions.set(action.id, new InternalEditorAction(
							action.id,
							action.label,
							action.alias,
							action.metadata,
							action.precondition ?? undefined,
							(args: unknown): Promise<void> => this._instantiationService.invokeFunction(accessor => Promise.resolve(action.runEditorCommand(accessor, this, args))),
							this._contextKeyService
						));
					}
				})
			});
		}
		this._codeEditorService.addCodeEditor(this);`,
							'codeEditorWidget.ts'
						);
						return { contents: text, loader: 'ts' };
					});
				}

				// 5. Hook Workbench.initServices + Workbench.startup
				build.onLoad({ filter: /[\\/]workbench[\\/]browser[\\/]workbench\.ts$/ }, args => {
					let text = readFileSync(args.path, 'utf8');
					text = `import { attachWorkbenchServices as __obsidiumAttachWorkbenchServices, onWorkbenchStarted as __obsidiumOnWorkbenchStarted } from ${JSON.stringify(runtimePath)};\n` + text;
					text = mustReplace(
						text,
						'const instantiationService = new InstantiationService(serviceCollection, true);',
						'const instantiationService = new InstantiationService(serviceCollection, true);\n\t\t__obsidiumAttachWorkbenchServices(serviceCollection, instantiationService);',
						'workbench.ts (initServices)'
					);
					text = mustReplace(
						text,
						'this.restore(lifecycleService);',
						'this.restore(lifecycleService);\n\t\t\t\t__obsidiumOnWorkbenchStarted();',
						'workbench.ts (startup)'
					);
					return { contents: text, loader: 'ts' };
				});

				// 6. Hook ExtensionHostManager y ExtensionService -> sincronizar con chunks diferidos / primer pintado
				if (chunkGroups.length > 0) {
					build.onLoad({ filter: /[\\/]workbench[\\/]services[\\/]extensions[\\/]common[\\/]extensionHostManager\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = `import { whenDeferredGroupsReady as __obsidiumWhenDeferredGroupsReady } from ${JSON.stringify(runtimePath)};\n` + text;
						text = mustReplace(
							text,
							'return this._createExtensionHostCustomers(this.kind, protocol);',
							'return __obsidiumWhenDeferredGroupsReady().then(() => this._createExtensionHostCustomers(this.kind, protocol));',
							'extensionHostManager.ts'
						);
						return { contents: text, loader: 'ts' };
					});
				}

				if (chunkGroups.length > 0 || deferExthost) {
					build.onLoad({ filter: /[\\/]workbench[\\/]services[\\/]extensions[\\/]browser[\\/]extensionService\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = `import { whenAfterFirstPaint as __obsidiumWhenAfterFirstPaint, whenDeferredGroupsReady as __obsidiumWhenDeferredGroupsReady } from ${JSON.stringify(runtimePath)};\n` + text;
						if (deferExthost) {
							text = mustReplace(
								text,
								'await this._initializeIfNeeded();',
								'await __obsidiumWhenAfterFirstPaint();\n\t\t\tawait this._initializeIfNeeded();',
								'extensionService.ts (exthost)'
							);
						}
						if (chunkGroups.length > 0) {
							text = mustReplace(
								text,
								'await super._initialize();',
								'await __obsidiumWhenDeferredGroupsReady();\n\t\tawait super._initialize();',
								'extensionService.ts (deferred groups)'
							);
						}
						return { contents: text, loader: 'ts' };
					});
				}

				// 7a. Extraer imports de efectos secundarios (y singletons diferidos) de workbench.common.main, extensionHost.contribution y terminal.all
				build.onLoad({ filter: /[\\/]workbench[\\/](workbench\.common\.main|api[\\/]browser[\\/]extensionHost\.contribution|contrib[\\/]terminal[\\/]terminal\.all)\.ts$/ }, args => {
					const rel = toVsRelative(args.path);
					let text = readFileSync(args.path, 'utf8');
					let touched = false;
					for (const { re, specs } of stripByFile.values()) {
						if (!re.test(rel)) continue;
						for (const { spec } of specs) {
							text = stripSideEffectImport(text, spec, rel);
							touched = true;
						}
					}
					if (rel === 'workbench/workbench.common.main.ts') {
						if (deferGroups.has('mcp')) {
							text = stripLine(text, "import { IAllowedMcpServersService, IMcpGalleryService } from '../platform/mcp/common/mcpManagement.js';", rel);
							text = stripLine(text, "import { McpGalleryService } from '../platform/mcp/common/mcpGalleryService.js';", rel);
							text = stripLine(text, "import { AllowedMcpServersService } from '../platform/mcp/common/allowedMcpServersService.js';", rel);
							text = stripLine(text, 'registerSingleton(IMcpGalleryService, McpGalleryService, InstantiationType.Delayed);', rel);
							text = stripLine(text, 'registerSingleton(IAllowedMcpServersService, AllowedMcpServersService, InstantiationType.Delayed);', rel);
							touched = true;
						}
						if (deferGroups.has('agenthost')) {
							text = stripLine(text, "import { AgentHostMcpOAuthMetadataService, IAgentHostMcpOAuthMetadataService } from '../platform/agentHost/common/agentHostMcpOAuthMetadataService.js';", rel);
							text = stripLine(text, 'registerSingleton(IAgentHostMcpOAuthMetadataService, AgentHostMcpOAuthMetadataService, InstantiationType.Delayed);', rel);
							touched = true;
						}
					}
					return touched ? { contents: text, loader: 'ts' } : null;
				});

				// 7b. Cortar cadenas estaticas puntuales (solo cuando el grupo correspondiente esta diferido)
				if (deferGroups.has('notebook')) {
					// searchResult.ts importaba NotebookEditorWidget entero (~410 KB transitivos) solo para `instanceof NotebookEditorWidget`.
					build.onLoad({ filter: /[\\/]workbench[\\/]contrib[\\/]search[\\/]browser[\\/]searchTreeModel[\\/]searchResult\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = mustReplace(
							text,
							"import { NotebookEditorWidget } from '../../../notebook/browser/notebookEditorWidget.js';",
							"import type { NotebookEditorWidget } from '../../../notebook/browser/notebookEditorWidget.js';",
							'searchResult.ts (type-only NotebookEditorWidget)'
						);
						text = mustReplace(
							text,
							'if (widget instanceof NotebookEditorWidget) {',
							"if (widget && typeof (widget as { onWillChangeModel?: unknown; onDidAttachViewModel?: unknown }).onWillChangeModel === 'function' && typeof (widget as { onDidAttachViewModel?: unknown }).onDidAttachViewModel === 'function') {",
							'searchResult.ts (structural check)'
						);
						return { contents: text, loader: 'ts' };
					});
				}

				// 8. workbench.web.main.ts: extraer imports/singletons diferidos, registrar loader y mantener zoomActions
				build.onLoad({ filter: /[\\/]workbench[\\/]workbench\.web\.main\.ts$/ }, args => {
					const rel = toVsRelative(args.path);
					let text = readFileSync(args.path, 'utf8');
					for (const { re, specs } of stripByFile.values()) {
						if (!re.test(rel)) continue;
						for (const { spec } of specs) {
							text = stripSideEffectImport(text, spec, rel);
						}
					}
					if (deferGroups.has('chat')) {
						text = stripLine(text, "import { BrowserAgentHostDebugLogsExportService, IAgentHostDebugLogsExportService } from './contrib/chat/browser/actions/exportAgentHostDebugLogsAction.js';", rel);
						text = stripLine(text, 'registerSingleton(IAgentHostDebugLogsExportService, BrowserAgentHostDebugLogsExportService, InstantiationType.Delayed);', rel);
					}
					if (deferGroups.has('mcp')) {
						text = stripLine(text, "import { IMcpGalleryManifestService } from '../platform/mcp/common/mcpGalleryManifest.js';", rel);
						text = stripLine(text, "import { WorkbenchMcpGalleryManifestService } from './services/mcp/browser/mcpGalleryManifestService.js';", rel);
						text = stripLine(text, 'registerSingleton(IMcpGalleryManifestService, WorkbenchMcpGalleryManifestService, InstantiationType.Delayed);', rel);
					}
					if (deferGroups.has('agenthost')) {
						text = stripLine(text, "import { IAgentHostService } from '../platform/agentHost/common/agentService.js';", rel);
						text = stripLine(text, "import { EditorRemoteAgentHostServiceClient } from './services/agentHost/browser/editorRemoteAgentHostServiceClient.js';", rel);
						text = stripLine(text, "import { IRemoteAgentHostService } from '../platform/agentHost/common/remoteAgentHostService.js';", rel);
						text = stripLine(text, "import { EditorWindowRemoteAgentHostService } from '../platform/agentHost/browser/remoteAgentHostServiceImpl.js';", rel);
						text = stripLine(text, 'registerSingleton(IAgentHostService, EditorRemoteAgentHostServiceClient, InstantiationType.Delayed);', rel);
						text = stripLine(text, 'registerSingleton(IRemoteAgentHostService, EditorWindowRemoteAgentHostService, InstantiationType.Delayed);', rel);
					}
					const zoomPath = join(portWorkbench, 'zoomActions.ts').replaceAll('\\', '/');
					const importPath = join(portWorkbench, 'importActions.ts').replaceAll('\\', '/');
					const performancePath = join(portWorkbench, 'performanceSettings.ts').replaceAll('\\', '/');
					const loaderExpr = chunkGroups.length > 0 ? `() => import(${JSON.stringify(`obsidium-defer:${bundleSlug}`)})` : '';
					text += `\nimport ${JSON.stringify(zoomPath)};\nimport ${JSON.stringify(importPath)};\nimport ${JSON.stringify(performancePath)};\n`;
					text += `import { setDeferredLoaders as __obsidiumSetDeferredLoaders } from ${JSON.stringify(runtimePath)};\n`;
					text += `__obsidiumSetDeferredLoaders([${loaderExpr}]);\n`;
					return { contents: text, loader: 'ts' };
				});
			},
		},
	};
}

// Re-empaqueta SOLO los .css exclusivos de cada chunk diferido (sin duplicar los ya incluidos en workbench.css)
// e inyecta su carga dinamica por <link rel="stylesheet"> al ejecutarse el chunk.
export async function injectDeferredCssLoaders({ esbuild, src, out, metafile, obsidiumPlugin }) {
	const wbOutKey = Object.keys(metafile.outputs).find(k => k.replaceAll('\\', '/').endsWith('/vs/code/browser/workbench/workbench.js'));
	const wbCssKey = wbOutKey ? metafile.outputs[wbOutKey]?.cssBundle : undefined;
	const wbCssInputs = new Set(Object.keys(metafile.outputs[wbCssKey]?.inputs ?? {}));

	const injectedCss = [];
	for (const [outRel, info] of Object.entries(metafile.outputs)) {
		if (!outRel.endsWith('.js') || !info.cssBundle || outRel === wbOutKey) {
			continue;
		}
		const cssOutKey = info.cssBundle;
		const cssAbs = resolve(src, cssOutKey);
		const allDeferCss = Object.keys(metafile.outputs[cssOutKey]?.inputs ?? {}).filter(f => f.endsWith('.css'));
		const exclusiveCss = allDeferCss.filter(f => !wbCssInputs.has(f));

		if (exclusiveCss.length === 0) {
			rmSync(cssAbs, { force: true });
			metafile.outputs[cssOutKey].bytes = 0;
			continue;
		}

		const cssEntryOut = relative(out, cssAbs).replaceAll('\\', '/').replace(/\.css$/, '');
		const virtualCss = exclusiveCss.map(f => `@import ${JSON.stringify(resolve(src, f).replaceAll('\\', '/'))};`).join('\n');
		await esbuild.build({
			entryPoints: [{ in: 'obsidium-defer-css:entry', out: cssEntryOut }],
			outdir: out,
			absWorkingDir: src,
			bundle: true,
			minify: true,
			legalComments: 'none',
			logLevel: 'warning',
			loader: { '.ttf': 'file', '.svg': 'file', '.png': 'file', '.sh': 'file' },
			assetNames: 'media/[name]',
			plugins: [
				{
					name: 'obsidium-defer-css',
					setup(build) {
						build.onResolve({ filter: /^obsidium-defer-css:/ }, args => ({ path: args.path, namespace: 'obsidium-defer-css' }));
						build.onLoad({ filter: /.*/, namespace: 'obsidium-defer-css' }, () => ({ contents: virtualCss, loader: 'css', resolveDir: src }));
					},
				},
				obsidiumPlugin,
			],
		});

		const finalCssBytes = statSync(cssAbs).size;
		metafile.outputs[cssOutKey].bytes = finalCssBytes;

		const jsAbs = resolve(src, outRel);
		const cssRelFromJs = relative(dirname(jsAbs), cssAbs).replaceAll('\\', '/');
		const relHref = cssRelFromJs.startsWith('.') ? cssRelFromJs : `./${cssRelFromJs}`;
		const loaderSnippet = `{const l=document.createElement("link");l.rel="stylesheet";l.href=new URL(${JSON.stringify(relHref)},import.meta.url).href;document.head.appendChild(l);}\n`;
		writeFileSync(jsAbs, loaderSnippet + readFileSync(jsAbs, 'utf8'));
		injectedCss.push({ js: outRel, css: cssOutKey, cssBytes: finalCssBytes, cssFileCount: exclusiveCss.length });
	}
	return injectedCss;
}
