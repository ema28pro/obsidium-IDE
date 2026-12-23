// Ajustes de rendimiento de Obsidium en Settings y sincronizacion con WebView2 y Rust.

import { Disposable } from 'vs/base/common/lifecycle.js';
import { localize } from 'vs/nls.js';
import { IConfigurationService } from 'vs/platform/configuration/common/configuration.js';
import {
	ConfigurationScope,
	Extensions as ConfigurationExtensions,
	IConfigurationRegistry,
} from 'vs/platform/configuration/common/configurationRegistry.js';
import { INotificationService } from 'vs/platform/notification/common/notification.js';
import { Registry } from 'vs/platform/registry/common/platform.js';
import {
	IWorkbenchContribution,
	WorkbenchPhase,
	registerWorkbenchContribution2,
} from 'vs/workbench/common/contributions.js';

const REDUCE_MEMORY_KEY = 'obsidium.performance.reduceMemoryWhenMinimized';
const REDUCE_MEMORY_INACTIVE_KEY = 'obsidium.performance.reduceMemoryWhenInactive';
const INACTIVE_MINUTES_KEY = 'obsidium.performance.inactiveMinutes';
const SOFTWARE_RASTERIZATION_KEY = 'obsidium.performance.softwareRasterization';
const COMPACT_JS_MEMORY_KEY = 'obsidium.performance.compactJavaScriptMemory';

const DEFAULT_INACTIVE_MINUTES = 5;
const MIN_INACTIVE_MINUTES = 1;
const MAX_INACTIVE_MINUTES = 120;
const LOW_INACTIVE_MINUTES_WARN_THRESHOLD = 3;

type TauriInternals = {
	invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
};

type PerformanceSettings = {
	reduceMemoryWhenMinimized: boolean;
	reduceMemoryWhenInactive: boolean;
	inactiveMinutes: number;
	softwareRasterization: boolean;
	compactJavaScriptMemory: boolean;
};

function tauriInternals(): TauriInternals | undefined {
	return (window as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__;
}

Registry.as<IConfigurationRegistry>(ConfigurationExtensions.Configuration).registerConfiguration({
	id: 'obsidium',
	order: 100,
	title: localize('obsidium.configuration.title', 'Obsidium'),
	type: 'object',
	properties: {
		[REDUCE_MEMORY_KEY]: {
			type: 'boolean',
			default: true,
			scope: ConfigurationScope.APPLICATION,
			description: localize(
				'obsidium.performance.reduceMemoryWhenMinimized',
				'Reduce WebView2 memory usage when the window is minimized. Background tasks, terminals, and agents keep running.',
			),
		},
		[REDUCE_MEMORY_INACTIVE_KEY]: {
			type: 'boolean',
			default: true,
			scope: ConfigurationScope.APPLICATION,
			description: localize(
				'obsidium.performance.reduceMemoryWhenInactive',
				'Reduce WebView2 memory usage after the window remains unfocused for the configured minutes. Background tasks, terminals, and agents keep running.',
			),
		},
		[INACTIVE_MINUTES_KEY]: {
			type: 'integer',
			default: DEFAULT_INACTIVE_MINUTES,
			minimum: MIN_INACTIVE_MINUTES,
			maximum: MAX_INACTIVE_MINUTES,
			scope: ConfigurationScope.APPLICATION,
			description: localize(
				'obsidium.performance.inactiveMinutes',
				'Minutes without focus before reducing WebView2 memory usage. Low values (below 3) may cause stutter when returning to the window while Windows pages memory back in.',
			),
		},
		[SOFTWARE_RASTERIZATION_KEY]: {
			type: 'boolean',
			default: false,
			scope: ConfigurationScope.APPLICATION,
			description: localize(
				'obsidium.performance.softwareRasterization',
				'Disable GPU rasterization to use less memory, at the cost of higher CPU usage while scrolling. Requires restarting Obsidium.',
			),
		},
		[COMPACT_JS_MEMORY_KEY]: {
			type: 'boolean',
			default: false,
			scope: ConfigurationScope.APPLICATION,
			description: localize(
				'obsidium.performance.compactJavaScriptMemory',
				'Compact JavaScript memory to reduce usage, which may run slower. Requires restarting Obsidium.',
			),
		},
	},
});

class PerformanceSettingsContribution extends Disposable implements IWorkbenchContribution {
	static readonly ID = 'workbench.contrib.obsidiumPerformanceSettings';

	constructor(
		@IConfigurationService private readonly configurationService: IConfigurationService,
		@INotificationService private readonly notificationService: INotificationService,
	) {
		super();
		void this.sync(true);
		this._register(
			this.configurationService.onDidChangeConfiguration(e => {
				if (!e.affectsConfiguration('obsidium.performance')) {
					return;
				}
				if (
					e.affectsConfiguration(INACTIVE_MINUTES_KEY) &&
					this.readInactiveMinutes() < LOW_INACTIVE_MINUTES_WARN_THRESHOLD
				) {
					this.notificationService.warn(
						localize(
							'obsidium.performance.inactiveMinutesLowWarning',
							'Setting inactive minutes below 3 may cause stutter when returning to the window while Windows pages memory back in.',
						),
					);
				}
				const restartSettingChanged =
					e.affectsConfiguration(SOFTWARE_RASTERIZATION_KEY) ||
					e.affectsConfiguration(COMPACT_JS_MEMORY_KEY);
				void this.sync(restartSettingChanged);
			}),
		);
	}

	private readInactiveMinutes(): number {
		const value = this.configurationService.getValue<unknown>(INACTIVE_MINUTES_KEY);
		if (typeof value !== 'number' || !Number.isFinite(value)) {
			return DEFAULT_INACTIVE_MINUTES;
		}
		return Math.min(MAX_INACTIVE_MINUTES, Math.max(MIN_INACTIVE_MINUTES, Math.trunc(value)));
	}

	private readSettings(): PerformanceSettings {
		const readBool = (key: string, fallback: boolean): boolean => {
			const value = this.configurationService.getValue<unknown>(key);
			return typeof value === 'boolean' ? value : fallback;
		};
		return {
			reduceMemoryWhenMinimized: readBool(REDUCE_MEMORY_KEY, true),
			reduceMemoryWhenInactive: readBool(REDUCE_MEMORY_INACTIVE_KEY, true),
			inactiveMinutes: this.readInactiveMinutes(),
			softwareRasterization: readBool(SOFTWARE_RASTERIZATION_KEY, false),
			compactJavaScriptMemory: readBool(COMPACT_JS_MEMORY_KEY, false),
		};
	}

	private async sync(notifyIfRestartRequired: boolean): Promise<void> {
		const internals = tauriInternals();
		if (!internals) {
			return;
		}
		try {
			const restartRequired = await internals.invoke<boolean>('plugin:workbench|set_performance', {
				settings: this.readSettings(),
			});
			if (notifyIfRestartRequired && restartRequired) {
				this.notificationService.info(
					localize(
						'obsidium.performance.restartRequired',
						'Close and reopen Obsidium for this performance setting to take effect.',
					),
				);
			}
		} catch (error) {
			console.error('[obsidium] no se pudo aplicar ajustes de rendimiento:', error);
		}
	}
}

registerWorkbenchContribution2(
	PerformanceSettingsContribution.ID,
	PerformanceSettingsContribution,
	WorkbenchPhase.AfterRestored,
);
