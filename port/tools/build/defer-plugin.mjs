// Plugin de esbuild para separar grupos opcionales de VS Code en chunks propios.
// Controlado por OBSIDIUM_DEFER (por defecto `chat` = chat + sessions + agenthost).
import { readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';

export const KNOWN_DEFER_GROUPS = new Set(['chat', 'notebook', 'debug', 'testing', 'mcp']);

const GROUP_EXPANSIONS = {
	chat: ['chat', 'sessions', 'agenthost'],
};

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

function expandGroup(group) {
	return GROUP_EXPANSIONS[group] ?? [group];
}

// Importaciones de efectos secundarios movidas al chunk opcional por grupo.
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

export function createDeferPlugin({ repo, src, deferGroups, ownWebMainModules = ['zoomActions.ts', 'importActions.ts', 'startupProgress.ts', 'performanceSettings.ts', 'chatAvailability.ts', 'disableAllExtensions.ts', 'copilotMode.ts', 'gitRepositories.ts', 'openFiles.ts'] }) {
	const chunkGroups = [...deferGroups].filter(g => expandGroup(g).some(sub => GROUP_SIDE_EFFECT_IMPORTS[sub]));
	const expandedSet = new Set(chunkGroups.flatMap(expandGroup));
	const hasAnyDefer = chunkGroups.length > 0;

	const srcVs = resolve(src, 'src/vs');
	const portWorkbench = resolve(repo, 'port/workbench');

	const stripByFile = new Map();
	for (const subGroup of expandedSet) {
		for (const rule of GROUP_SIDE_EFFECT_IMPORTS[subGroup] ?? []) {
			const key = rule.file.source;
			if (!stripByFile.has(key)) {
				stripByFile.set(key, { re: rule.file, specs: [] });
			}
			const entry = stripByFile.get(key);
			for (const spec of rule.imports) {
				entry.specs.push({ spec, group: subGroup });
			}
		}
	}

	const toVsRelative = absPath => relative(srcVs, absPath).replaceAll('\\', '/');

	const buildVirtualSubGroupCode = subGroup => {
		const rules = GROUP_SIDE_EFFECT_IMPORTS[subGroup] ?? [];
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
		if (subGroup === 'chat') {
			const expPath = join(srcVs, 'workbench/contrib/chat/browser/actions/exportAgentHostDebugLogsAction.ts').replaceAll('\\', '/');
			lines.push(`import { InstantiationType as __IT_c, registerSingleton as __RS_c } from ${JSON.stringify(extPath)};`);
			lines.push(`import { BrowserAgentHostDebugLogsExportService as __BAHDLES, IAgentHostDebugLogsExportService as __IAHDLES } from ${JSON.stringify(expPath)};`);
			lines.push(`__RS_c(__IAHDLES, __BAHDLES, __IT_c.Delayed);`);
		}
		if (subGroup === 'mcp') {
			const mgmtPath = join(srcVs, 'platform/mcp/common/mcpManagement.ts').replaceAll('\\', '/');
			const galPath = join(srcVs, 'platform/mcp/common/mcpGalleryService.ts').replaceAll('\\', '/');
			const allowPath = join(srcVs, 'platform/mcp/common/allowedMcpServersService.js').replaceAll('\\', '/');
			const manIdPath = join(srcVs, 'platform/mcp/common/mcpGalleryManifest.ts').replaceAll('\\', '/');
			const manImplPath = join(srcVs, 'workbench/services/mcp/browser/mcpGalleryManifestService.ts').replaceAll('\\', '/');
			lines.push(`import { InstantiationType as __IT_m, registerSingleton as __RS_m } from ${JSON.stringify(extPath)};`);
			lines.push(`import { IAllowedMcpServersService as __IAMS, IMcpGalleryService as __IMGS } from ${JSON.stringify(mgmtPath)};`);
			lines.push(`import { McpGalleryService as __MGS } from ${JSON.stringify(galPath)};`);
			lines.push(`import { AllowedMcpServersService as __AMSS } from ${JSON.stringify(allowPath.replace(/\.js$/, '.ts'))};`);
			lines.push(`import { IMcpGalleryManifestService as __IMGMS } from ${JSON.stringify(manIdPath)};`);
			lines.push(`import { WorkbenchMcpGalleryManifestService as __WMGMS } from ${JSON.stringify(manImplPath)};`);
			lines.push(`__RS_m(__IMGS, __MGS, __IT_m.Delayed);`);
			lines.push(`__RS_m(__IAMS, __AMSS, __IT_m.Delayed);`);
			lines.push(`__RS_m(__IMGMS, __WMGMS, __IT_m.Delayed);`);
		}
		if (subGroup === 'agenthost') {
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

				// Modulo virtual de cada grupo opcional (p. ej. `obsidium-defer:chat`).
				build.onResolve({ filter: /^obsidium-defer:/ }, args => ({
					path: args.path.slice('obsidium-defer:'.length),
					namespace: 'obsidium-defer',
				}));

				build.onLoad({ filter: /.*/, namespace: 'obsidium-defer' }, args => {
					const allLines = [];
					for (const subGroup of expandGroup(args.path)) {
						allLines.push(`// --- grupo: ${subGroup} ---`);
						allLines.push(...buildVirtualSubGroupCode(subGroup));
					}
					return {
						contents: allLines.join('\n') + '\n',
						loader: 'ts',
						resolveDir: srcVs,
					};
				});

				// Decision de carga de chat antes de crear el workbench.
				if (deferGroups.has('chat')) {
					// Notebooks, ventana interactiva y REPL arrastraban el chat entero por este import (ver inlineChatLookup.ts).
					const inlineChatLookupPath = join(portWorkbench, 'inlineChatLookup.ts');
					build.onResolve({ filter: /inlineChat[\\/]browser[\\/]inlineChatController\.js$/ }, args =>
						/[\\/]workbench[\\/]contrib[\\/](notebook|interactive|replNotebook)[\\/]/.test(args.importer) ? { path: inlineChatLookupPath } : null);
					const startupChatPath = join(portWorkbench, 'startupChat.ts').replaceAll('\\', '/');
					const noChatPath = join(portWorkbench, 'noChat/index.ts').replaceAll('\\', '/');
					build.onLoad({ filter: /[\\/]code[\\/]browser[\\/]workbench[\\/]workbench\.ts$/ }, args => {
						let text = readFileSync(args.path, 'utf8');
						text = `import { isChatStartupEnabled as __obsidiumIsChatStartupEnabled, setChatStartupFlag as __obsidiumSetChatStartupFlag, showChatChunkLoadError as __obsidiumShowChatChunkLoadError } from ${JSON.stringify(startupChatPath)};\n`
							+ `import { registerNoChatServices as __obsidiumRegisterNoChatServices } from ${JSON.stringify(noChatPath)};\n`
							+ text;
						text = mustReplace(
							text,
							'(function () {\n\n\t// This script running at all means the page scripts were not blocked or rewritten.',
							'(async function () {\n\n\t// This script running at all means the page scripts were not blocked or rewritten.',
							'code/browser/workbench/workbench.ts (async IIFE)'
						);
						text = mustReplace(
							text,
							'\t// Create workbench\n\tcreate(mainWindow.document.body, {',
							`\t// Decidir antes de crear el workbench: si falta chat, nunca se importa su chunk.\n`
							+ `\tconst __chatEnabled = __obsidiumIsChatStartupEnabled(config.productConfiguration, product);\n`
							+ `\t__obsidiumSetChatStartupFlag(__chatEnabled);\n`
							+ `\tif (__chatEnabled) {\n`
							+ `\t\ttry {\n`
							+ `\t\t\tawait import('obsidium-defer:chat');\n`
							+ `\t\t} catch (error) {\n`
							+ `\t\t\t__obsidiumShowChatChunkLoadError(mainWindow.document, error);\n`
							+ `\t\t\treturn;\n`
							+ `\t\t}\n`
							+ `\t} else {\n`
							+ `\t\t__obsidiumRegisterNoChatServices();\n`
							+ `\t}\n\n`
							+ `\t// Create workbench\n\tcreate(mainWindow.document.body, {`,
							'code/browser/workbench/workbench.ts (startup chat gate)'
						);
						return { contents: text, loader: 'ts' };
					});
				}

				// Exporta el registro de clientes nombrados: los clientes nulos de extension host se registran desde noChat/.
				build.onLoad({ filter: /[\\/]services[\\/]extensions[\\/]common[\\/]extHostCustomers\.ts$/ }, args => {
					const text = mustReplace(
						readFileSync(args.path, 'utf8'),
						'class ExtHostCustomersRegistryImpl {',
						'export class ExtHostCustomersRegistryImpl {',
						'extHostCustomers.ts (exportar registro)'
					);
					return { contents: text, loader: 'ts' };
				});
				// Extraer imports de efectos secundarios (y singletons diferidos) de workbench.common.main, extensionHost.contribution y terminal.all.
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
						if (expandedSet.has('mcp')) {
							text = stripLine(text, "import { IAllowedMcpServersService, IMcpGalleryService } from '../platform/mcp/common/mcpManagement.js';", rel);
							text = stripLine(text, "import { McpGalleryService } from '../platform/mcp/common/mcpGalleryService.js';", rel);
							text = stripLine(text, "import { AllowedMcpServersService } from '../platform/mcp/common/allowedMcpServersService.js';", rel);
							text = stripLine(text, 'registerSingleton(IMcpGalleryService, McpGalleryService, InstantiationType.Delayed);', rel);
							text = stripLine(text, 'registerSingleton(IAllowedMcpServersService, AllowedMcpServersService, InstantiationType.Delayed);', rel);
							touched = true;
						}
						if (expandedSet.has('agenthost')) {
							text = stripLine(text, "import { AgentHostMcpOAuthMetadataService, IAgentHostMcpOAuthMetadataService } from '../platform/agentHost/common/agentHostMcpOAuthMetadataService.js';", rel);
							text = stripLine(text, 'registerSingleton(IAgentHostMcpOAuthMetadataService, AgentHostMcpOAuthMetadataService, InstantiationType.Delayed);', rel);
							touched = true;
						}
					}
					return touched ? { contents: text, loader: 'ts' } : null;
				});

				// Cortar cadenas estaticas puntuales (solo cuando el grupo correspondiente esta separado).
				if (expandedSet.has('notebook')) {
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

				// workbench.web.main.ts: extraer imports/singletons separados e incluir los modulos propios de Obsidium.
				build.onLoad({ filter: /[\\/]workbench[\\/]workbench\.web\.main\.ts$/ }, args => {
					const rel = toVsRelative(args.path);
					let text = readFileSync(args.path, 'utf8');
					for (const { re, specs } of stripByFile.values()) {
						if (!re.test(rel)) continue;
						for (const { spec } of specs) {
							text = stripSideEffectImport(text, spec, rel);
						}
					}
					if (expandedSet.has('chat')) {
						text = stripLine(text, "import { BrowserAgentHostDebugLogsExportService, IAgentHostDebugLogsExportService } from './contrib/chat/browser/actions/exportAgentHostDebugLogsAction.js';", rel);
						text = stripLine(text, 'registerSingleton(IAgentHostDebugLogsExportService, BrowserAgentHostDebugLogsExportService, InstantiationType.Delayed);', rel);
					}
					if (expandedSet.has('mcp')) {
						text = stripLine(text, "import { IMcpGalleryManifestService } from '../platform/mcp/common/mcpGalleryManifest.js';", rel);
						text = stripLine(text, "import { WorkbenchMcpGalleryManifestService } from './services/mcp/browser/mcpGalleryManifestService.js';", rel);
						text = stripLine(text, 'registerSingleton(IMcpGalleryManifestService, WorkbenchMcpGalleryManifestService, InstantiationType.Delayed);', rel);
					}
					if (expandedSet.has('agenthost')) {
						text = stripLine(text, "import { IAgentHostService } from '../platform/agentHost/common/agentService.js';", rel);
						text = stripLine(text, "import { EditorRemoteAgentHostServiceClient } from './services/agentHost/browser/editorRemoteAgentHostServiceClient.js';", rel);
						text = stripLine(text, "import { IRemoteAgentHostService } from '../platform/agentHost/common/remoteAgentHostService.js';", rel);
						text = stripLine(text, "import { EditorWindowRemoteAgentHostService } from '../platform/agentHost/browser/remoteAgentHostServiceImpl.js';", rel);
						text = stripLine(text, 'registerSingleton(IAgentHostService, EditorRemoteAgentHostServiceClient, InstantiationType.Delayed);', rel);
						text = stripLine(text, 'registerSingleton(IRemoteAgentHostService, EditorWindowRemoteAgentHostService, InstantiationType.Delayed);', rel);
					}
					const ownImports = ownWebMainModules
						.map(name => `import ${JSON.stringify(join(portWorkbench, name).replaceAll('\\', '/'))};`)
						.join('\n');
					text += `\n${ownImports}\n`;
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
