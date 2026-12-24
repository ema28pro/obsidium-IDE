// Servicios nulos del agent host y de sesiones de edicion en linea. Ver registerNoChatServices.

import { Event } from 'vs/base/common/event.js';
import { Disposable, IDisposable } from 'vs/base/common/lifecycle.js';
import { constObservable } from 'vs/base/common/observable.js';
import { URI } from 'vs/base/common/uri.js';
import { IAgentHostConnectionsService } from 'vs/platform/agentHost/common/agentHostConnectionsService.js';
import { IAgentHostEnablementService } from 'vs/platform/agentHost/common/agentHostEnablementService.js';
import { IAgentHostService } from 'vs/platform/agentHost/common/agentService.js';
import { NullAgentHostService } from 'vs/platform/agentHost/browser/nullAgentHostService.js';
import { IRemoteAgentHostService } from 'vs/platform/agentHost/common/remoteAgentHostService.js';
import { InstantiationType, registerSingleton } from 'vs/platform/instantiation/common/extensions.js';
import { IAgentHostCustomizationService } from 'vs/workbench/contrib/chat/browser/agentSessions/agentHost/agentHostCustomizationService.js';
import { IInlineChatSessionService } from 'vs/workbench/contrib/inlineChat/browser/inlineChatSessionService.js';
import { IAICustomizationWorkspaceService } from 'vs/workbench/contrib/chat/common/aiCustomizationWorkspaceService.js';
import { ICustomizationHarnessService, IHarnessDescriptor } from 'vs/workbench/contrib/chat/common/customizationHarnessService.js';
import { ThemeIcon } from 'vs/base/common/themables.js';

const noChatError = (what: string) => new Error(`Chat no esta disponible en esta ventana (${what}).`);

// El de VS Code falla al leer `rootState`, y el menu de cuentas lo lee al arrancar: aqui es un estado que nunca llega.
export class NoChatAgentHostService extends NullAgentHostService {
	private readonly emptyState: NullAgentHostService['rootState'] = {
		value: undefined,
		verifiedValue: undefined,
		onDidChange: Event.None,
		onWillApplyAction: Event.None,
		onDidApplyAction: Event.None,
	};
	override get rootState() { return this.emptyState; }
	override dispatch(): void { /* sin agent host */ }
}

export class NoChatAgentHostEnablementService implements IAgentHostEnablementService {
	declare readonly _serviceBrand: undefined;

	readonly enabled = constObservable(false);
	readonly managedSandboxEnforced = constObservable(false);
	readonly managedSandboxAllowsBypass = constObservable(false);
}

export class NoChatAgentHostConnectionsService implements IAgentHostConnectionsService {
	declare readonly _serviceBrand: undefined;

	readonly onDidChangeConnections = Event.None;
	readonly onDidChangeSessionResolution = Event.None;
	readonly connections: never[] = [];

	// Solo lo usa el chat (exportar registros del agente): sin chat no hay conexion ambiente.
	get ambientConnection(): never { throw noChatError('ambientConnection'); }

	getConnectionByAuthority(): undefined { return undefined; }
	getConnectionByAddress(): undefined { return undefined; }
	registerSessionResolutionPolicy(): IDisposable { return Disposable.None; }
	batchSessionResolutionChanges<T>(fn: () => T): T { return fn(); }
	registerSessionResource(backendSession: URI): URI { return backendSession; }
	unregisterSessionResource(): void { /* sin agent host */ }
	registerSessionResourceAlias(): IDisposable { return Disposable.None; }
	findSessionResource(): undefined { return undefined; }
	getSessionResource(): undefined { return undefined; }
	resolveSessionResourceIdentity(): undefined { return undefined; }
	resolveSessionResource(): undefined { return undefined; }
}

export class NoChatRemoteAgentHostService implements IRemoteAgentHostService {
	declare readonly _serviceBrand: undefined;

	readonly pendingConnections: never[] = [];
	readonly onDidChangePendingConnections = Event.None;
	readonly onDidChangeConnections = Event.None;
	readonly onDidChangeDisplayName = Event.None;
	readonly connections: never[] = [];
	readonly configuredEntries: never[] = [];
	readonly onDidChangeConfiguredEntries = Event.None;

	getConnectionDiagnostics(): never[] { return []; }
	getDisplayNameOverride(): undefined { return undefined; }
	setDisplayName(): void { /* sin agent host remoto */ }
	registerDisplayName(): IDisposable { return Disposable.None; }
	registerConnectionFactory(): IDisposable { return Disposable.None; }
	registerAutoConnectExclusion(): IDisposable { return Disposable.None; }
	getConnection(): undefined { return undefined; }
	getConnectionByAuthority(): undefined { return undefined; }
	waitForConnection(address: string): Promise<never> { return Promise.reject(noChatError(`waitForConnection ${address}`)); }
	removeRemoteAgentHost(): Promise<void> { return Promise.resolve(); }
	reconnect(): void { /* sin agent host remoto */ }
	reconnectNow(): void { /* sin agent host remoto */ }
	notifyConnectionClosed(): void { /* sin agent host remoto */ }
	getEntryByAddress(): undefined { return undefined; }
	triggerServerUpgrade(): Promise<never> { return Promise.reject(noChatError('triggerServerUpgrade')); }
}

