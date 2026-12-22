// Runtime ligero para cargar contribuciones diferidas de VS Code tras el primer pintado.
// Mantiene intactos servicios singleton, contribuciones, atajos de teclado, editores ya abiertos,
// consumidores tempranos (via proxy diferido con replay de eventos/registros/observables)
// y la sincronizacion con el extension host.

import { IDisposable, toDisposable } from 'vs/base/common/lifecycle.js';
import { autorun, ISettableObservable, observableValue } from 'vs/base/common/observable.js';
import type { ServiceCollection } from 'vs/platform/instantiation/common/serviceCollection.js';
import type { SyncDescriptor } from 'vs/platform/instantiation/common/descriptors.js';
import type { IInstantiationService, ServiceIdentifier } from 'vs/platform/instantiation/common/instantiation.js';

type DeferredContributionEntry = {
	readonly id: string | undefined;
	readonly ctor: unknown;
	readonly instantiation: unknown;
};

type EarlyListenerEntry = {
	readonly args: unknown[];
	disposed: boolean;
	realDisposable?: IDisposable;
};

type EarlyRegistrationEntry = {
	readonly key: PropertyKey;
	readonly args: unknown[];
	disposed: boolean;
	realDisposable?: IDisposable;
};

type DeferredProxyState = {
	readonly id: ServiceIdentifier<unknown>;
	readonly proxy: unknown;
	realInstance: Record<PropertyKey, any> | undefined;
	readonly earlyListeners: Map<string, EarlyListenerEntry[]>;
	readonly earlyRegistrations: EarlyRegistrationEntry[];
	readonly earlyObservables: Map<string, ISettableObservable<any>>;
};

let rootServiceCollection: ServiceCollection | undefined;
let rootInstantiationService: IInstantiationService | undefined;
let batchDepth = 0;
const queuedContributions: DeferredContributionEntry[] = [];
let contributionsFlusher: ((id: string | undefined, ctor: unknown, instantiation: unknown) => void) | undefined;

const keybindingRefreshers = new Set<() => void>();
const codeEditorRefreshers = new Set<() => void>();
const deferredProxies = new Map<ServiceIdentifier<unknown>, DeferredProxyState>();

let resolveAfterFirstPaint!: () => void;
const afterFirstPaintPromise = new Promise<void>(resolve => {
	resolveAfterFirstPaint = resolve;
});
let firstPaintResolved = false;

let resolveDeferredReady!: () => void;
const deferredReadyPromise = new Promise<void>(resolve => {
	resolveDeferredReady = resolve;
});
let deferredReadyResolved = false;

let registeredLoaders: Array<() => Promise<unknown>> = [];
let loadStarted = false;

export function setDeferredLoaders(loaders: Array<() => Promise<unknown>>): void {
	registeredLoaders = loaders;
	if (loaders.length === 0 && !deferredReadyResolved) {
		deferredReadyResolved = true;
		resolveDeferredReady();
	}
}

export function attachWorkbenchServices(serviceCollection: ServiceCollection, instantiationService: IInstantiationService): void {
	rootServiceCollection = serviceCollection;
	rootInstantiationService = instantiationService;
}

export function notifyLateSingleton(id: ServiceIdentifier<unknown>, descriptor: SyncDescriptor<unknown>): void {
	if (rootServiceCollection && !rootServiceCollection.has(id)) {
		rootServiceCollection.set(id, descriptor);
	}
}

export function registerContributionsFlusher(fn: (id: string | undefined, ctor: unknown, instantiation: unknown) => void): void {
	contributionsFlusher = fn;
}

export function isDeferringContributions(): boolean {
	return batchDepth > 0;
}

export function queueDeferredContribution(id: string | undefined, ctor: unknown, instantiation: unknown): void {
	queuedContributions.push({ id, ctor, instantiation });
}

export function registerKeybindingRefresher(fn: () => void): () => void {
	keybindingRefreshers.add(fn);
	return () => keybindingRefreshers.delete(fn);
}

export function registerCodeEditorRefresher(fn: () => void): () => void {
	codeEditorRefreshers.add(fn);
	return () => codeEditorRefreshers.delete(fn);
}

