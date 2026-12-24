// Servicios nulos de la interfaz de chat (widgets, vistas, adjuntos). Ver registerNoChatServices.

import { Event } from 'vs/base/common/event.js';
import { Disposable, IDisposable } from 'vs/base/common/lifecycle.js';
import { constObservable } from 'vs/base/common/observable.js';
import { InstantiationType, registerSingleton } from 'vs/platform/instantiation/common/extensions.js';
import { IChatWidgetService, IChatCodeBlockContextProviderService, IQuickChatService } from 'vs/workbench/contrib/chat/browser/chat.js';
import { IChatViewHostService, IChatViewHostSessionStart } from 'vs/workbench/contrib/chat/browser/chatViewHost.js';
import { IChatContextPickService } from 'vs/workbench/contrib/chat/browser/attachments/chatContextPickService.js';
import { IChatAttachmentResolveService } from 'vs/workbench/contrib/chat/browser/attachments/chatAttachmentResolveService.js';
import { IChatMicrosoftSignInProbeService } from 'vs/workbench/contrib/chat/browser/chatSetup/chatSetupMicrosoftProbe.js';
import { ChatSpeechToTextState, IChatSpeechToTextService } from 'vs/workbench/contrib/chat/browser/speechToText/chatSpeechToTextService.js';

export class NoChatWidgetService implements IChatWidgetService {
	declare readonly _serviceBrand: undefined;

	readonly lastFocusedWidget = undefined;
	readonly onDidAddWidget = Event.None;
	readonly onDidRemoveWidget = Event.None;
	readonly onDidChangeWidgetVisibility = Event.None;
	readonly onDidBackgroundSession = Event.None;
	readonly onDidChangeFocusedWidget = Event.None;
	readonly onDidChangeFocusedSession = Event.None;

	reveal(): Promise<boolean> { return Promise.resolve(false); }
	revealWidget(): Promise<undefined> { return Promise.resolve(undefined); }
	registerWidgetRevealer(): IDisposable { return Disposable.None; }
	revealChatView(): Promise<undefined> { return Promise.resolve(undefined); }
	getAllWidgets(): ReadonlyArray<never> { return []; }
	getWidgetByInputUri(): undefined { return undefined; }
	openSession(): Promise<undefined> { return Promise.resolve(undefined); }
	getWidgetBySessionResource(): undefined { return undefined; }
	revealRequest(): void { /* sin chat no hay peticiones que mostrar */ }
	getWidgetsByLocations(): ReadonlyArray<never> { return []; }
	register(): IDisposable { return Disposable.None; }
}

export class NoChatViewHostService implements IChatViewHostService {
	declare readonly _serviceBrand: undefined;

	reveal(): Promise<undefined> { return Promise.resolve(undefined); }
	revealIfShowing(): Promise<undefined> { return Promise.resolve(undefined); }
	openSession(): Promise<undefined> { return Promise.resolve(undefined); }
	toggle(): Promise<boolean> { return Promise.resolve(false); }
	startSession(): Promise<IChatViewHostSessionStart> {
		return Promise.reject(new Error('Chat no esta disponible en esta ventana.'));
	}
	canShow(): boolean { return false; }
	newChat(): Promise<boolean> { return Promise.resolve(false); }
	readonly shownSession = constObservable(undefined);
	readonly replaced = constObservable(false);
	readonly requests = constObservable(0);
	readonly chatViewHosts = constObservable(false);
	readonly sessionsList = constObservable(undefined);
	readonly dropTarget = constObservable(undefined);
	readonly sessionsListExpected = constObservable(false);
	readonly sessionsOnly = constObservable(false);
	readonly chatsOpenElsewhere = constObservable(false);
	readonly newChatsOpenInEditor = constObservable(false);
	register(): IDisposable { return Disposable.None; }
}

export class NoChatQuickChatService implements IQuickChatService {
	declare readonly _serviceBrand: undefined;

	readonly onDidClose = Event.None;
	readonly enabled = false;
	readonly focused = false;
	readonly sessionResource = undefined;
	toggle(): void { /* sin chat */ }
	focus(): void { /* sin chat */ }
	open(): void { /* sin chat */ }
	close(): void { /* sin chat */ }
	openInChatView(): void { /* sin chat */ }
}

