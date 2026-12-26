// Importacion de configuracion y extensiones desde otros editores basados en VS Code.

import { localize, localize2 } from 'vs/nls.js';
import { Limiter } from 'vs/base/common/async.js';
import { VSBuffer } from 'vs/base/common/buffer.js';
import { CancellationTokenSource } from 'vs/base/common/cancellation.js';
import { isCancellationError } from 'vs/base/common/errors.js';
import { basename, dirname, joinPath } from 'vs/base/common/resources.js';
import { URI } from 'vs/base/common/uri.js';
import { Action2, registerAction2 } from 'vs/platform/actions/common/actions.js';
import {
	EXTENSION_INSTALL_SKIP_PUBLISHER_TRUST_CONTEXT,
	EXTENSION_INSTALL_SOURCE_CONTEXT,
	ExtensionInstallSource,
	ExtensionManagementErrorCode,
	IExtensionGalleryService,
	IExtensionManagementService,
	IGalleryExtension,
	IGlobalExtensionEnablementService,
	ILocalExtension,
} from 'vs/platform/extensionManagement/common/extensionManagement.js';
import { IFileService } from 'vs/platform/files/common/files.js';
import { IInstantiationService, ServicesAccessor } from 'vs/platform/instantiation/common/instantiation.js';
import { ILogService } from 'vs/platform/log/common/log.js';
import { INotificationService, Severity } from 'vs/platform/notification/common/notification.js';
import { IProgressService, ProgressLocation } from 'vs/platform/progress/common/progress.js';
import { IQuickInputService, IQuickPickItem } from 'vs/platform/quickinput/common/quickInput.js';
import { IWorkbenchContribution, WorkbenchPhase, registerWorkbenchContribution2 } from 'vs/workbench/common/contributions.js';
import { EnablementState, IWorkbenchExtensionEnablementService } from 'vs/workbench/services/extensionManagement/common/extensionManagement.js';
import { IUserDataProfileService } from 'vs/workbench/services/userDataProfile/common/userDataProfile.js';

type DetectedEditor = {
	readonly id: string;
	readonly nombre: string;
	readonly ajustes: boolean;
	readonly extensiones: number;
};

type PendingImport = {
	readonly id: string;
	readonly ajustes: boolean;
	readonly extensiones: boolean;
};

type ImportStateResponse = {
	readonly editores: DetectedEditor[];
	readonly pendiente: PendingImport | null;
};

type EditorDataResponse = {
	readonly settings: string | null;
	readonly keybindings: string | null;
	readonly snippets: Array<{ readonly nombre: string; readonly texto: string }>;
	readonly extensiones: string[];
	readonly deshabilitadas: string[];
};

type ImportOptions = {
	readonly ajustes: boolean;
	readonly extensiones: boolean;
};

/** Descargas a la vez. El servidor descarga en paralelo y coloca las extensiones de una en una. */
const PARALLEL_INSTALLS = 4;

let importRunning = false;

async function fetchJson<T>(url: string, init?: RequestInit): Promise<T> {
	const response = await fetch(url, { cache: 'no-store', ...init });
	if (!response.ok) {
		throw new Error(`HTTP ${response.status} (${url})`);
	}
	return await response.json() as T;
}

async function backupAndWrite(fileService: IFileService, target: URI, text: string): Promise<void> {
	// Si la copia falla, el error sube y no se toca el archivo actual.
	if (await fileService.exists(target)) {
		const existing = await fileService.readFile(target);
		if (existing.value.toString() === text) {
			return; // Ya importado: repetirlo pisaria la copia del original.
		}
		if (existing.value.toString().trim().length > 0) {
			await fileService.writeFile(joinPath(dirname(target), `${basename(target)}.antes-de-importar`), existing.value);
		}
	}
	await fileService.writeFile(target, VSBuffer.fromString(text));
}

function isSafeSnippetName(name: string): boolean {
	return Boolean(name) && !name.includes('/') && !name.includes('\\') && name !== '.' && name !== '..';
}

