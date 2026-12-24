// Registro de servicios nulos cuando el bloque de chat no se carga al iniciar.
// Solo se llama desde workbench.ts en la rama sin chat: nunca se registran si el chat esta cargado.

import { localize } from 'vs/nls.js';
import { Extensions, IConfigurationRegistry } from 'vs/platform/configuration/common/configurationRegistry.js';
import { Registry } from 'vs/platform/registry/common/platform.js';
import { registerNoChatCoreServices } from './chatServices';
import { registerNoChatAgentHostServices } from './agentHost';
import { registerNoChatExtHostCustomers } from './extHostCustomers';
import { registerNoChatLanguageModelServices } from './languageModels';
import { registerNoChatPluginServices } from './plugins';
import { registerNoChatSessionServices } from './sessions';
import { registerNoChatUiServices } from './ui';

// Copilot solo da sugerencias con este ajuste activo, y lo define el chat: sin el, nunca saldria ninguna.
function registerCompletionsSetting(): void {
	Registry.as<IConfigurationRegistry>(Extensions.Configuration).registerConfiguration({
		id: 'chatSidebar',
		type: 'object',
		properties: {
			'chat.extensionUnification.enabled': {
				type: 'boolean',
				description: localize('chat.extensionUnification.enabled', "Enables the unification of GitHub Copilot extensions. When enabled, all GitHub Copilot functionality is served from the GitHub Copilot Chat extension. When disabled, the GitHub Copilot and GitHub Copilot Chat extensions operate independently."),
				default: true,
			},
		},
	});
}

export function registerNoChatServices(): void {
	registerCompletionsSetting();
	registerNoChatUiServices();
	registerNoChatCoreServices();
	registerNoChatLanguageModelServices();
	registerNoChatPluginServices();
	registerNoChatAgentHostServices();
	registerNoChatSessionServices();
	registerNoChatExtHostCustomers();
}
