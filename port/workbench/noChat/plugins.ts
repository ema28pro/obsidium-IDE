// Servicios nulos de plugins de agente (sin plugins instalados ni instalacion). Ver registerNoChatServices.

import { constObservable } from 'vs/base/common/observable.js';
import { URI } from 'vs/base/common/uri.js';
import { InstantiationType, registerSingleton } from 'vs/platform/instantiation/common/extensions.js';
import { ContributionEnablementState } from 'vs/workbench/contrib/chat/common/enablement.js';
import { IAgentPluginService } from 'vs/workbench/contrib/chat/common/plugins/agentPluginService.js';
import { IPluginInstallService } from 'vs/workbench/contrib/chat/common/plugins/pluginInstallService.js';

const noChatError = (what: string) => new Error(`Chat no esta disponible en esta ventana (${what}).`);

export class NoChatAgentPluginService implements IAgentPluginService {
	declare readonly _serviceBrand: undefined;

	readonly plugins = constObservable([]);
	readonly enablementModel = {
		readEnabled: (): ContributionEnablementState => ContributionEnablementState.DisabledProfile,
		readProfileEnabled: (): boolean => false,
		setEnabled: (): void => { /* sin chat */ },
		remove: (): void => { /* sin chat */ },
	};
}

export class NoChatPluginInstallService implements IPluginInstallService {
	declare readonly _serviceBrand: undefined;

	installPlugin(): Promise<never> { return Promise.reject(noChatError('installPlugin')); }
	ensureMarketplaceTrusted(): Promise<boolean> { return Promise.resolve(false); }
	uninstallPlugin(): Promise<boolean> { return Promise.resolve(false); }
	installPluginFromSource(): Promise<never> { return Promise.reject(noChatError('installPluginFromSource')); }
	validatePluginSource(): string | undefined { return undefined; }
	updatePlugin(): Promise<boolean> { return Promise.resolve(false); }
	updateAllPlugins(): Promise<never> { return Promise.reject(noChatError('updateAllPlugins')); }
	getPluginInstallUri(): URI { throw noChatError('getPluginInstallUri'); }
}

// Solo se llama cuando el chat no se carga: nunca al importar el modulo.
export function registerNoChatPluginServices(): void {
	registerSingleton(IAgentPluginService, NoChatAgentPluginService, InstantiationType.Delayed);
	registerSingleton(IPluginInstallService, NoChatPluginInstallService, InstantiationType.Delayed);
}
