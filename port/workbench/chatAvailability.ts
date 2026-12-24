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
import { INotificationService, Severity } from 'vs/platform/notification/common/notification.js';
import { IProductService } from 'vs/platform/product/common/productService.js';
import { Registry } from 'vs/platform/registry/common/platform.js';
import { IWorkbenchContribution, WorkbenchPhase, registerWorkbenchContribution2 } from 'vs/workbench/common/contributions.js';
import { IHostService } from 'vs/workbench/services/host/browser/host.js';
import { CHAT_DISABLE_AI_LOCALSTORAGE_KEY, wasChatLoadedAtStartup } from './startupChat';

function writeDisableAIMirror(disabled: boolean): void {
	try {
		mainWindow.localStorage.setItem(CHAT_DISABLE_AI_LOCALSTORAGE_KEY, String(disabled));
	} catch {
		// Ignorar si el navegador bloquea el almacenamiento local.
	}
}

class ChatAvailabilityContribution extends Disposable implements IWorkbenchContribution {
	static readonly ID = 'workbench.contrib.obsidiumChatAvailability';

	private promptedForReload = false;

	constructor(
		@IConfigurationService private readonly configurationService: IConfigurationService,
		@INotificationService private readonly notificationService: INotificationService,
		@IHostService private readonly hostService: IHostService,
		@IProductService private readonly productService: IProductService,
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
		this._register(
			this.configurationService.onDidChangeConfiguration(e => {
				if (e.affectsConfiguration(ChatAIDisabledSettingId)) {
					this.syncMirror();
				}
			}),
		);
	}

	private syncMirror(): void {
		const disabled = this.configurationService.getValue<boolean>(ChatAIDisabledSettingId) === true;
		writeDisableAIMirror(disabled);

		const chatLoadedAtStartup = wasChatLoadedAtStartup();
		if (!this.productService.defaultChatAgent || chatLoadedAtStartup === undefined) {
			return;
		}
		if (disabled === chatLoadedAtStartup && !this.promptedForReload) {
			this.promptedForReload = true;
			this.notificationService.prompt(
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
}

registerWorkbenchContribution2(
	ChatAvailabilityContribution.ID,
	ChatAvailabilityContribution,
	WorkbenchPhase.AfterRestored,
);
