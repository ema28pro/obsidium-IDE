// Acciones y atajos de zoom para la ventana web de Obsidium (como electron-browser/actions/windowActions.ts).

import { localize, localize2 } from 'vs/nls.js';
import { getZoomLevel, setZoomFactor, setZoomLevel } from 'vs/base/browser/browser.js';
import { mainWindow } from 'vs/base/browser/window.js';
import { KeyCode, KeyMod } from 'vs/base/common/keyCodes.js';
import { Categories } from 'vs/platform/action/common/actionCommonCategories.js';
import { Action2, MenuId, registerAction2 } from 'vs/platform/actions/common/actions.js';
import { KeybindingWeight } from 'vs/platform/keybinding/common/keybindingsRegistry.js';
import { ServicesAccessor } from 'vs/platform/instantiation/common/instantiation.js';
import { IExtensionService } from 'vs/workbench/services/extensions/common/extensions.js';
import { zoomLevelToZoomFactor } from 'vs/platform/window/common/window.js';

const MIN_ZOOM_LEVEL = -8;
const MAX_ZOOM_LEVEL = 8;

type TauriInternals = {
	invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
};

function tauriInternals(): TauriInternals | undefined {
	return (window as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__;
}

function clampZoom(level: number): number {
	return Math.max(MIN_ZOOM_LEVEL, Math.min(MAX_ZOOM_LEVEL, Math.round(level)));
}

function syncZoom(level: number): number {
	const clamped = clampZoom(level);
	const factor = zoomLevelToZoomFactor(clamped);
	document.documentElement.style.setProperty('--obsidium-zoom-factor', String(factor));
	setZoomFactor(factor, mainWindow);
	setZoomLevel(clamped, mainWindow);
	return clamped;
}

let zoomChanged = false;

async function applyZoom(level: number): Promise<void> {
	zoomChanged = true;
	const clamped = clampZoom(level);
	const internals = tauriInternals();
	if (internals) {
		try {
			const applied = await internals.invoke<number>('plugin:workbench|set_zoom', { level: clamped });
			syncZoom(typeof applied === 'number' ? applied : clamped);
			return;
		} catch (error) {
			console.error('[obsidium] no se pudo cambiar el zoom:', error);
		}
	}
	syncZoom(clamped);
}

// Sincroniza el zoom inicial guardado por carpeta al abrir la ventana o cambiar de carpeta.
(() => {
	const initial = (window as unknown as { __OBSIDIUM_INITIAL_ZOOM__?: number }).__OBSIDIUM_INITIAL_ZOOM__;
	if (typeof initial === 'number' && Number.isFinite(initial)) {
		syncZoom(initial);
	}
	const internals = tauriInternals();
	if (internals) {
		internals.invoke<number>('plugin:workbench|get_zoom', {}).then(level => {
			if (!zoomChanged && typeof level === 'number' && Number.isFinite(level)) {
				syncZoom(level);
			}
		}).catch(() => {});
	}
})();

registerAction2(class ObsidiumZoomInAction extends Action2 {
	constructor() {
		super({
			id: 'workbench.action.zoomIn',
			title: {
				...localize2('zoomIn', 'Zoom In'),
				mnemonicTitle: localize({ key: 'miZoomIn', comment: ['&& denotes a mnemonic'] }, '&&Zoom In'),
			},
			category: Categories.View,
			f1: true,
			keybinding: {
				weight: KeybindingWeight.WorkbenchContrib,
				primary: KeyMod.CtrlCmd | KeyCode.Equal,
				secondary: [KeyMod.CtrlCmd | KeyMod.Shift | KeyCode.Equal, KeyMod.CtrlCmd | KeyCode.NumpadAdd],
			},
			menu: {
				id: MenuId.MenubarAppearanceMenu,
				group: '5_zoom',
				order: 1,
			},
		});
	}

	override run(): Promise<void> {
		return applyZoom(getZoomLevel(mainWindow) + 1);
	}
});

registerAction2(class ObsidiumZoomOutAction extends Action2 {
	constructor() {
		super({
			id: 'workbench.action.zoomOut',
			title: {
				...localize2('zoomOut', 'Zoom Out'),
				mnemonicTitle: localize({ key: 'miZoomOut', comment: ['&& denotes a mnemonic'] }, '&&Zoom Out'),
			},
			category: Categories.View,
			f1: true,
			keybinding: {
				weight: KeybindingWeight.WorkbenchContrib,
				primary: KeyMod.CtrlCmd | KeyCode.Minus,
				secondary: [KeyMod.CtrlCmd | KeyMod.Shift | KeyCode.Minus, KeyMod.CtrlCmd | KeyCode.NumpadSubtract],
			},
			menu: {
				id: MenuId.MenubarAppearanceMenu,
				group: '5_zoom',
				order: 2,
			},
		});
	}

	override run(): Promise<void> {
		return applyZoom(getZoomLevel(mainWindow) - 1);
	}
});

registerAction2(class ObsidiumZoomResetAction extends Action2 {
	constructor() {
		super({
			id: 'workbench.action.zoomReset',
			title: {
				...localize2('zoomReset', 'Reset Zoom'),
				mnemonicTitle: localize({ key: 'miZoomReset', comment: ['&& denotes a mnemonic'] }, '&&Reset Zoom'),
			},
			category: Categories.View,
			f1: true,
			keybinding: {
				weight: KeybindingWeight.WorkbenchContrib,
				primary: KeyMod.CtrlCmd | KeyCode.Digit0,
				secondary: [KeyMod.CtrlCmd | KeyCode.Numpad0],
			},
			menu: {
				id: MenuId.MenubarAppearanceMenu,
				group: '5_zoom',
				order: 3,
			},
		});
	}

	override run(): Promise<void> {
		return applyZoom(0);
	}
});

// Como en el escritorio, pero solo donde el usuario lo ha permitido (archivo `devtools` en sus datos).
if ((window as unknown as { __OBSIDIUM_DEVTOOLS__?: boolean }).__OBSIDIUM_DEVTOOLS__) {
	registerAction2(class ObsidiumToggleDevToolsAction extends Action2 {
		constructor() {
			super({
				id: 'workbench.action.toggleDevTools',
				title: localize2('toggleDevTools', 'Toggle Developer Tools'),
				category: Categories.Developer,
				f1: true,
				menu: { id: MenuId.MenubarHelpMenu, group: '5_tools', order: 1 },
			});
		}

		override async run(): Promise<void> {
			await tauriInternals()?.invoke('plugin:workbench|toggle_devtools', {});
		}
	});
}

// En VS Code esta accion solo existe en la version de escritorio (nativeExtensionService.ts).
registerAction2(class ObsidiumRestartExtensionHostAction extends Action2 {
	constructor() {
		super({
			id: 'workbench.action.restartExtensionHost',
			title: localize2('restartExtensionHost', 'Restart Extension Host'),
			category: Categories.Developer,
			f1: true,
		});
	}

	override async run(accessor: ServicesAccessor): Promise<void> {
		const extensionService = accessor.get(IExtensionService);
		if (await extensionService.stopExtensionHosts(localize('restartExtensionHost.reason', 'An explicit request'))) {
			await extensionService.startExtensionHosts();
		}
	}
});