export function whenAfterFirstPaint(): Promise<void> {
	return afterFirstPaintPromise;
}

export function whenDeferredGroupsReady(): Promise<void> {
	return deferredReadyPromise;
}

export function isDeferredGroupsReady(): boolean {
	return deferredReadyResolved;
}

function defaultObservableInitialValue(propName: string): unknown {
	if (/sObs$|ListObs$|ItemsObs$|EntriesObs$/i.test(propName)) {
		return [];
	}
	return false;
}

function createDeferredFallbackMethod(key: string): (...args: unknown[]) => unknown {
	if (/^(has|is|can|should)/i.test(key)) {
		return () => false;
	}
	if (/^get.*(s|List|All|Items|Entries|Types|Agents|Sessions|Models|Tools)$/i.test(key)) {
		return () => [];
	}
	return () => undefined;
}

// Proxy transparente estilo InstantiationType.Delayed para consumidores que inyecten
// un servicio diferido durante los primeros milisegundos antes de cargar su chunk.
export function getDeferredServiceProxy<T>(id: ServiceIdentifier<T>): T {
	const existing = deferredProxies.get(id);
	if (existing) {
		return existing.proxy as T;
	}

	const earlyListeners = new Map<string, EarlyListenerEntry[]>();
	const earlyRegistrations: EarlyRegistrationEntry[] = [];
	const earlyObservables = new Map<string, ISettableObservable<any>>();
	const boundCache = Object.create(null) as Record<PropertyKey, unknown>;

	const state: DeferredProxyState = {
		id,
		proxy: undefined,
		realInstance: undefined,
		earlyListeners,
		earlyRegistrations,
		earlyObservables,
	};

	const proxy = new Proxy(Object.create(null), {
		get(_target, key) {
			if (key === 'then') {
				return undefined;
			}
			const real = state.realInstance;
			if (real) {
				if (key in boundCache) {
					return boundCache[key];
				}
				const prop = real[key];
				if (typeof prop === 'function') {
					const bound = prop.bind(real);
					boundCache[key] = bound;
					return bound;
				}
				return prop;
			}

			if (typeof key === 'string') {
				// Eventos (onDid*, onWill*, onStateChange)
				if (key.startsWith('onDid') || key.startsWith('onWill') || key === 'onStateChange') {
					return (...args: unknown[]): IDisposable => {
						if (state.realInstance && typeof state.realInstance[key] === 'function') {
							return state.realInstance[key](...args);
						}
						let list = earlyListeners.get(key);
						if (!list) {
							list = [];
							earlyListeners.set(key, list);
						}
						const entry: EarlyListenerEntry = { args, disposed: false };
						list.push(entry);
						return toDisposable(() => {
							entry.disposed = true;
							entry.realDisposable?.dispose();
						});
					};
				}

				// Metodos register* que devuelven IDisposable
				if (key.startsWith('register')) {
					return (...args: unknown[]): IDisposable => {
						if (state.realInstance && typeof state.realInstance[key] === 'function') {
							return state.realInstance[key](...args);
						}
						const entry: EarlyRegistrationEntry = { key, args, disposed: false };
						earlyRegistrations.push(entry);
						return toDisposable(() => {
							entry.disposed = true;
							entry.realDisposable?.dispose();
						});
					};
				}

				// Propiedades IObservable (*Obs)
				if (key.endsWith('Obs')) {
					let obs = earlyObservables.get(key);
					if (!obs) {
						obs = observableValue(`obsidium.deferred.${String(id)}.${key}`, defaultObservableInitialValue(key));
						earlyObservables.set(key, obs);
					}
					return obs;
				}

				return createDeferredFallbackMethod(key);
			}

			return undefined;
		},
		set(_target, key, value) {
			if (state.realInstance) {
				state.realInstance[key] = value;
			}
			return true;
		},
	});

	(state as { proxy: unknown }).proxy = proxy;
	deferredProxies.set(id, state);
	return proxy as T;
}