function formatEditorDescription(editor: DetectedEditor): string {
	const parts: string[] = [];
	if (editor.ajustes) {
		parts.push(localize('import.desc.settings', 'Settings'));
	}
	if (editor.extensiones > 0) {
		parts.push(localize('import.desc.extensions', '{0} extensions', editor.extensiones));
	}
	return parts.join(' · ');
}

async function applyDisabled(
	extensions: readonly ILocalExtension[],
	extensionEnablementService: IWorkbenchExtensionEnablementService,
	disabledSet: ReadonlySet<string>,
	installedIds: Set<string>,
): Promise<void> {
	for (const ext of extensions) {
		const id = ext.identifier.id.toLowerCase();
		installedIds.add(id);
		if (disabledSet.has(id) && extensionEnablementService.isEnabled(ext) && extensionEnablementService.canChangeEnablement(ext)) {
			await extensionEnablementService.setEnablement([ext], EnablementState.DisabledGlobally);
		}
	}
}

async function runImport(accessor: ServicesAccessor, editorId: string, editorNombre: string, options: ImportOptions): Promise<void> {
	const notificationService = accessor.get(INotificationService);
	if (importRunning) {
		notificationService.info(localize('import.alreadyRunning', 'An import is already in progress.'));
		return;
	}
	if (!options.ajustes && !options.extensiones) {
		return;
	}

	const fileService = accessor.get(IFileService);
	const userDataProfileService = accessor.get(IUserDataProfileService);
	const extensionGalleryService = accessor.get(IExtensionGalleryService);
	const extensionManagementService = accessor.get(IExtensionManagementService);
	const extensionEnablementService = accessor.get(IWorkbenchExtensionEnablementService);
	const globalExtensionEnablementService = accessor.get(IGlobalExtensionEnablementService);
	const progressService = accessor.get(IProgressService);
	const logService = accessor.get(ILogService);

	importRunning = true;
	const cts = new CancellationTokenSource();
	let copiedSettings = false;
	let installedCount = 0;
	const notFound: string[] = [];
	const failed: string[] = [];
	let cancelled = false;

	try {
		const data = await fetchJson<EditorDataResponse>(`/importar/${encodeURIComponent(editorId)}`);

		await progressService.withProgress(
			{
				location: ProgressLocation.Notification,
				title: localize('import.progressTitle', 'Importing from {0}...', editorNombre),
				cancellable: true,
			},
			async progress => {
				if (cts.token.isCancellationRequested) {
					cancelled = true;
					return;
				}

				if (options.ajustes) {
					progress.report({ message: localize('import.step.settings', 'Copying settings, keybindings, and snippets...') });
					const profile = userDataProfileService.currentProfile;
					if (data.settings !== null) {
						await backupAndWrite(fileService, profile.settingsResource, data.settings);
						copiedSettings = true;
					}
					if (data.keybindings !== null) {
						await backupAndWrite(fileService, profile.keybindingsResource, data.keybindings);
						copiedSettings = true;
					}
					if (data.snippets.length > 0) {
						await fileService.createFolder(profile.snippetsHome);
						for (const snippet of data.snippets) {
							if (isSafeSnippetName(snippet.nombre)) {
								await backupAndWrite(fileService, joinPath(profile.snippetsHome, snippet.nombre), snippet.texto);
								copiedSettings = true;
							}
						}
					}
				}

				if (options.extensiones && data.extensiones.length > 0) {
					if (cts.token.isCancellationRequested) {
						cancelled = true;
						return;
					}
					const disabledSet = new Set(data.deshabilitadas.map(id => id.toLowerCase()));
					const installedIds = new Set<string>();
					await applyDisabled(await extensionManagementService.getInstalled(), extensionEnablementService, disabledSet, installedIds);

					// Deshabilita antes de instalar para que no lleguen a activarse tras instalarse.
					for (const id of data.deshabilitadas) {
						if (!installedIds.has(id.toLowerCase())) {
							await globalExtensionEnablementService.disableExtension({ id });
						}
					}

					const pendingIds = data.extensiones.filter(id => !installedIds.has(id.toLowerCase()));
					if (pendingIds.length === 0) {
						return;
					}
					const found = new Map<string, IGalleryExtension>();
					try {
						for (const gallery of await extensionGalleryService.getExtensions(pendingIds.map(id => ({ id })), cts.token)) {
							found.set(gallery.identifier.id.toLowerCase(), gallery);
						}
					} catch (error) {
						if (isCancellationError(error) || cts.token.isCancellationRequested) {
							cancelled = true;
						} else {
							failed.push(...pendingIds);
							logService.warn('[obsidium] la galeria no respondio al importar:', error);
						}
						return;
					}

					// Un paquete instala tambien otras: el aviso las trae todas, sin volver a leer las instaladas.
					const arrived: ILocalExtension[] = [];
					const listener = extensionManagementService.onDidInstallExtensions(results => {
						for (const { local } of results) {
							if (local) {
								arrived.push(local);
								installedIds.add(local.identifier.id.toLowerCase());
							}
						}
					});
					let started = 0;
					const install = async (id: string, gallery: IGalleryExtension): Promise<void> => {
						if (cts.token.isCancellationRequested) {
							cancelled = true;
							return;
						}
						progress.report({
							message: localize('import.step.extension', 'Installing {0} ({1}/{2})...', id, ++started, pendingIds.length),
							increment: 100 / pendingIds.length,
						});
						if (installedIds.has(id.toLowerCase())) {
							return; // Ya llego con un paquete.
						}
						try {
							await extensionManagementService.installFromGallery(gallery, {
								isMachineScoped: false,
								context: {
									[EXTENSION_INSTALL_SKIP_PUBLISHER_TRUST_CONTEXT]: true,
									[EXTENSION_INSTALL_SOURCE_CONTEXT]: ExtensionInstallSource.SETTINGS_SYNC,
								},
							});
							installedCount++;
							await applyDisabled(arrived.splice(0), extensionEnablementService, disabledSet, installedIds);
						} catch (error) {
							if (isCancellationError(error) || cts.token.isCancellationRequested) {
								cancelled = true;
							} else if ((error as { name?: string })?.name === ExtensionManagementErrorCode.NotFound) {
								notFound.push(id);
							} else {
								failed.push(id);
								logService.warn(`[obsidium] no se pudo importar la extension ${id}:`, error);
							}
						}
					};
					const limiter = new Limiter<void>(PARALLEL_INSTALLS);
					try {
						const alone: Array<[string, IGalleryExtension]> = [];
						for (const id of pendingIds) {
							const gallery = found.get(id.toLowerCase());
							if (!gallery) {
								notFound.push(id);
							} else if (gallery.properties.extensionPack?.length || gallery.properties.dependencies?.length) {
								// Las que traen otras, antes y de una en una: a la vez podrian instalar dos veces la misma.
								await install(id, gallery);
							} else {
								alone.push([id, gallery]);
							}
						}
						await Promise.all(alone.map(([id, gallery]) => limiter.queue(() => install(id, gallery))));
					} finally {
						listener.dispose();
						limiter.dispose();
					}
				}
			},
			() => cts.cancel(),
		);

		const parts: string[] = [
			cancelled
				? localize('import.summary.cancelled', 'Import from {0} cancelled.', editorNombre)
				: localize('import.summary.done', 'Import from {0} finished.', editorNombre),
		];
		if (copiedSettings) {
			parts.push(localize('import.summary.settings', 'Settings copied.'));
		}
		if (options.extensiones) {
			parts.push(localize('import.summary.installed', '{0} extensions installed.', installedCount));
		}
		if (notFound.length > 0) {
			parts.push(localize('import.summary.notFound', 'Not in Open VSX: {0}.', notFound.join(', ')));
		}
		if (failed.length > 0) {
			parts.push(localize('import.summary.failed', 'Failed to install: {0}.', failed.join(', ')));
		}
		notificationService.notify({
			severity: failed.length > 0 ? Severity.Warning : Severity.Info,
			message: parts.join(' '),
		});
	} catch (error) {
		logService.error('[obsidium] error importando configuracion:', error);
		notificationService.error(localize('import.error', 'Could not import from {0}.', editorNombre));
	} finally {
		cts.dispose();
		importRunning = false;
	}
}

