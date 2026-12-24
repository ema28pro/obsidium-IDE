// Menu de los tres puntos del panel: apagar todas las extensiones, tambien las de fabrica. "Enable All Extensions" las devuelve.

import { localize, localize2 } from 'vs/nls.js';
import { Action2, MenuId, registerAction2 } from 'vs/platform/actions/common/actions.js';
import { ChatAIDisabledSettingId } from 'vs/platform/chat/common/chatSettings.js';
import { IConfigurationService } from 'vs/platform/configuration/common/configuration.js';
import { ContextKeyExpr } from 'vs/platform/contextkey/common/contextkey.js';
import { IDialogService } from 'vs/platform/dialogs/common/dialogs.js';
import { ServicesAccessor } from 'vs/platform/instantiation/common/instantiation.js';
import { IProductService } from 'vs/platform/product/common/productService.js';
import { IExtensionsWorkbenchService, VIEWLET_ID } from 'vs/workbench/contrib/extensions/common/extensions.js';
import { EnablementState, IWorkbenchExtensionEnablementService } from 'vs/workbench/services/extensionManagement/common/extensionManagement.js';

registerAction2(class extends Action2 {
	constructor() {
		super({
			id: 'obsidium.extensions.disableAll',
			title: localize2('obsidium.disableAll', 'Disable All Extensions, Including Built-in'),
			category: localize2('obsidium.extensions', 'Extensions'),
			f1: true,
			menu: {
				id: MenuId.ViewContainerTitle,
				when: ContextKeyExpr.equals('viewContainer', VIEWLET_ID),
				group: '2_enablement',
				order: 3,
			},
		});
	}

	async run(accessor: ServicesAccessor): Promise<void> {
		const extensionsService = accessor.get(IExtensionsWorkbenchService);
		const enablementService = accessor.get(IWorkbenchExtensionEnablementService);
		const configurationService = accessor.get(IConfigurationService);
		const copilotId = accessor.get(IProductService).defaultChatAgent?.chatExtensionId.toLowerCase();

		const { confirmed } = await accessor.get(IDialogService).confirm({
			message: localize('obsidium.disableAll.confirm', 'Disable all extensions, including the built-in ones?'),
			detail: localize('obsidium.disableAll.detail', 'You will lose Git, language support and suggestions until you enable them again with "Enable All Extensions". Themes and the GitHub sign-in may stay active.'),
			primaryButton: localize('obsidium.disableAll.button', 'Disable All'),
		});
		if (!confirmed) {
			return;
		}

		const local = await extensionsService.queryLocal();
		const isCopilot = (id: string) => id.toLowerCase() === copilotId;
		const targets = local.filter(e => !!e.local && !isCopilot(e.identifier.id) && enablementService.isEnabled(e.local) && enablementService.canChangeEnablement(e.local));
		if (targets.length) {
			await extensionsService.setEnablement(targets, EnablementState.DisabledGlobally);
		}
		// Copilot se apaga con su ajuste, que tambien quita el chat.
		if (local.some(e => isCopilot(e.identifier.id)) && configurationService.getValue<boolean>(ChatAIDisabledSettingId) !== true) {
			await configurationService.updateValue(ChatAIDisabledSettingId, true);
		}
		await extensionsService.updateRunningExtensions();
	}
});