function upgradeDeferredServiceProxies(): void {
	if (!rootInstantiationService || !rootServiceCollection || deferredProxies.size === 0) {
		return;
	}
	for (const [id, state] of deferredProxies) {
		if (state.realInstance || !rootServiceCollection.has(id)) {
			continue;
		}
		try {
			const real = rootInstantiationService.invokeFunction(accessor => accessor.get(id)) as Record<PropertyKey, any>;
			state.realInstance = real;

			// Re-suscribir listeners tempranos
			for (const [key, list] of state.earlyListeners) {
				const eventFn = real?.[key];
				if (typeof eventFn === 'function') {
					for (const entry of list) {
						if (!entry.disposed) {
							entry.realDisposable = eventFn.apply(real, entry.args);
						}
					}
				}
			}
			state.earlyListeners.clear();

			// Re-ejecutar registros tempranos (p. ej. registerChatContextItem)
			for (const entry of state.earlyRegistrations) {
				if (entry.disposed) {
					continue;
				}
				const fn = real?.[entry.key];
				if (typeof fn === 'function') {
					const ret = fn.apply(real, entry.args);
					if (ret && typeof ret.dispose === 'function') {
						entry.realDisposable = ret;
					}
				}
			}
			state.earlyRegistrations.length = 0;

			// Conectar observables tempranos con los reales
			for (const [key, obs] of state.earlyObservables) {
				const realObs = real?.[key];
				if (realObs && typeof realObs.read === 'function') {
					autorun(reader => {
						obs.set(realObs.read(reader), undefined);
					});
				}
			}
		} catch (err) {
			console.error(`[obsidium-defer] error al promover proxy del servicio ${String(id)}:`, err);
		}
	}
}

function phaseRank(instantiation: unknown): number {
	return typeof instantiation === 'number' ? instantiation : 100;
}

function flushDeferredRegistrations(): void {
	// 1. Promover cualquier proxy de servicio creado antes de cargar los chunks diferidos.
	upgradeDeferredServiceProxies();

	// 2. Registrar contribuciones ordenadas por fase del ciclo de vida, ya con todos los singletons listos.
	if (contributionsFlusher && queuedContributions.length > 0) {
		const batch = queuedContributions.splice(0, queuedContributions.length);
		batch.sort((a, b) => phaseRank(a.instantiation) - phaseRank(b.instantiation));
		for (const entry of batch) {
			contributionsFlusher(entry.id, entry.ctor, entry.instantiation);
		}
	}

	// 3. Invalidar cache de atajos de teclado para que incluyan los recien registrados.
	for (const refresh of keybindingRefreshers) {
		try {
			refresh();
		} catch (err) {
			console.error('[obsidium-defer] error al refrescar keybindings:', err);
		}
	}

	// 4. Acoplar contribuciones y acciones de editor recien registradas a los editores ya abiertos.
	for (const refresh of codeEditorRefreshers) {
		try {
			refresh();
		} catch (err) {
			console.error('[obsidium-defer] error al refrescar editores:', err);
		}
	}
}

async function runDeferredLoaders(): Promise<void> {
	if (registeredLoaders.length === 0) {
		if (!deferredReadyResolved) {
			deferredReadyResolved = true;
			resolveDeferredReady();
		}
		return;
	}

	batchDepth++;
	try {
		const results = await Promise.allSettled(registeredLoaders.map(load => load()));
		for (const r of results) {
			if (r.status === 'rejected') {
				console.error('[obsidium-defer] error cargando chunk diferido:', r.reason);
			}
		}
	} finally {
		batchDepth--;
	}

	flushDeferredRegistrations();

	if (!deferredReadyResolved) {
		deferredReadyResolved = true;
		resolveDeferredReady();
	}
}

export function onWorkbenchStarted(): void {
	if (loadStarted) {
		return;
	}
	loadStarted = true;

	// Dejar que el navegador pinte el primer fotograma del workbench antes de cargar los chunks diferidos.
	const schedule = () => {
		setTimeout(() => {
			if (!firstPaintResolved) {
				firstPaintResolved = true;
				resolveAfterFirstPaint();
			}
			void runDeferredLoaders();
		}, 0);
	};

	if (typeof requestAnimationFrame === 'function') {
		requestAnimationFrame(() => schedule());
	} else {
		schedule();
	}
}
