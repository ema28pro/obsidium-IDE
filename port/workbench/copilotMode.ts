// Copilot completo, solo autocompletado o apagado. Sin el chat no hay donde iniciar sesion ni elegir: van en la barra de estado.

import { Disposable, MutableDisposable } from 'vs/base/common/lifecycle.js';
import { localize, localize2 } from 'vs/nls.js';
import { Action2, MenuId, registerAction2 } from 'vs/platform/actions/common/actions.js';
import { ChatAIDisabledSettingId } from 'vs/platform/chat/common/chatSettings.js';
import { ICommandService } from 'vs/platform/commands/common/commands.js';
import { IConfigurationService } from 'vs/platform/configuration/common/configuration.js';
import { ConfigurationScope, Extensions, IConfigurationRegistry } from 'vs/platform/configuration/common/configurationRegistry.js';
import { ContextKeyExpr, IContextKeyService } from 'vs/platform/contextkey/common/contextkey.js';
import { IDefaultAccountService } from 'vs/platform/defaultAccount/common/defaultAccount.js';
import { ServicesAccessor } from 'vs/platform/instantiation/common/instantiation.js';
import { IProductService } from 'vs/platform/product/common/productService.js';
import { IQuickInputService, IQuickPickItem, QuickPickInput } from 'vs/platform/quickinput/common/quickInput.js';
import { Registry } from 'vs/platform/registry/common/platform.js';
import { IWorkbenchContribution, WorkbenchPhase, registerWorkbenchContribution2 } from 'vs/workbench/common/contributions.js';
import { IStatusbarEntry, IStatusbarEntryAccessor, IStatusbarService, StatusbarAlignment } from 'vs/workbench/services/statusbar/browser/statusbar.js';
import { COPILOT_MODE_SETTING, CopilotMode, wasChatLoadedAtStartup } from './startupChat';

const CHOOSE_MODE_COMMAND = 'obsidium.copilot.chooseMode';
// Las dos las pone y atiende la extension de Copilot, cuando ya tiene la cuenta.
const COPILOT_READY_CONTEXT = 'github.copilot.activated';
const TOGGLE_SUGGESTIONS_COMMAND = 'github.copilot.chat.completions.toggle';

type Choice = IQuickPickItem & { readonly run: () => unknown };

registerAction2(class extends Action2 {
	constructor() {
		super({
			id: CHOOSE_MODE_COMMAND,
			title: localize2('obsidium.copilot.chooseMode', 'Choose Copilot Mode...'),
			category: localize2('obsidium.copilot', 'Copilot'),
			f1: true,
			precondition: ContextKeyExpr.has('obsidium.copilotInstalled'),
			menu: {
				id: MenuId.ExtensionContext,
				group: '0_obsidium',
				when: ContextKeyExpr.and(ContextKeyExpr.regex('extension', /^github\.copilot-chat$/i), ContextKeyExpr.equals('extensionStatus', 'installed')),
			},
		});
	}

	async run(accessor: ServicesAccessor): Promise<void> {
		const configurationService = accessor.get(IConfigurationService);
		const accountService = accessor.get(IDefaultAccountService);
		const commandService = accessor.get(ICommandService);
		const ready = accessor.get(IContextKeyService).getContextKeyValue<boolean>(COPILOT_READY_CONTEXT) === true;
		const quickInputService = accessor.get(IQuickInputService);

		const disabled = configurationService.getValue<boolean>(ChatAIDisabledSettingId) === true;
		const mode = configurationService.getValue<CopilotMode>(COPILOT_MODE_SETTING);
		const setMode = async (next: CopilotMode) => {
			// Primero el modo: asi, al encender Copilot, ya se sabe si hace falta el chat.
			await configurationService.updateValue(COPILOT_MODE_SETTING, next);
			await configurationService.updateValue(ChatAIDisabledSettingId, false);
		};

		const current = localize('obsidium.copilot.current', 'Current');
		const items: QuickPickInput<Choice>[] = [
			{
				label: localize('obsidium.copilot.full', 'Chat and Suggestions'),
				description: !disabled && mode !== 'completionsOnly' ? current : undefined,
				run: () => setMode('full'),
			},
			{
				label: localize('obsidium.copilot.completionsOnly', 'Suggestions Only'),
				detail: localize('obsidium.copilot.completionsOnly.detail', 'Inline suggestions while you type. The chat is not loaded.'),
				description: !disabled && mode === 'completionsOnly' ? current : undefined,
				run: () => setMode('completionsOnly'),
			},
			{
				label: localize('obsidium.copilot.off', 'Off'),
				description: disabled ? current : undefined,
				run: () => configurationService.updateValue(ChatAIDisabledSettingId, true),
			},
		];
		if (!disabled && wasChatLoadedAtStartup() === false) {
			items.unshift(
				ready
					? { label: localize('obsidium.copilot.toggle', 'Turn Suggestions On or Off'), run: () => commandService.executeCommand(TOGGLE_SUGGESTIONS_COMMAND) }
					: { label: localize('obsidium.copilot.signIn', 'Sign In to GitHub'), run: () => accountService.signIn() },
				{ type: 'separator' },
			);
		}
		const picked = await quickInputService.pick(items, { placeHolder: localize('obsidium.copilot.pick', 'Choose how to use GitHub Copilot') });
		await picked?.run();
	}
});

