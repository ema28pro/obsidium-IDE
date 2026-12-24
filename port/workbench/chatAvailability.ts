// Espejo de chat.disableAIFeatures en localStorage y aviso de recarga al cambiar.

import { mainWindow } from 'vs/base/browser/window.js';
import { Disposable } from 'vs/base/common/lifecycle.js';
import { localize } from 'vs/nls.js';
import { ChatAIDisabledSettingId } from 'vs/platform/chat/common/chatSettings.js';
import { IConfigurationService } from 'vs/platform/configuration/common/configuration.js';
import {
	ConfigurationScope,
	Extensions as ConfigurationExtensions,
	IConfigurationRegistry,
} from 'vs/platform/configuration/common/configurationRegistry.js';
import { INotificationHandle, INotificationService, Severity } from 'vs/platform/notification/common/notification.js';
import { IProductService } from 'vs/platform/product/common/productService.js';
import { Registry } from 'vs/platform/registry/common/platform.js';
import { IWorkbenchContribution, WorkbenchPhase, registerWorkbenchContribution2 } from 'vs/workbench/common/contributions.js';
import { IExtensionsWorkbenchService } from 'vs/workbench/contrib/extensions/common/extensions.js';
import { EnablementState, IWorkbenchExtensionEnablementService } from 'vs/workbench/services/extensionManagement/common/extensionManagement.js';
import { IHostService } from 'vs/workbench/services/host/browser/host.js';
import { CHAT_DISABLE_AI_LOCALSTORAGE_KEY, COPILOT_MODE_SETTING, CopilotMode, wasChatLoadedAtStartup } from './startupChat';

function writeSkipChatMirror(skip: boolean): void {
	try {
		mainWindow.localStorage.setItem(CHAT_DISABLE_AI_LOCALSTORAGE_KEY, String(skip));
	} catch {
		// Ignorar si el navegador bloquea el almacenamiento local.
	}
}

class ChatAvailabilityContribution extends Disposable implements IWorkbenchContribution {
	static readonly ID = 'workbench.contrib.obsidiumChatAvailability';

	private reloadPrompt: INotificationHandle | undefined;

	constructor(
		@IConfigurationService private readonly configurationService: IConfigurationService,
		@INotificationService private readonly notificationService: INotificationService,
		@IHostService private readonly hostService: IHostService,
		@IProductService private readonly productService: IProductService,
		@IExtensionsWorkbenchService private readonly extensionsWorkbenchService: IExtensionsWorkbenchService,
		@IWorkbenchExtensionEnablementService extensionEnablementService: IWorkbenchExtensionEnablementService,
	) {
		super();

		// Si el bloque de chat no cargo, registramos el ajuste para que el usuario pueda volver a activarlo.
		const configurationRegistry = Registry.as<IConfigurationRegistry>(ConfigurationExtensions.Configuration);
		if (!configurationRegistry.getConfigurationProperties()[ChatAIDisabledSettingId]) {
			configurationRegistry.registerConfiguration({
				id: 'chatSidebar',
				title: localize('interactiveSessionConfigurationTitle', 'Chat'),
				type: 'object',
				properties: {
					[ChatAIDisabledSettingId]: {
						type: 'boolean',
						description: localize(
							'chat.disableAIFeatures',
							'Disable and hide built-in AI features provided by GitHub Copilot, including chat and inline suggestions.',
						),
						default: false,
						scope: ConfigurationScope.WINDOW,
					},
				},
			});
		}

		this.syncMirror();
		// Un perfil nuevo trae Copilot desactivado hasta usar el chat, que en este modo no existe.
		if (this.completionsOnly) {
			void this.syncExtension();
		}
		this._register(
			this.configurationService.onDidChangeConfiguration(e => {
				if (e.affectsConfiguration(ChatAIDisabledSettingId) || e.affectsConfiguration(COPILOT_MODE_SETTING)) {
					// El aviso de recargar sale cuando Copilot ya quedo guardado.
					void this.syncExtension().finally(() => this.syncMirror());
				}
			}),
		);
		// "Enable All Extensions" activa Copilot sin tocar el ajuste: sin esto volveria sin su chat.
		this._register(
			extensionEnablementService.onEnablementChanged(changed => {
				const id = this.productService.defaultChatAgent?.chatExtensionId.toLowerCase();
				if (
					wasChatLoadedAtStartup() === false &&
					changed.some(e => e.identifier.id.toLowerCase() === id && extensionEnablementService.isEnabled(e)) &&
					this.configurationService.getValue<boolean>(ChatAIDisabledSettingId) === true
				) {
					void this.configurationService.updateValue(ChatAIDisabledSettingId, false);
				}
			}),
		);
	}

	private get aiDisabled(): boolean {
		return this.configurationService.getValue<boolean>(ChatAIDisabledSettingId) === true;
	}

	private get completionsOnly(): boolean {
		return this.configurationService.getValue<CopilotMode>(COPILOT_MODE_SETTING) === 'completionsOnly';
	}

	private get needsReload(): boolean {
		return wasChatLoadedAtStartup() === (this.aiDisabled || this.completionsOnly);
	}

	// Con el chat cargado, VS Code activa o desactiva Copilot al cambiar el ajuste. Sin el, nadie lo hacia y Copilot no volvia.
	private async syncExtension(): Promise<void> {
		const id = this.productService.defaultChatAgent?.chatExtensionId;
		if (!id || (wasChatLoadedAtStartup() !== false && (this.aiDisabled || !this.completionsOnly))) {
			return;
		}
		const copilot = (await this.extensionsWorkbenchService.queryLocal()).find(e => e.identifier.id.toLowerCase() === id.toLowerCase());
		const from = this.aiDisabled ? EnablementState.EnabledGlobally : EnablementState.DisabledGlobally;
		if (copilot?.enablementState !== from) {
			return;
		}
		await this.extensionsWorkbenchService.setEnablement(copilot, this.aiDisabled ? EnablementState.DisabledGlobally : EnablementState.EnabledGlobally);
		// Si no hace falta recargar la ventana, Copilot arranca o para en el momento.
		if (!this.needsReload) {
			await this.extensionsWorkbenchService.updateRunningExtensions();
		}
	}

	private syncMirror(): void {
		writeSkipChatMirror(this.aiDisabled || this.completionsOnly);
		if (!this.productService.defaultChatAgent) {
			return;
		}
		if (!this.needsReload) {
			this.reloadPrompt?.close();
			this.reloadPrompt = undefined;
			return;
		}
		this.reloadPrompt ??= this.notificationService.prompt(
			Severity.Info,
			localize('obsidium.chat.reloadRequired', 'Reload the window for the AI features setting change to take effect.'),
			[
				{
					label: localize('obsidium.chat.reload', 'Reload'),
					run: () => void this.hostService.reload(),
				},
			],
		);
	}
}

registerWorkbenchContribution2(
	ChatAvailabilityContribution.ID,
	ChatAvailabilityContribution,
	WorkbenchPhase.AfterRestored,
);