export class NoChatContextPickService implements IChatContextPickService {
	declare _serviceBrand: undefined;

	readonly items: Iterable<never> = [];
	registerChatContextItem(): IDisposable { return Disposable.None; }
}

export class NoChatAttachmentResolveService implements IChatAttachmentResolveService {
	declare _serviceBrand: undefined;

	resolveEditorAttachContext(): Promise<undefined> { return Promise.resolve(undefined); }
	resolveUntitledEditorAttachContext(): Promise<undefined> { return Promise.resolve(undefined); }
	resolveResourceAttachContext(): Promise<undefined> { return Promise.resolve(undefined); }
	resolveBrowserViewAttachContext(): Promise<undefined> { return Promise.resolve(undefined); }
	resolveImageEditorAttachContext(): Promise<undefined> { return Promise.resolve(undefined); }
	resolveImageAttachContext(): Promise<never[]> { return Promise.resolve([]); }
	resolveMarkerAttachContext(): never[] { return []; }
	resolveSymbolsAttachContext(): never[] { return []; }
	resolveNotebookOutputAttachContext(): never[] { return []; }
	resolveSourceControlHistoryItemAttachContext(): never[] { return []; }
	resolveDirectoryImages(): Promise<never[]> { return Promise.resolve([]); }
	countDirectoryImages(): Promise<number> { return Promise.resolve(0); }
}

export class NoChatCodeBlockContextProviderService implements IChatCodeBlockContextProviderService {
	declare readonly _serviceBrand: undefined;

	readonly providers: never[] = [];
	registerProvider(): IDisposable { return Disposable.None; }
}

export class NoChatMicrosoftSignInProbeService implements IChatMicrosoftSignInProbeService {
	declare readonly _serviceBrand: undefined;

	readonly offerMicrosoftSignIn = constObservable(false);
	notifySignInShown(): void { /* sin chat */ }
}

export class NoChatSpeechToTextService implements IChatSpeechToTextService {
	declare readonly _serviceBrand: undefined;

	readonly onDidChangeState = Event.None;
	readonly state = ChatSpeechToTextState.Idle;
	readonly isBusy = false;
	readonly currentSurface = 'editor' as const;
	readonly onDidUpdateTranscript = Event.None;
	readonly showTranscriptWhileDictating = false;
	readonly analyserNode = undefined;
	switchMicrophone(): Promise<undefined> { return Promise.resolve(undefined); }
	readonly isConfigured = false;
	readonly onDidChangePreparingModel = Event.None;
	readonly isPreparingModel = false;
	readonly onDidChangeDownloadingModel = Event.None;
	readonly isDownloadingModel = false;
	readonly onDidChangeModelDownloadProgress = Event.None;
	readonly modelDownloadProgress = undefined;
	start(): Promise<never> { return Promise.reject(new Error('Chat no esta disponible en esta ventana (dictado).')); }
	stopAndTranscribe(): Promise<undefined> { return Promise.resolve(undefined); }
	cancel(): Promise<void> { return Promise.resolve(); }
	readonly currentBackend = '';
	logDictationAccuracy(): void { /* sin chat */ }
}

// Solo se llama cuando el chat no se carga: nunca al importar el modulo.
export function registerNoChatUiServices(): void {
	registerSingleton(IChatWidgetService, NoChatWidgetService, InstantiationType.Delayed);
	registerSingleton(IChatViewHostService, NoChatViewHostService, InstantiationType.Delayed);
	registerSingleton(IQuickChatService, NoChatQuickChatService, InstantiationType.Delayed);
	registerSingleton(IChatContextPickService, NoChatContextPickService, InstantiationType.Delayed);
	registerSingleton(IChatAttachmentResolveService, NoChatAttachmentResolveService, InstantiationType.Delayed);
	registerSingleton(IChatCodeBlockContextProviderService, NoChatCodeBlockContextProviderService, InstantiationType.Delayed);
	registerSingleton(IChatMicrosoftSignInProbeService, NoChatMicrosoftSignInProbeService, InstantiationType.Delayed);
	registerSingleton(IChatSpeechToTextService, NoChatSpeechToTextService, InstantiationType.Delayed);
}