class CopilotModeContribution extends Disposable implements IWorkbenchContribution {
	static readonly ID = 'workbench.contrib.obsidiumCopilotMode';

	private readonly entry = this._register(new MutableDisposable<IStatusbarEntryAccessor>());

	constructor(
		@IProductService productService: IProductService,
		@IContextKeyService private readonly contextKeyService: IContextKeyService,
		@IConfigurationService private readonly configurationService: IConfigurationService,
		@IStatusbarService private readonly statusbarService: IStatusbarService,
	) {
		super();
		if (!productService.defaultChatAgent) {
			return;
		}
		// Antes que el comando: si no, elegir modo nada mas abrir daba error.
		Registry.as<IConfigurationRegistry>(Extensions.Configuration).registerConfiguration({
			id: 'obsidiumCopilot',
			title: localize('obsidium.copilot', 'Copilot'),
			type: 'object',
			properties: {
				[COPILOT_MODE_SETTING]: {
					type: 'string',
					enum: ['full', 'completionsOnly'],
					enumDescriptions: [
						localize('obsidium.copilot.mode.full', 'Chat and inline suggestions.'),
						localize('obsidium.copilot.mode.completionsOnly', 'Only inline suggestions. The chat is not loaded.'),
					],
					description: localize('obsidium.copilot.mode', 'Controls which parts of GitHub Copilot are loaded. To turn Copilot off, disable its extension.'),
					default: 'full',
					scope: ConfigurationScope.APPLICATION,
				},
			},
		});
		contextKeyService.createKey('obsidium.copilotInstalled', true);
		// Con el chat cargado ya sale el icono de Copilot de VS Code.
		if (wasChatLoadedAtStartup() !== false) {
			return;
		}
		this.update();
		this._register(contextKeyService.onDidChangeContext(e => {
			if (e.affectsSome(new Set([COPILOT_READY_CONTEXT]))) {
				this.update();
			}
		}));
		this._register(configurationService.onDidChangeConfiguration(e => {
			if (e.affectsConfiguration(ChatAIDisabledSettingId)) {
				this.update();
			}
		}));
	}

	private update(): void {
		if (this.configurationService.getValue<boolean>(ChatAIDisabledSettingId) === true) {
			this.entry.clear();
			return;
		}
		const ready = this.contextKeyService.getContextKeyValue<boolean>(COPILOT_READY_CONTEXT) === true;
		const label = ready ? localize('obsidium.copilot.ready', 'Copilot: suggestions only') : localize('obsidium.copilot.signedOut', 'Copilot: sign in to get suggestions');
		const entry: IStatusbarEntry = {
			name: localize('obsidium.copilot.status', 'Copilot'),
			text: ready ? '$(copilot)' : `$(copilot) ${localize('obsidium.copilot.signInShort', 'Sign In')}`,
			ariaLabel: label,
			tooltip: label,
			command: CHOOSE_MODE_COMMAND,
		};
		if (this.entry.value) {
			this.entry.value.update(entry);
		} else {
			this.entry.value = this.statusbarService.addEntry(entry, 'obsidium.copilot', StatusbarAlignment.RIGHT, 100);
		}
	}
}

registerWorkbenchContribution2(CopilotModeContribution.ID, CopilotModeContribution, WorkbenchPhase.BlockRestore);