class ObsidiumImportContribution implements IWorkbenchContribution {
	static readonly ID = 'workbench.contrib.obsidiumImport';

	constructor(
		@IInstantiationService instantiationService: IInstantiationService,
		@ILogService logService: ILogService,
	) {
		void this.importPending(instantiationService, logService);
	}

	private async importPending(instantiationService: IInstantiationService, logService: ILogService): Promise<void> {
		try {
			// Una sola ventana a la vez.
			await navigator.locks.request('obsidium-import', { ifAvailable: true }, async lock => {
				const state = lock && await fetchJson<ImportStateResponse>('/importar');
				const pending = state?.pendiente;
				if (!pending) {
					return;
				}
				const editorNombre = state.editores.find(e => e.id === pending.id)?.nombre ?? pending.id;
				await instantiationService.invokeFunction(accessor =>
					runImport(accessor, pending.id, editorNombre, {
						ajustes: pending.ajustes,
						extensiones: pending.extensiones,
					}),
				);
				// Al terminar, no antes: si se cierra la ventana a medias, sigue la proxima vez.
				await fetch('/importar', { method: 'DELETE', cache: 'no-store' });
			});
		} catch (error) {
			logService.warn('[obsidium] error comprobando importacion pendiente:', error);
		}
	}
}

registerWorkbenchContribution2(ObsidiumImportContribution.ID, ObsidiumImportContribution, WorkbenchPhase.AfterRestored);

