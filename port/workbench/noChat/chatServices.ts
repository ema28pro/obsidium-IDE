// Servicios nulos del nucleo de chat (agentes, herramientas, sesiones, edicion). Ver registerNoChatServices.
// Regla: metodos sin resultado devuelven el "nada" del contrato; los que solo el chat pide fallan con error claro.

import { Event } from 'vs/base/common/event.js';
import { Disposable, IDisposable } from 'vs/base/common/lifecycle.js';
import { constObservable } from 'vs/base/common/observable.js';
import { ThemeIcon } from 'vs/base/common/themables.js';
import { IContextKeyService } from 'vs/platform/contextkey/common/contextkey.js';
import { InstantiationType, registerSingleton } from 'vs/platform/instantiation/common/extensions.js';
import { IChatOutputRendererService } from 'vs/workbench/contrib/chat/browser/chatOutputItemRenderer.js';
import { IChatService } from 'vs/workbench/contrib/chat/common/chatService/chatService.js';
import { IChatAgentService } from 'vs/workbench/contrib/chat/common/participants/chatAgents.js';
import { ILanguageModelToolsService, ToolAndToolSetEnablementMap, ToolSet } from 'vs/workbench/contrib/chat/common/tools/languageModelToolsService.js';
import { ILanguageModelToolsConfirmationService } from 'vs/workbench/contrib/chat/common/tools/languageModelToolsConfirmationService.js';
import { IChatEditingService } from 'vs/workbench/contrib/chat/common/editing/chatEditingService.js';
import { IChatUtilityModelService } from 'vs/workbench/contrib/chat/common/chatUtilityModelService.js';
import { noChatError } from './error';

export class NoChatAgentService implements IChatAgentService {
	declare _serviceBrand: undefined;

	readonly onDidChangeAgents = Event.None;
	readonly onWillInvokeAgent = Event.None;
	readonly hasToolsAgent = false;

	registerAgent(): IDisposable { return Disposable.None; }
	registerAgentImplementation(): IDisposable { return Disposable.None; }
	registerDynamicAgent(): IDisposable { return Disposable.None; }
	registerAgentCompletionProvider(): IDisposable { return Disposable.None; }
	getAgentCompletionItems(): Promise<never[]> { return Promise.resolve([]); }
	registerChatParticipantDetectionProvider(): IDisposable { return Disposable.None; }
	detectAgentOrCommand(): Promise<undefined> { return Promise.resolve(undefined); }
	hasChatParticipantDetectionProviders(): boolean { return false; }
	invokeAgent(): Promise<never> { return Promise.reject(noChatError('invokeAgent')); }
	setRequestTools(): void { /* sin chat */ }
	setYieldRequested(): void { /* sin chat */ }
	getFollowups(): Promise<never[]> { return Promise.resolve([]); }
	getChatTitle(): Promise<undefined> { return Promise.resolve(undefined); }
	getChatSummary(): Promise<undefined> { return Promise.resolve(undefined); }
	getAgent(): undefined { return undefined; }
	getAgentByFullyQualifiedId(): undefined { return undefined; }
	getAgents(): never[] { return []; }
	getActivatedAgents(): never[] { return []; }
	getAgentsByName(): never[] { return []; }
	agentHasDupeName(): boolean { return false; }
	getDefaultAgent(): undefined { return undefined; }
	getContributedDefaultAgent(): undefined { return undefined; }
	updateAgent(): void { /* sin chat */ }
}

export class NoChatToolsService implements ILanguageModelToolsService {
	declare _serviceBrand: undefined;

	// ToolSet reales: las extensiones y herramientas hacen addTool sobre ellos sin fallar.
	readonly vscodeToolSet: ToolSet;
	readonly executeToolSet: ToolSet;
	readonly readToolSet: ToolSet;
	readonly agentToolSet: ToolSet;

	readonly onDidChangeTools = Event.None;
	readonly onDidPrepareToolCallBecomeUnresponsive = Event.None;
	readonly onDidInvokeTool = Event.None;

	readonly toolSets = constObservable([]);

