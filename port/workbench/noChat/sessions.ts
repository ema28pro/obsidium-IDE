// Servicios de sesiones que usan la barra de titulo, la terminal y el navegador integrado. Ver registerNoChatServices.

import { Event } from 'vs/base/common/event.js';
import { Disposable, IDisposable } from 'vs/base/common/lifecycle.js';
import { ResourceMap } from 'vs/base/common/map.js';
import { constObservable } from 'vs/base/common/observable.js';
import { IContextKeyService } from 'vs/platform/contextkey/common/contextkey.js';
import { InstantiationType, registerSingleton } from 'vs/platform/instantiation/common/extensions.js';
import { AgentNetworkFilterService, IAgentNetworkFilterService } from 'vs/platform/networkFilter/common/networkFilterService.js';
import { ITerminalChatService } from 'vs/workbench/contrib/terminal/browser/terminal.js';
import { IFocusedSessionHostService, ISessionHost, SessionHostContent, SessionHostKind } from 'vs/workbench/services/sessions/browser/sessionHost.js';
import { ISessionWorkspacesService, IWorkspaceRecency } from 'vs/workbench/services/sessions/common/sessionWorkspaces.js';

const noChatError = (method: string) => new Error(`Chat no esta disponible en esta ventana (${method}).`);

// La barra de titulo lee la sesion enfocada: siempre hay una ventana, sin sesion ni chat.
export class NoChatFocusedSessionHostService implements IFocusedSessionHostService {
	declare readonly _serviceBrand: undefined;

	private readonly host: ISessionHost;
	readonly focusedHost;

	constructor(@IContextKeyService contextKeyService: IContextKeyService) {
		this.host = {
			_serviceBrand: undefined,
			id: 'obsidium.noChat',
			kind: SessionHostKind.MainWindow,
			parent: undefined,
			windowId: constObservable(undefined),
			content: constObservable<SessionHostContent>({ kind: 'empty' }),
			chatResource: constObservable(undefined),
			chat: constObservable(undefined),
			session: constObservable(undefined),
			contextKeyService,
			commandContext: { sessionHostId: 'obsidium.noChat' },
		};
		this.focusedHost = constObservable(this.host);
	}

	getFocusedHost(): ISessionHost { return this.host; }
}

export class NoChatSessionWorkspacesService implements ISessionWorkspacesService {
	declare readonly _serviceBrand: undefined;

	readonly enabled = constObservable(false);
	readonly managedWorkspaces = constObservable([]);
	readonly recentWorkspaceFiles = constObservable([]);
	readonly workspaces = constObservable([]);

	getWorkspace(): undefined { return undefined; }
	resolveWorkspaceFile(): Promise<never> { return Promise.reject(noChatError('resolveWorkspaceFile')); }
	createWorkspace(): Promise<never> { return Promise.reject(noChatError('createWorkspace')); }
	updateWorkspace(): Promise<never> { return Promise.reject(noChatError('updateWorkspace')); }
	restoreWorkspaceFile(): Promise<never> { return Promise.reject(noChatError('restoreWorkspaceFile')); }
	removeWorkspace(): Promise<void> { return Promise.resolve(); }
	openWorkspace(): Promise<never> { return Promise.reject(noChatError('openWorkspace')); }
	touchWorkspace(): void { /* sin chat */ }
	getRecencies(): ResourceMap<IWorkspaceRecency> { return new ResourceMap(); }
	refresh(): Promise<void> { return Promise.resolve(); }
}

export class NoChatTerminalChatService implements ITerminalChatService {
	declare readonly _serviceBrand: undefined;

	readonly onDidRegisterTerminalInstanceWithToolSession = Event.None;
	readonly onDidContinueInBackground = Event.None;

	registerTerminalInstanceWithToolSession(): void { /* sin chat */ }
	getTerminalInstanceByToolSessionId(): Promise<undefined> { return Promise.resolve(undefined); }
	registerTerminalInstanceWithExecutionId(): IDisposable { return Disposable.None; }
	getTerminalInstanceByExecutionId(): undefined { return undefined; }
	getToolSessionTerminalInstances(): readonly never[] { return []; }
	getToolSessionIdForInstance(): undefined { return undefined; }
	registerTerminalInstanceWithChatSession(): void { /* sin chat */ }
	getChatSessionResourceForInstance(): undefined { return undefined; }
	isBackgroundTerminal(): boolean { return false; }
	registerOutputSource(): IDisposable { return Disposable.None; }
	getOutputSource(): undefined { return undefined; }
	registerProgressPart(): IDisposable { return Disposable.None; }
	setFocusedProgressPart(): void { /* sin chat */ }
	clearFocusedProgressPart(): void { /* sin chat */ }
	getFocusedProgressPart(): undefined { return undefined; }
	getMostRecentProgressPart(): undefined { return undefined; }
	setChatSessionAutoApproval(): void { /* sin chat */ }
	hasChatSessionAutoApproval(): boolean { return false; }
	addSessionAutoApproveRule(): void { /* sin chat */ }
	getSessionAutoApproveRules(): Readonly<Record<string, never>> { return {}; }
	continueInBackground(): void { /* sin chat */ }
	registerAhpCommandSource(): IDisposable { return Disposable.None; }
	getAhpCommandSource(): undefined { return undefined; }
}

// Solo se llama cuando el chat no se carga: nunca al importar el modulo.
export function registerNoChatSessionServices(): void {
	registerSingleton(IFocusedSessionHostService, NoChatFocusedSessionHostService, InstantiationType.Delayed);
	registerSingleton(ISessionWorkspacesService, NoChatSessionWorkspacesService, InstantiationType.Delayed);
	registerSingleton(ITerminalChatService, NoChatTerminalChatService, InstantiationType.Delayed);
	// El de verdad: solo lee ajustes, y el navegador integrado lo usa tambien sin chat.
	registerSingleton(IAgentNetworkFilterService, AgentNetworkFilterService, InstantiationType.Delayed);
}
