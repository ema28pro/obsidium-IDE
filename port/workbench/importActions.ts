// Importacion de configuracion y extensiones desde otros editores basados en VS Code.

import { localize, localize2 } from 'vs/nls.js';
import { CancellationTokenSource } from 'vs/base/common/cancellation.js';
import { DisposableStore } from 'vs/base/common/lifecycle.js';
import { URI } from 'vs/base/common/uri.js';
import { generateUuid } from 'vs/base/common/uuid.js';
import { Action2, registerAction2 } from 'vs/platform/actions/common/actions.js';
import {
	EXTENSION_INSTALL_SOURCE_CONTEXT,
	ExtensionInstallSource,
	IExtensionManagementService,
	IGlobalExtensionEnablementService,
} from 'vs/platform/extensionManagement/common/extensionManagement.js';
import { IInstantiationService, ServicesAccessor } from 'vs/platform/instantiation/common/instantiation.js';
import { ILogService } from 'vs/platform/log/common/log.js';
import { INotificationService, Severity } from 'vs/platform/notification/common/notification.js';
import { IProgressService, ProgressLocation } from 'vs/platform/progress/common/progress.js';
import { IQuickInputService, IQuickPickItem } from 'vs/platform/quickinput/common/quickInput.js';
import { IWorkbenchContribution, WorkbenchPhase, registerWorkbenchContribution2 } from 'vs/workbench/common/contributions.js';
import { EnablementState, IWorkbenchExtensionEnablementService } from 'vs/workbench/services/extensionManagement/common/extensionManagement.js';
import { IRemoteAgentService } from 'vs/workbench/services/remote/common/remoteAgentService.js';
import { IUserDataProfileService } from 'vs/workbench/services/userDataProfile/common/userDataProfile.js';
import { userFilesOnDisk } from './userFiles';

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
	readonly extensiones: string[];
	readonly deshabilitadas: string[];
};

type ImportResult = {
	readonly installed: number;
	readonly notFound: string[];
	readonly failed: string[];
};

type ImportOptions = {
	readonly ajustes: boolean;
	readonly extensiones: boolean;
};

let importRunning = false;