	constructor(@IContextKeyService contextKeyService: IContextKeyService) {
		const source = { type: 'internal', label: 'Obsidium' } as const;
		this.vscodeToolSet = new ToolSet('vscode', 'vscode', ThemeIcon.fromId('vscode'), source, undefined, undefined, undefined, undefined, undefined, contextKeyService);
		this.executeToolSet = new ToolSet('execute', 'execute', ThemeIcon.fromId('terminal'), source, undefined, undefined, undefined, undefined, undefined, contextKeyService);
		this.readToolSet = new ToolSet('read', 'read', ThemeIcon.fromId('book'), source, undefined, undefined, undefined, undefined, undefined, contextKeyService);
		this.agentToolSet = new ToolSet('agent', 'agent', ThemeIcon.fromId('hubot'), source, undefined, undefined, undefined, undefined, undefined, contextKeyService);
	}

	registerToolData(): IDisposable { return Disposable.None; }
	registerToolImplementation(): IDisposable { return Disposable.None; }
	registerTool(): IDisposable { return Disposable.None; }
	getTools(): never[] { return []; }
	observeTools() { return constObservable([]); }
	getAllToolsIncludingDisabled(): never[] { return []; }
	getTool(): undefined { return undefined; }
	getToolByName(): undefined { return undefined; }
	beginToolCall(): undefined { return undefined; }
	updateToolStream(): Promise<void> { return Promise.resolve(); }
	invokeTool(): Promise<never> { return Promise.reject(noChatError('invokeTool')); }
	cancelToolCallsForRequest(): void { /* sin chat */ }
	flushToolUpdates(): void { /* sin chat */ }
	getToolSetsForModel(): never[] { return []; }
	getToolSet(): undefined { return undefined; }
	getToolSetByName(): undefined { return undefined; }
	createToolSet(): never { throw noChatError('createToolSet'); }
	getFullReferenceNames(): never[] { return []; }
	getFullReferenceName(tool: { readonly id?: string; readonly toolReferenceName?: string }): string { return tool.toolReferenceName ?? tool.id ?? ''; }
	createFullReferenceNameResolver() { return (tool: { readonly id?: string; readonly toolReferenceName?: string }) => tool.toolReferenceName ?? tool.id ?? ''; }
	getFullReferenceNameMap(): Map<never, string> { return new Map<never, string>(); }
	getToolByFullReferenceName(): undefined { return undefined; }
	getDeprecatedFullReferenceNames(): Map<string, Set<string>> { return new Map(); }
	toToolAndToolSetEnablementMap(): ToolAndToolSetEnablementMap { return ToolAndToolSetEnablementMap.fromEntries([]); }
	toFullReferenceNames(): string[] { return []; }
	toToolReferences(): never[] { return []; }
}

export class NoChatToolsConfirmationService implements ILanguageModelToolsConfirmationService {
	declare readonly _serviceBrand: undefined;

	getPreConfirmAction(): undefined { return undefined; }
	getPostConfirmAction(): undefined { return undefined; }
	getPreConfirmActions(): never[] { return []; }
	getPostConfirmActions(): never[] { return []; }
	manageConfirmationPreferences(): void { /* sin chat */ }
	registerConfirmationContribution(): IDisposable { return Disposable.None; }
	toolCanManageConfirmation(): boolean { return false; }
	resetToolAutoConfirmation(): void { /* sin chat */ }
}

export class NoChatEditingService implements IChatEditingService {
	declare _serviceBrand: undefined;

	readonly editingSessionsObs = constObservable([]);

	startOrContinueGlobalEditingSession(): never { throw noChatError('startOrContinueGlobalEditingSession'); }
	getEditingSession(): undefined { return undefined; }
	createEditingSession(): never { throw noChatError('createEditingSession'); }
	registerEditReviewSession(): IDisposable { return Disposable.None; }
	transferEditingSession(): never { throw noChatError('transferEditingSession'); }
	registerEditingSessionProvider(): IDisposable { return Disposable.None; }
}

export class NoChatOutputRendererService implements IChatOutputRendererService {
	declare readonly _serviceBrand: undefined;

	registerRenderer(): IDisposable { return Disposable.None; }
	hasCodeBlockRenderer(): boolean { return false; }
	renderOutputPart(): Promise<never> { return Promise.reject(noChatError('renderOutputPart')); }
	renderCodeBlock(): Promise<never> { return Promise.reject(noChatError('renderCodeBlock')); }
}

export class NoChatUtilityModelService implements IChatUtilityModelService {
	declare readonly _serviceBrand: undefined;

	sendRequest(): Promise<undefined> { return Promise.resolve(undefined); }
}

export class NoChatService implements IChatService {
	declare _serviceBrand: undefined;

