// Clientes nombrados de extension host vacios para las piezas de chat que no se cargan.
// Sin ellos el extension host no arranca (assertRegistered) y las llamadas dan "Unknown actor".
// Cada metodo: notificaciones no hacen nada; peticiones de chat/lm rechazan con un error claro.

import { MainContext } from 'vs/workbench/api/common/extHost.protocol.js';
import type {
	MainThreadAgentEditorCommentsShape,
	MainThreadLanguageModelsShape,
	MainThreadChatAgentsShape2,
	MainThreadChatArtifactIntegrationsShape,
	MainThreadCodeMapperShape,
	MainThreadLanguageModelToolsShape,
	MainThreadChatContextShape,
	MainThreadChatDebugShape,
	MainThreadChatStatusShape,
	MainThreadChatQuotaShape,
	MainThreadChatInputNotificationShape,
	MainThreadChatSessionsShape,
	MainThreadBrowserTunnelProxyShape,
	MainThreadRemoteAgentHostsShape,
} from 'vs/workbench/api/common/extHost.protocol.js';
import { ExtHostCustomersRegistryImpl } from 'vs/workbench/services/extensions/common/extHostCustomers.js';

const noChatError = (what: string) => new Error(`Chat no esta disponible en esta ventana (${what}).`);

class NoChatMainThreadAgentEditorComments implements MainThreadAgentEditorCommentsShape {
	dispose(): void { /* sin chat */ }
	$createAgentEditorComments(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$addComment(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$deleteComment(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$disposeAgentEditorComments(...args: unknown[]): Promise<void> { return Promise.resolve(); }
}

class NoChatMainThreadLanguageModels implements MainThreadLanguageModelsShape {
	dispose(): void { /* sin chat */ }
	$registerLanguageModelProvider(...args: unknown[]): void { /* sin chat */ }
	$onLMProviderChange(...args: unknown[]): void { /* sin chat */ }
	$unregisterProvider(...args: unknown[]): void { /* sin chat */ }
	$tryStartChatRequest(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$reportResponsePart(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$reportResponseDone(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$selectChatModels(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$selectChatModels')); }
	$countTokens(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$countTokens')); }
	$cancelLanguageModelChatRequest(...args: unknown[]): void { /* sin chat */ }
	$fileIsIgnored(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$fileIsIgnored')); }
	$registerFileIgnoreProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterFileIgnoreProvider(...args: unknown[]): void { /* sin chat */ }
}

class NoChatMainThreadChatAgents2 implements MainThreadChatAgentsShape2 {
	dispose(): void { /* sin chat */ }
	$registerAgent(...args: unknown[]): void { /* sin chat */ }
	$registerChatParticipantDetectionProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterChatParticipantDetectionProvider(...args: unknown[]): void { /* sin chat */ }
	$registerPromptFileProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterPromptFileProvider(...args: unknown[]): void { /* sin chat */ }
	$onDidChangePromptFiles(...args: unknown[]): void { /* sin chat */ }
	$registerChatSessionCustomizationProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterChatSessionCustomizationProvider(...args: unknown[]): void { /* sin chat */ }
	$onDidChangeCustomizations(...args: unknown[]): void { /* sin chat */ }
	$registerAgentCompletionsProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterAgentCompletionsProvider(...args: unknown[]): void { /* sin chat */ }
	$updateAgent(...args: unknown[]): void { /* sin chat */ }
	$unregisterAgent(...args: unknown[]): void { /* sin chat */ }
	$transferActiveChatSession(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$provideCustomAgents(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$provideCustomAgents')); }
	$provideInstructions(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$provideInstructions')); }
	$provideSkills(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$provideSkills')); }
	$provideSlashCommands(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$provideSlashCommands')); }
	$provideHooks(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$provideHooks')); }
	$providePlugins(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$providePlugins')); }
}

class NoChatMainThreadChatArtifactIntegrations implements MainThreadChatArtifactIntegrationsShape {
	dispose(): void { /* sin chat */ }
	$registerProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterProvider(...args: unknown[]): void { /* sin chat */ }
	$onDidChangeProvider(...args: unknown[]): void { /* sin chat */ }
	$onDidChangeIntegration(...args: unknown[]): void { /* sin chat */ }
	$onDidChangeDetails(...args: unknown[]): void { /* sin chat */ }
	$runAutomation(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$runAutomation')); }
	$writeAutomationState(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$writeAutomationState')); }
	$reconcileAutomationRun(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$disableAutomation(...args: unknown[]): Promise<void> { return Promise.resolve(); }
}

class NoChatMainThreadCodeMapper implements MainThreadCodeMapperShape {
	dispose(): void { /* sin chat */ }
	$registerCodeMapperProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterCodeMapperProvider(...args: unknown[]): void { /* sin chat */ }
	$handleProgress(...args: unknown[]): Promise<void> { return Promise.resolve(); }
}

class NoChatMainThreadLanguageModelTools implements MainThreadLanguageModelToolsShape {
	dispose(): void { /* sin chat */ }
	$getTools(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$getTools')); }
	$acceptToolProgress(...args: unknown[]): void { /* sin chat */ }
	$invokeTool(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$invokeTool')); }
	$countTokensForInvocation(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$countTokensForInvocation')); }
	$registerTool(...args: unknown[]): void { /* sin chat */ }
	$registerToolWithDefinition(...args: unknown[]): void { /* sin chat */ }
	$unregisterTool(...args: unknown[]): void { /* sin chat */ }
}

class NoChatMainThreadChatContext implements MainThreadChatContextShape {
	dispose(): void { /* sin chat */ }
	$registerChatWorkspaceContextProvider(...args: unknown[]): void { /* sin chat */ }
	$registerChatExplicitContextProvider(...args: unknown[]): void { /* sin chat */ }
	$registerChatResourceContextProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterChatContextProvider(...args: unknown[]): void { /* sin chat */ }
	$updateWorkspaceContextItems(...args: unknown[]): void { /* sin chat */ }
	$executeChatContextItemCommand(...args: unknown[]): Promise<void> { return Promise.resolve(); }
}

class NoChatMainThreadChatDebug implements MainThreadChatDebugShape {
	dispose(): void { /* sin chat */ }
	$registerChatDebugLogProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterChatDebugLogProvider(...args: unknown[]): void { /* sin chat */ }
	$acceptChatDebugEvent(...args: unknown[]): void { /* sin chat */ }
	$subscribeToCoreDebugEvents(...args: unknown[]): void { /* sin chat */ }
	$unsubscribeFromCoreDebugEvents(...args: unknown[]): void { /* sin chat */ }
}

class NoChatMainThreadChatStatus implements MainThreadChatStatusShape {
	dispose(): void { /* sin chat */ }
	$setEntry(...args: unknown[]): void { /* sin chat */ }
	$disposeEntry(...args: unknown[]): void { /* sin chat */ }
}

class NoChatMainThreadChatQuota implements MainThreadChatQuotaShape {
	dispose(): void { /* sin chat */ }
	$updateQuotas(...args: unknown[]): void { /* sin chat */ }
}

class NoChatMainThreadChatInputNotification implements MainThreadChatInputNotificationShape {
	dispose(): void { /* sin chat */ }
	$setNotification(...args: unknown[]): void { /* sin chat */ }
	$disposeNotification(...args: unknown[]): void { /* sin chat */ }
}

class NoChatMainThreadChatSessions implements MainThreadChatSessionsShape {
	dispose(): void { /* sin chat */ }
	$registerChatSessionItemController(...args: unknown[]): void { /* sin chat */ }
	$updateChatSessionItemControllerCapabilities(...args: unknown[]): void { /* sin chat */ }
	$unregisterChatSessionItemController(...args: unknown[]): void { /* sin chat */ }
	$updateChatSessionItems(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$addOrUpdateChatSessionItem(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$onDidCommitChatSessionItem(...args: unknown[]): void { /* sin chat */ }
	$registerChatSessionContentProvider(...args: unknown[]): void { /* sin chat */ }
	$unregisterChatSessionContentProvider(...args: unknown[]): void { /* sin chat */ }
	$onDidChangeChatSessionOptions(...args: unknown[]): void { /* sin chat */ }
	$onDidChangeChatSessionProviderOptions(...args: unknown[]): void { /* sin chat */ }
	$updateChatSessionInputState(...args: unknown[]): void { /* sin chat */ }
	$handleProgressChunk(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$handleAnchorResolve(...args: unknown[]): void { /* sin chat */ }
	$handleProgressComplete(...args: unknown[]): void { /* sin chat */ }
}

class NoChatMainThreadBrowserTunnelProxy implements MainThreadBrowserTunnelProxyShape {
	dispose(): void { /* sin chat */ }
	$openNetworkConnection(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$openNetworkConnection')); }
	$readNetworkConnection(...args: unknown[]): Promise<never> { return Promise.reject(noChatError('$readNetworkConnection')); }
	$writeNetworkConnection(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$endNetworkConnection(...args: unknown[]): Promise<void> { return Promise.resolve(); }
	$closeNetworkConnection(...args: unknown[]): void { /* sin chat */ }
}

class NoChatMainThreadRemoteAgentHosts implements MainThreadRemoteAgentHostsShape {
	dispose(): void { /* sin chat */ }
	$registerRemoteAgentHost(...args: unknown[]): void { /* sin chat */ }
	$unregisterRemoteAgentHost(...args: unknown[]): void { /* sin chat */ }
}

// Solo se llama cuando el chat no se carga: nunca al importar el modulo.
export function registerNoChatExtHostCustomers(): void {
	const registry = ExtHostCustomersRegistryImpl.INSTANCE;
	registry.registerNamedCustomer(MainContext.MainThreadAgentEditorComments, NoChatMainThreadAgentEditorComments);
	registry.registerNamedCustomer(MainContext.MainThreadLanguageModels, NoChatMainThreadLanguageModels);
	registry.registerNamedCustomer(MainContext.MainThreadChatAgents2, NoChatMainThreadChatAgents2);
	registry.registerNamedCustomer(MainContext.MainThreadChatArtifactIntegrations, NoChatMainThreadChatArtifactIntegrations);
	registry.registerNamedCustomer(MainContext.MainThreadCodeMapper, NoChatMainThreadCodeMapper);
	registry.registerNamedCustomer(MainContext.MainThreadLanguageModelTools, NoChatMainThreadLanguageModelTools);
	registry.registerNamedCustomer(MainContext.MainThreadChatContext, NoChatMainThreadChatContext);
	registry.registerNamedCustomer(MainContext.MainThreadChatDebug, NoChatMainThreadChatDebug);
	registry.registerNamedCustomer(MainContext.MainThreadChatStatus, NoChatMainThreadChatStatus);
	registry.registerNamedCustomer(MainContext.MainThreadChatQuota, NoChatMainThreadChatQuota);
	registry.registerNamedCustomer(MainContext.MainThreadChatInputNotification, NoChatMainThreadChatInputNotification);
	registry.registerNamedCustomer(MainContext.MainThreadChatSessions, NoChatMainThreadChatSessions);
	registry.registerNamedCustomer(MainContext.MainThreadBrowserTunnelProxy, NoChatMainThreadBrowserTunnelProxy);
	registry.registerNamedCustomer(MainContext.MainThreadRemoteAgentHosts, NoChatMainThreadRemoteAgentHosts);
}