async function fetchJson<T>(url: string, init?: RequestInit): Promise<T> {
	const response = await fetch(url, { cache: 'no-store', ...init });
	if (!response.ok) {
		throw new Error(`HTTP ${response.status} (${url})`);
	}
	return await response.json() as T;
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

async function runImport(accessor: ServicesAccessor, editorId: string, editorNombre: string, options: ImportOptions): Promise<void> {
	const notificationService = accessor.get(INotificationService);
	if (importRunning) {
		notificationService.info(localize('import.alreadyRunning', 'An import is already in progress.'));
		return;
	}
	if (!options.ajustes && !options.extensiones) {
		return;
	}

	const userDataProfileService = accessor.get(IUserDataProfileService);
	const extensionManagementService = accessor.get(IExtensionManagementService);
	const extensionEnablementService = accessor.get(IWorkbenchExtensionEnablementService);
	const globalExtensionEnablementService = accessor.get(IGlobalExtensionEnablementService);
	const remoteAgentService = accessor.get(IRemoteAgentService);
	const progressService = accessor.get(IProgressService);
	const logService = accessor.get(ILogService);

	importRunning = true;
	const cts = new CancellationTokenSource();
	let copiedSettings = false;
	let result: ImportResult = { installed: 0, notFound: [], failed: [] };

	try {
		await progressService.withProgress(
			{
				location: ProgressLocation.Notification,
				title: localize('import.progressTitle', 'Importing from {0}...', editorNombre),
				cancellable: true,
			},
			async progress => {
				if (options.ajustes) {
					progress.report({ message: localize('import.step.settings', 'Copying settings, keybindings, and snippets...') });
					if (!await userFilesOnDisk()) {
						throw new Error('Los ajustes no estan en archivos');
					}
					const profile = userDataProfileService.currentProfile;
					// Un perfil puede compartir cada cosa con el general.
					const folder = (resource: URI) => resource.path.match(/^\/User\/profiles\/([^/]+)/)?.[1] ?? '';
					const target = new URLSearchParams({ settings: folder(profile.settingsResource), keybindings: folder(profile.keybindingsResource), snippets: folder(profile.snippetsHome) });
					copiedSettings = (await fetchJson<{ readonly copiados: boolean }>(`/importar/${encodeURIComponent(editorId)}?${target}`, { method: 'POST' })).copiados;
				}

				if (options.extensiones && !cts.token.isCancellationRequested) {
					const data = await fetchJson<EditorDataResponse>(`/importar/${encodeURIComponent(editorId)}`);
					const disabled = new Set(data.deshabilitadas.map(id => id.toLowerCase()));
					const disableInstalled = async () => {
						const installed = await extensionManagementService.getInstalled();
						for (const extension of installed) {
							if (disabled.has(extension.identifier.id.toLowerCase()) && extensionEnablementService.isEnabled(extension) && extensionEnablementService.canChangeEnablement(extension)) {
								await extensionEnablementService.setEnablement([extension], EnablementState.DisabledGlobally);
							}
						}
						return new Set(installed.map(extension => extension.identifier.id.toLowerCase()));
					};
					const installed = await disableInstalled();
					// Deshabilita antes de instalar para que no lleguen a activarse tras instalarse.
					for (const id of data.deshabilitadas) {
						if (!installed.has(id.toLowerCase())) {
							await globalExtensionEnablementService.disableExtension({ id });
						}
					}

					const ids = data.extensiones.filter(id => !installed.has(id.toLowerCase()));
					const channel = remoteAgentService.getConnection()?.getChannel('extensions');
					if (!ids.length || !channel) {
						return;
					}
					const pending = new Set(ids.map(id => id.toLowerCase()));
					const importId = generateUuid();
					const listeners = new DisposableStore();
					listeners.add(cts.token.onCancellationRequested(() => void channel.call('obsidiumCancelImport', [importId])));
					listeners.add(extensionManagementService.onInstallExtension(({ identifier }) => {
						if (pending.delete(identifier.id.toLowerCase())) {
							progress.report({
								message: localize('import.step.extension', 'Installing {0} ({1}/{2})...', identifier.id, ids.length - pending.size, ids.length),
								increment: 100 / ids.length,
							});
						}
					}));
					try {
						// Las consulta, descarga e instala el servidor; las ya instaladas salen solas en la lista.
						result = await channel.call<ImportResult>('obsidiumImport', [importId, ids, {
							isMachineScoped: false,
							context: { [EXTENSION_INSTALL_SOURCE_CONTEXT]: ExtensionInstallSource.SETTINGS_SYNC },
						}]);
					} finally {
						listeners.dispose();
					}
					await disableInstalled();
				}
			},
			() => cts.cancel(),
		);

		const parts: string[] = [
			cts.token.isCancellationRequested
				? localize('import.summary.cancelled', 'Import from {0} cancelled.', editorNombre)
				: localize('import.summary.done', 'Import from {0} finished.', editorNombre),
		];
		if (copiedSettings) {
			parts.push(localize('import.summary.settings', 'Settings copied.'));
		}
		if (options.extensiones) {
			parts.push(localize('import.summary.installed', '{0} extensions installed.', result.installed));
		}
		if (result.notFound.length > 0) {
			parts.push(localize('import.summary.notFound', 'Not in Open VSX: {0}.', result.notFound.join(', ')));
		}
		if (result.failed.length > 0) {
			parts.push(localize('import.summary.failed', 'Failed to install: {0}.', result.failed.join(', ')));
		}
		notificationService.notify({
			severity: result.failed.length > 0 ? Severity.Warning : Severity.Info,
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
