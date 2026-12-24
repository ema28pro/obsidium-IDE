// Servicio nulo de modelos de lenguaje (sin proveedores ni modelos). Ver registerNoChatServices.

import { Event } from 'vs/base/common/event.js';
import { Disposable, IDisposable } from 'vs/base/common/lifecycle.js';
import { constObservable } from 'vs/base/common/observable.js';
import { InstantiationType, registerSingleton } from 'vs/platform/instantiation/common/extensions.js';
import { ILanguageModelsService } from 'vs/workbench/contrib/chat/common/languageModels.js';

export class NoChatLanguageModelsService implements ILanguageModelsService {
	declare readonly _serviceBrand: undefined;

	readonly onDidChangeLanguageModelVendors = Event.None;
	readonly onDidChangeLanguageModels = Event.None;
	readonly onDidChangePinnedModels = Event.None;
	readonly onDidChangeModelVisibility = Event.None;
	readonly onDidChangeModelsControlManifest = Event.None;
	readonly restrictedChatParticipants = constObservable({});

	getLanguageModelIds(): string[] { return []; }
	getVendors(): never[] { return []; }
	getVendor(): undefined { return undefined; }
	lookupLanguageModel(): undefined { return undefined; }
	lookupLanguageModelByQualifiedName(): undefined { return undefined; }
	getLanguageModelGroups(): never[] { return []; }
	hasResolvedVendor(): boolean { return false; }
	selectLanguageModels(): Promise<string[]> { return Promise.resolve([]); }
	registerLanguageModelProvider(): IDisposable { return Disposable.None; }
	deltaLanguageModelChatProviderDescriptors(): void { /* sin chat */ }
	sendChatRequest(): Promise<never> { return Promise.reject(new Error('Chat no esta disponible en esta ventana (sendChatRequest).')); }
	computeTokenLength(): Promise<number> { return Promise.resolve(0); }
	getModelConfiguration(): undefined { return undefined; }
	setModelConfiguration(): Promise<void> { return Promise.resolve(); }
	getModelConfigurationActions(): never[] { return []; }
	addLanguageModelsProviderGroup(): Promise<void> { return Promise.resolve(); }
	removeLanguageModelsProviderGroup(): Promise<void> { return Promise.resolve(); }
	configureLanguageModelsProviderGroup(): Promise<void> { return Promise.resolve(); }
	renameLanguageModelsProviderGroup(): Promise<void> { return Promise.resolve(); }
	updateLanguageModelsProviderGroupApiKey(): Promise<void> { return Promise.resolve(); }
	resolveLanguageModelsProviderGroupApiKey(): Promise<undefined> { return Promise.resolve(undefined); }
	addLanguageModelsProviderGroupModel(): Promise<void> { return Promise.resolve(); }
	openLanguageModelsProviderGroupSettings(): Promise<void> { return Promise.resolve(); }
	configureModel(): Promise<void> { return Promise.resolve(); }
	migrateLanguageModelsProviderGroup(): Promise<void> { return Promise.resolve(); }
	getPinnedModelIds(): string[] { return []; }
	pinModel(): void { /* sin chat */ }
	unpinModel(): void { /* sin chat */ }
	isModelPinned(): boolean { return false; }
	isModelHidden(): boolean { return false; }
	isGroupHidden(): boolean { return false; }
	setModelHidden(): void { /* sin chat */ }
	setModelsHidden(): void { /* sin chat */ }
	setGroupHidden(): void { /* sin chat */ }
	getHiddenModelIds(): string[] { return []; }
	getModelsControlManifest() { return { free: {}, paid: {} }; }
}

// Solo se llama cuando el chat no se carga: nunca al importar el modulo.
export function registerNoChatLanguageModelServices(): void {
	registerSingleton(ILanguageModelsService, NoChatLanguageModelsService, InstantiationType.Delayed);
}