export class NoChatAgentHostCustomizationService implements IAgentHostCustomizationService {
	declare readonly _serviceBrand: undefined;

	readonly onDidChangeCustomAgents = Event.None;
	readonly onDidChangeCustomizations = Event.None;

	getCustomAgents(): never[] { return []; }
	getCustomizations(): never[] { return []; }
	getClientPluginUri(): undefined { return undefined; }
	getHostCustomizationUri(): undefined { return undefined; }
	whenCustomizationsReady(): Promise<boolean> { return Promise.resolve(false); }
	getFolderPickerDecision(): undefined { return undefined; }
	getWorkingDirectory(): undefined { return undefined; }
	getWorkingDirectories(): never[] { return []; }
	getClientWorkingDirectoryUris(): never[] { return []; }
	getBackendChatResource(): undefined { return undefined; }
	getMcpServers(): never[] { return []; }
	getHostPermissions(): undefined { return undefined; }
	setHostPermissions(): void { /* sin agent host */ }
	addMcpServer(): void { /* sin agent host */ }
	authenticateMcpServer(): Promise<boolean> { return Promise.resolve(false); }
	setCustomizationEnablement(): void { /* sin agent host */ }
	showMcpServerLog(): Promise<void> { return Promise.resolve(); }
}

export class NoChatInlineChatSessionService implements IInlineChatSessionService {
	declare _serviceBrand: undefined;

	readonly onWillStartSession = Event.None;
	readonly onDidChangeSessions = Event.None;

	createSession(): Promise<never> { return Promise.reject(noChatError('createSession')); }
	getSessionByTextModel(): undefined { return undefined; }
	getSessionBySessionUri(): undefined { return undefined; }
}

// Sin harness activo: el descriptor vacio que el resto de la UI sabe tratar como "ninguno".
const noChatHarness: IHarnessDescriptor = { id: 'none', label: '', icon: ThemeIcon.fromId('blank') };
const noChatUri = URI.parse('obsidium-no-chat:/');

export class NoChatCustomizationHarnessService implements ICustomizationHarnessService {
	declare readonly _serviceBrand: undefined;

	readonly activeSessionResource = constObservable(noChatUri);
	readonly activeHarness = constObservable('none');
	readonly activeOperations = constObservable(undefined);
	readonly availableHarnesses = constObservable([]);
	readonly onDidChangeSlashCommands = Event.None;
	readonly onDidChangeCustomAgents = Event.None;

	findHarnessById(): undefined { return undefined; }
	getDescriptorForSession(): undefined { return undefined; }
	bindSession(): IDisposable { return Disposable.None; }
	getActiveDescriptor(): IHarnessDescriptor { return noChatHarness; }
	registerExternalHarness(): IDisposable { return Disposable.None; }
	getSlashCommands(): Promise<never[]> { return Promise.resolve([]); }
	getCustomAgents(): Promise<never[]> { return Promise.resolve([]); }
	resolvePromptSlashCommand(): Promise<undefined> { return Promise.resolve(undefined); }
	getSessionResourceForHarness(): URI { return noChatUri; }
}

export class NoChatAICustomizationWorkspaceService implements IAICustomizationWorkspaceService {
	declare readonly _serviceBrand: undefined;

	readonly activeProjectRoot = constObservable(undefined);
	readonly activeProjectLabel = constObservable(undefined);
	readonly managementSections: readonly never[] = [];
	readonly isSessionsWindow = false;
	readonly welcomePageFeatures = { showGettingStartedBanner: false };
	readonly hasOverrideProjectRoot = constObservable(false);

	getActiveProjectRoot(): undefined { return undefined; }
	commitFiles(): Promise<boolean> { return Promise.resolve(true); }
	deleteFiles(): Promise<boolean> { return Promise.resolve(true); }
	generateCustomization(): Promise<never> { return Promise.reject(new Error('Chat no esta disponible en esta ventana (generateCustomization).')); }
	setOverrideProjectRoot(): void { /* sin chat */ }
	clearOverrideProjectRoot(): void { /* sin chat */ }
	getFilteredPromptSlashCommands(): Promise<never[]> { return Promise.resolve([]); }
	getSkillUIIntegrations(): ReadonlyMap<string, string> { return new Map(); }
}

// Solo se llama cuando el chat no se carga: nunca al importar el modulo.
export function registerNoChatAgentHostServices(): void {
	registerSingleton(IAgentHostEnablementService, NoChatAgentHostEnablementService, InstantiationType.Delayed);
	registerSingleton(IAgentHostService, NoChatAgentHostService, InstantiationType.Delayed);
	registerSingleton(IAgentHostConnectionsService, NoChatAgentHostConnectionsService, InstantiationType.Delayed);
	registerSingleton(IRemoteAgentHostService, NoChatRemoteAgentHostService, InstantiationType.Delayed);
	registerSingleton(IAgentHostCustomizationService, NoChatAgentHostCustomizationService, InstantiationType.Delayed);
	registerSingleton(IInlineChatSessionService, NoChatInlineChatSessionService, InstantiationType.Delayed);
	registerSingleton(ICustomizationHarnessService, NoChatCustomizationHarnessService, InstantiationType.Delayed);
	registerSingleton(IAICustomizationWorkspaceService, NoChatAICustomizationWorkspaceService, InstantiationType.Delayed);
}