registerAction2(class ObsidiumImportFromEditorAction extends Action2 {
	constructor() {
		super({
			id: 'obsidium.action.importFromEditor',
			title: localize2('importFromEditor', 'Import from Another Editor...'),
			category: localize2('obsidiumCategory', 'Obsidium'),
			f1: true,
		});
	}

	override async run(accessor: ServicesAccessor): Promise<void> {
		const quickInputService = accessor.get(IQuickInputService);
		const notificationService = accessor.get(INotificationService);
		const instantiationService = accessor.get(IInstantiationService);

		const state = await fetchJson<ImportStateResponse>('/importar');
		if (state.editores.length === 0) {
			notificationService.info(localize('import.noEditors', 'No compatible editors were detected on this computer.'));
			return;
		}

		type EditorPick = IQuickPickItem & { editor: DetectedEditor };
		const editorPicks: EditorPick[] = state.editores.map(editor => ({
			label: editor.nombre,
			description: formatEditorDescription(editor),
			editor,
		}));

		const chosenEditor = await quickInputService.pick(editorPicks, {
			title: localize('import.pickEditorTitle', 'Import from Another Editor'),
			placeHolder: localize('import.pickEditorPlaceholder', 'Select an editor to import from'),
		});
		if (!chosenEditor) {
			return;
		}

		type WhatPick = IQuickPickItem & { kind: 'settings' | 'extensions' };
		const whatPicks: WhatPick[] = [];
		if (chosenEditor.editor.ajustes) {
			whatPicks.push({
				kind: 'settings',
				label: localize('import.what.settings', 'Settings, keybindings, and snippets'),
				picked: true,
			});
		}
		if (chosenEditor.editor.extensiones > 0) {
			whatPicks.push({
				kind: 'extensions',
				label: localize('import.what.extensions', 'Extensions ({0})', chosenEditor.editor.extensiones),
				picked: true,
			});
		}
		if (whatPicks.length === 0) {
			notificationService.info(localize('import.nothingToImport', 'Nothing available to import from {0}.', chosenEditor.editor.nombre));
			return;
		}

		const chosenWhat = await quickInputService.pick(whatPicks, {
			canPickMany: true,
			title: localize('import.pickWhatTitle', 'Import from {0}', chosenEditor.editor.nombre),
			placeHolder: localize('import.pickWhatPlaceholder', 'Select what to import'),
		});
		if (!chosenWhat || chosenWhat.length === 0) {
			return;
		}

		const ajustes = chosenWhat.some(item => item.kind === 'settings');
		const extensiones = chosenWhat.some(item => item.kind === 'extensions');
		await instantiationService.invokeFunction(acc =>
			runImport(acc, chosenEditor.editor.id, chosenEditor.editor.nombre, { ajustes, extensiones }),
		);
	}
});