	transferredSessionResource: undefined = undefined;
	readonly editingSessions: never[] = [];

	readonly onDidSubmitRequest = Event.None;
	readonly onDidAcceptRequest = Event.None;
	readonly onDidCreateModel = Event.None;
	readonly chatModels = constObservable([]);
	readonly onDidPerformUserAction = Event.None;
	readonly onDidReceiveQuestionCarouselAnswer = Event.None;
	readonly onDidDisposeSession = Event.None;
	readonly requestInProgressObs = constObservable(false);

	isEnabled(): boolean { return false; }
	hasSessions(): boolean { return false; }
	startNewLocalSession(): never { throw noChatError('startNewLocalSession'); }
	getSession(): undefined { return undefined; }
	acquireExistingSession(): undefined { return undefined; }
	setSessionCommitState(): void { /* sin chat */ }
	acquireOrLoadSession(): Promise<undefined> { return Promise.resolve(undefined); }
	loadSessionFromData(): never { throw noChatError('loadSessionFromData'); }
	getChatModelReferenceDebugInfo(): never { throw noChatError('getChatModelReferenceDebugInfo'); }
	sendRequest(): Promise<never> { return Promise.reject(noChatError('sendRequest')); }
	getSessionTitle(): undefined { return undefined; }
	setSessionTitle(): void { /* sin chat */ }
	appendProgress(): void { /* sin chat */ }
	resendRequest(): Promise<void> { return Promise.reject(noChatError('resendRequest')); }
	adoptRequest(): Promise<void> { return Promise.resolve(); }
	removeRequest(): Promise<void> { return Promise.resolve(); }
	cancelCurrentRequestForSession(): Promise<void> { return Promise.resolve(); }
	migrateRequests(): void { /* sin chat */ }
	setYieldRequested(): void { /* sin chat */ }
	removePendingRequest(): void { /* sin chat */ }
	consumePendingRequest(): void { /* sin chat */ }
	setPendingRequests(): void { /* sin chat */ }
	syncPendingRequestsFromRemote(): void { /* sin chat */ }
	processPendingRequests(): void { /* sin chat */ }
	sendPendingRequestImmediately(): Promise<void> { return Promise.resolve(); }
	addCompleteRequest(): void { /* sin chat */ }
	setChatSessionTitle(): void { /* sin chat */ }
	getLocalSessionHistory(): Promise<never[]> { return Promise.resolve([]); }
	clearAllHistoryEntries(): Promise<void> { return Promise.resolve(); }
	removeHistoryEntry(): Promise<void> { return Promise.resolve(); }
	getChatStorageFolder(): never { throw noChatError('getChatStorageFolder'); }
	logChatIndex(): void { /* sin chat */ }
	getLiveSessionItems(): Promise<never[]> { return Promise.resolve([]); }
	getHistorySessionItems(): Promise<never[]> { return Promise.resolve([]); }
	getMetadataForSession(): Promise<undefined> { return Promise.resolve(undefined); }
	notifyUserAction(): void { /* sin chat */ }
	notifyQuestionCarouselAnswer(): void { /* sin chat */ }
	transferChatSession(): Promise<void> { return Promise.resolve(); }
	activateDefaultAgent(): Promise<void> { return Promise.resolve(); }
	getPendingRequestSessionTypes(): never[] { return []; }
	getInFlightRequests(): never[] { return []; }
	setSaveModelsEnabled(): void { /* sin chat */ }
	waitForModelDisposals(): Promise<void> { return Promise.resolve(); }
}

// Solo se llama cuando el chat no se carga: nunca al importar el modulo.
export function registerNoChatCoreServices(): void {
	registerSingleton(IChatService, NoChatService, InstantiationType.Delayed);
	registerSingleton(IChatAgentService, NoChatAgentService, InstantiationType.Delayed);
	registerSingleton(ILanguageModelToolsService, NoChatToolsService, InstantiationType.Delayed);
	registerSingleton(ILanguageModelToolsConfirmationService, NoChatToolsConfirmationService, InstantiationType.Delayed);
	registerSingleton(IChatEditingService, NoChatEditingService, InstantiationType.Delayed);
	registerSingleton(IChatOutputRendererService, NoChatOutputRendererService, InstantiationType.Delayed);
	registerSingleton(IChatUtilityModelService, NoChatUtilityModelService, InstantiationType.Delayed);
}
