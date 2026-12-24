// Las extensiones de fabrica salen en el panel como las demas: con una marca y sus botones de activar y desactivar.
const enableRun = `		await this.configurationService.updateValue(ChatAIDisabledSettingId, false);
	}`;

export const builtinPanelEdits = {
	extensionsViews: [
		// Con texto o categoria se buscan todas; sin nada, las de fabrica van en su propio apartado.
		[
			'(!e.isBuiltin || e.outdated || e.runtimeState !== undefined) && matchingText(e)',
			'(!e.isBuiltin || value || includedCategories.length || e.outdated || e.runtimeState !== undefined) && matchingText(e)',
		],
		[
			'				...noActionRequired.sort(defaultSort)\n			];',
			// Primero las del usuario.
			'				...noActionRequired.filter(e => !e.isBuiltin).sort(defaultSort),\n				...noActionRequired.filter(e => e.isBuiltin).sort(defaultSort)\n			];',
		],
	],
	extensionsViewlet: [
		[
			`		/*
		 * Default popular extensions view
`,
			`		viewDescriptors.push({
			id: 'workbench.views.extensions.obsidiumBuiltin',
			name: localize2('obsidiumBuiltin', "Built-in"),
			ctorDescriptor: new SyncDescriptor(StaticQueryExtensionsView, [{ query: '@builtin' }]),
			when: DefaultViewsContext,
			weight: 60,
			order: 1.5,
			collapsed: true,
			canToggleVisibility: true
		});

		/*
		 * Default popular extensions view
`,
		],
	],
	extensionsList: [
		[
			"import { RatingsWidget, ",
			"import { localize } from '../../../../nls.js';\nimport { RatingsWidget, ",
		],
		[
			"		const name = append(header, $('span.name'));\n",
			`		const name = append(header, $('span.name'));
		const builtin = append(header, $('span.obsidium-builtin'));
		builtin.textContent = localize('builtin', "Built-in");
		builtin.style.cssText = 'flex-shrink:0;margin-left:8px;padding:0 5px;border-radius:4px;font-size:10px;line-height:15px;color:var(--vscode-badge-foreground);background:var(--vscode-badge-background)';
`,
		],
		[
			'			iconWidget,\n',
			`			new class extends ExtensionWidget {
				render(): void {
					builtin.style.display = this.extension?.isBuiltin ? '' : 'none';
				}
			}(),
			iconWidget,
`,
		],
	],
	// Copilot usa los mismos botones que las demas. Por dentro siguen cambiando `chat.disableAIFeatures`, que decide si se carga el chat.
	extensionsActions: [
		[`localize('enableAIGloballyAction', "Enable AI Features")`, `localize('enableGloballyAction', "Enable")`],
		[`localize('enableAIInWorkspaceAction', "Enable AI Features (Workspace)")`, `localize('enableForWorkspaceAction', "Enable (Workspace)")`],
		[`localize('disableAIGloballyAction', "Disable AI Features")`, `localize('disableGloballyAction', "Disable")`],
		[`localize('disableAIInWorkspaceAction', "Disable AI Features (Workspace)")`, `localize('disableForWorkspaceAction', "Disable (Workspace)")`],
		// Un perfil nuevo trae Copilot desactivado hasta iniciar sesion, con el ajuste sin tocar: tambien hay que poder activarlo.
		[
			'		@IConfigurationService private readonly configurationService: IConfigurationService,\n	) {\n		super(EnableAIFeaturesGloballyAction.ID',
			'		@IConfigurationService private readonly configurationService: IConfigurationService,\n		@IExtensionsWorkbenchService private readonly extensionsWorkbenchService: IExtensionsWorkbenchService,\n	) {\n		super(EnableAIFeaturesGloballyAction.ID',
		],
		[
			'		this.enabled = inspect.value === true;',
			'		this.enabled = inspect.value === true || this.extension.enablementState === EnablementState.DisabledGlobally;',
		],
		[
			enableRun,
			`		if (this.extension && this.configurationService.getValue<boolean>(ChatAIDisabledSettingId) !== true) {
			await this.extensionsWorkbenchService.setEnablement(this.extension, EnablementState.EnabledGlobally);
			await this.extensionsWorkbenchService.updateRunningExtensions();
			return;
		}
${enableRun}`,
		],
	],
};
