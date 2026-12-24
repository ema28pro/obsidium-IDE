// Registro de servicios nulos cuando el bloque de chat no se carga al iniciar.
// Solo se llama desde workbench.ts en la rama sin chat: nunca se registran si el chat esta cargado.

import { localize } from 'vs/nls.js';
import { ChatAIDisabledSettingId } from 'vs/platform/chat/common/chatSettings.js';
import { ConfigurationScope, Extensions, IConfigurationRegistry } from 'vs/platform/configuration/common/configurationRegistry.js';
import { Registry } from 'vs/platform/registry/common/platform.js';
import { registerNoChatCoreServices } from './chatServices';
import { registerNoChatAgentHostServices } from './agentHost';
import { registerNoChatExtHostCustomers } from './extHostCustomers';
import { registerNoChatLanguageModelServices } from './languageModels';
import { registerNoChatPluginServices } from './plugins';
import { registerNoChatSessionServices } from './sessions';
import { registerNoChatUiServices } from './ui';

// Ajustes que define el chat y hacen falta sin el: el que lo vuelve a encender y el que permite a Copilot dar sugerencias.
function registerChatSettings(): void {
	Registry.as<IConfigurationRegistry>(Extensions.Configuration).registerConfiguration({
		id: 'chatSidebar',
		title: localize('interactiveSessionConfigurationTitle', 'Chat'),
		type: 'object',
		properties: {
			[ChatAIDisabledSettingId]: {
				type: 'boolean',
				description: localize('chat.disableAIFeatures', 'Disable and hide built-in AI features provided by GitHub Copilot, including chat and inline suggestions.'),
				default: false,
				scope: ConfigurationScope.WINDOW,
			},
			'chat.extensionUnification.enabled': { type: 'boolean', default: true, description: localize('obsidium.copilot.unification', 'Lets the GitHub Copilot extension provide inline suggestions.') },
		},
	});
}

export function registerNoChatServices(): void {
	registerChatSettings();
	registerNoChatUiServices();
	registerNoChatCoreServices();
	registerNoChatLanguageModelServices();
	registerNoChatPluginServices();
	registerNoChatAgentHostServices();
	registerNoChatSessionServices();
	registerNoChatExtHostCustomers();
}
