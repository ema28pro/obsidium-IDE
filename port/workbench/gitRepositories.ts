// Panel de Git: la lista de repositorios a la vista, con su rama y sus worktrees, y un boton para abrir otro.
// VS Code ya trae la lista, pero escondida y sin worktrees.

import { Codicon } from 'vs/base/common/codicons.js';
import { Event } from 'vs/base/common/event.js';
import { Disposable } from 'vs/base/common/lifecycle.js';
import { getNLSLanguage, localize } from 'vs/nls.js';
import { MenuId, MenuRegistry } from 'vs/platform/actions/common/actions.js';
import { Extensions, IConfigurationRegistry } from 'vs/platform/configuration/common/configurationRegistry.js';
import { ContextKeyExpr } from 'vs/platform/contextkey/common/contextkey.js';
import { Registry } from 'vs/platform/registry/common/platform.js';
import { IStorageService, StorageScope, StorageTarget } from 'vs/platform/storage/common/storage.js';
import { IWorkbenchContribution, WorkbenchPhase, registerWorkbenchContribution2 } from 'vs/workbench/common/contributions.js';
import { IViewDescriptorService } from 'vs/workbench/common/views.js';
import { ISCMService, REPOSITORIES_VIEW_PANE_ID } from 'vs/workbench/contrib/scm/common/scm.js';

const SHOWN_KEY = 'obsidium.git.repositoriesShown';

// Con enableSmartCommit, si no hay nada preparado el commit incluye todos los cambios sin preguntar.
Registry.as<IConfigurationRegistry>(Extensions.Configuration).registerDefaultConfigurations([{ overrides: { 'git.detectWorktrees': true, 'git.enableSmartCommit': true } }]);

MenuRegistry.appendMenuItem(MenuId.SCMSourceControlTitle, {
	command: {
		id: 'git.openRepository',
		// Los paquetes de idioma de VS Code no traen los textos de Obsidium.
		title: getNLSLanguage()?.toLowerCase().startsWith('es') ? 'Abrir otro repositorio...' : localize('obsidium.git.openRepository', 'Open Another Repository...'),
		icon: Codicon.add,
	},
	when: ContextKeyExpr.deserialize('config.git.enabled && !git.missing'),
	group: 'navigation',
	order: 0,
});

// Se muestra una sola vez, tambien a quien ya tenia guardado el panel sin ella. Si luego la oculta, se respeta.
class ShowRepositoriesContribution extends Disposable implements IWorkbenchContribution {

	static readonly ID = 'workbench.contrib.obsidiumShowRepositories';

	constructor(
		@ISCMService scmService: ISCMService,
		@IStorageService storageService: IStorageService,
		@IViewDescriptorService viewDescriptorService: IViewDescriptorService,
	) {
		super();
		if (storageService.getBoolean(SHOWN_KEY, StorageScope.PROFILE)) {
			return;
		}
		const show = () => {
			const container = viewDescriptorService.getViewContainerByViewId(REPOSITORIES_VIEW_PANE_ID);
			if (container) {
				viewDescriptorService.getViewContainerModel(container).setVisible(REPOSITORIES_VIEW_PANE_ID, true);
				storageService.store(SHOWN_KEY, true, StorageScope.PROFILE, StorageTarget.MACHINE);
			}
		};
		if (scmService.repositoryCount > 0) {
			show();
		} else {
			this._register(Event.once(scmService.onDidAddRepository)(show));
		}
	}
}

registerWorkbenchContribution2(ShowRepositoriesContribution.ID, ShowRepositoriesContribution, WorkbenchPhase.AfterRestored);
