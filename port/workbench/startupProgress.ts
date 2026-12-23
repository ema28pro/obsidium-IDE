// Avisos de arranque en la barra de estado para lo que VS Code carga sin decirlo: la cuenta y Git.

import { timeout } from 'vs/base/common/async.js';
import { Event } from 'vs/base/common/event.js';
import { Disposable, toDisposable } from 'vs/base/common/lifecycle.js';
import { getNLSLanguage, localize } from 'vs/nls.js';
import { IConfigurationService } from 'vs/platform/configuration/common/configuration.js';
import { IContextKeyService } from 'vs/platform/contextkey/common/contextkey.js';
import { IDefaultAccountService } from 'vs/platform/defaultAccount/common/defaultAccount.js';
import { IWorkspaceContextService, WorkbenchState } from 'vs/platform/workspace/common/workspace.js';
import { IWorkspaceTrustManagementService } from 'vs/platform/workspace/common/workspaceTrust.js';
import { IWorkbenchContribution, WorkbenchPhase, registerWorkbenchContribution2 } from 'vs/workbench/common/contributions.js';
import { ISCMService } from 'vs/workbench/contrib/scm/common/scm.js';
import { IExtensionService } from 'vs/workbench/services/extensions/common/extensions.js';
import { IStatusbarService, StatusbarAlignment } from 'vs/workbench/services/statusbar/browser/statusbar.js';

// Lo que termina antes no llega a verse, para que la barra no parpadee.
const SHOW_AFTER_MS = 150;
// Si algo no contesta nunca, el aviso no se queda para siempre.
const GIVE_UP_MS = 60_000;
const GIT_CHECK_MS = 250;

// Los paquetes de idioma de VS Code no traen los textos de Obsidium.
const spanish = getNLSLanguage()?.toLowerCase().startsWith('es');

class StartupProgressContribution extends Disposable implements IWorkbenchContribution {

	static readonly ID = 'workbench.contrib.obsidiumStartupProgress';

	constructor(
		@IStatusbarService private readonly statusbarService: IStatusbarService,
		@IDefaultAccountService defaultAccountService: IDefaultAccountService,
		@IExtensionService private readonly extensionService: IExtensionService,
		@IWorkspaceContextService private readonly contextService: IWorkspaceContextService,
		@IWorkspaceTrustManagementService trustService: IWorkspaceTrustManagementService,
		@IConfigurationService private readonly configurationService: IConfigurationService,
		@IContextKeyService private readonly contextKeyService: IContextKeyService,
		@ISCMService private readonly scmService: ISCMService,
	) {
		super();
		this.show('account', spanish ? 'Cargando cuenta...' : localize('startup.account', 'Loading Account...'), defaultAccountService.getDefaultAccount());

		// En una carpeta sin confianza la extension de Git no arranca: se espera a que el usuario la conceda.
		if (trustService.isWorkspaceTrusted()) {
			this.showGit();
		} else {
			this._register(Event.once(Event.filter(trustService.onDidChangeTrust, trusted => trusted))(() => this.showGit()));
		}
	}

	private async showGit(): Promise<void> {
		if (this.contextService.getWorkbenchState() === WorkbenchState.EMPTY || this.configurationService.getValue('git.enabled') === false) {
			return;
		}
		await this.extensionService.whenInstalledExtensionsRegistered();
		if (await this.extensionService.getExtension('vscode.git')) {
			this.show('git', spanish ? 'Cargando Git...' : localize('startup.git', 'Loading Git...'), this.whenGitReady());
		}
	}

	private async whenGitReady(): Promise<void> {
		const giveUpAt = Date.now() + GIVE_UP_MS;
		while (!this._store.isDisposed && !this.isGitReady() && Date.now() < giveUpAt) {
			await timeout(GIT_CHECK_MS);
		}
	}

	private isGitReady(): boolean {
		if (this.contextKeyService.getContextKeyValue('git.missing')) {
			return true;
		}
		if (this.contextKeyService.getContextKeyValue('git.state') !== 'initialized') {
			return false;
		}
		// La rama solo lleva icono cuando ya termino el primer `git status` de ese repositorio.
		return [...this.scmService.repositories]
			.filter(repository => repository.provider.providerId === 'git')
			.every(repository => repository.provider.statusBarCommands.get()?.some(command => command.title.startsWith('$(')));
	}

	private show(id: string, text: string, work: Promise<unknown>): void {
		let done = false;
		const delay = setTimeout(() => {
			if (done || this._store.isDisposed) {
				return;
			}
			const entry = this._register(this.statusbarService.addEntry(
				{ name: text, text, ariaLabel: text, showProgress: 'loading' },
				`status.obsidium.startup.${id}`,
				StatusbarAlignment.LEFT,
				-Number.MAX_VALUE,
			));
			finished.finally(() => entry.dispose());
		}, SHOW_AFTER_MS);
		this._register(toDisposable(() => clearTimeout(delay)));
		const finished = Promise.race([work, timeout(GIVE_UP_MS)]).catch(() => undefined).finally(() => {
			done = true;
			clearTimeout(delay);
		});
	}
}

registerWorkbenchContribution2(StartupProgressContribution.ID, StartupProgressContribution, WorkbenchPhase.BlockRestore);
