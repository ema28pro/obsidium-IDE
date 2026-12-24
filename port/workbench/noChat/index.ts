// Registro de servicios nulos cuando el bloque de chat no se carga al iniciar.
// Solo se llama desde workbench.ts en la rama sin chat: nunca se registran si el chat esta cargado.

import { registerNoChatCoreServices } from './chatServices';
import { registerNoChatAgentHostServices } from './agentHost';
import { registerNoChatExtHostCustomers } from './extHostCustomers';
import { registerNoChatLanguageModelServices } from './languageModels';
import { registerNoChatPluginServices } from './plugins';
import { registerNoChatSessionServices } from './sessions';
import { registerNoChatUiServices } from './ui';

export function registerNoChatServices(): void {
	registerNoChatUiServices();
	registerNoChatCoreServices();
	registerNoChatLanguageModelServices();
	registerNoChatPluginServices();
	registerNoChatAgentHostServices();
	registerNoChatSessionServices();
	registerNoChatExtHostCustomers();
}
