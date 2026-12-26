// VS Code web guarda los ajustes en la base de datos del navegador. Aqui lo que el usuario edita va a archivos normales, en la
// carpeta User de los datos, como en el escritorio. Lo demas (historial, caches) sigue en la base de datos.

import { DeferredPromise, raceTimeout } from 'vs/base/common/async.js';
import { Emitter, Event } from 'vs/base/common/event.js';
import { Disposable, DisposableStore, IDisposable } from 'vs/base/common/lifecycle.js';
import { Schemas } from 'vs/base/common/network.js';
import { dirname, joinPath } from 'vs/base/common/resources.js';
import { URI } from 'vs/base/common/uri.js';
import {
	createFileSystemProviderError, FileSystemProviderCapabilities, FileSystemProviderErrorCode, FileType, IFileChange, IFileDeleteOptions,
	IFileOverwriteOptions, IFileService, IFileSystemProviderWithFileReadWriteCapability, IFileWriteOptions, IStat, IWatchOptions,
	FileChangeType, toFileSystemProviderErrorCode,
} from 'vs/platform/files/common/files.js';
import { ILogService } from 'vs/platform/log/common/log.js';
import { IRemoteAgentService } from 'vs/workbench/services/remote/common/remoteAgentService.js';

const HOME = '/User';
const PROFILE = `${HOME}(?:/profiles/[^/]+)?`;
/** Tambien las copias, como `settings.json.antes-de-importar`. */
const USER_FILE = new RegExp(`^${PROFILE}/(?:(?:settings|keybindings|tasks|mcp|chatLanguageModels)\\.json(?:\\.[^/]+)?|(?:snippets|prompts)(?:/.*)?)$`);
const USER_FOLDER = new RegExp(`^${PROFILE}$`);
const MIGRATED = 'obsidium.userFiles.migrated';
const CONNECT_TIMEOUT = 10_000;
const TEMPORARY = '.vsctmp';

type Provider = IFileSystemProviderWithFileReadWriteCapability;

interface Disk {
	readonly provider: Provider;
	/** La carpeta User. */
	readonly root: URI;
}

const isNotFound = (error: unknown) => toFileSystemProviderErrorCode(error as Error) === FileSystemProviderErrorCode.FileNotFound;
const isExisting = (error: unknown) => toFileSystemProviderErrorCode(error as Error) === FileSystemProviderErrorCode.FileExists;

class UserFilesProvider extends Disposable implements Provider {
	readonly capabilities = FileSystemProviderCapabilities.FileReadWrite | FileSystemProviderCapabilities.FileAppend | FileSystemProviderCapabilities.PathCaseSensitive;
	readonly onDidChangeCapabilities = Event.None;

	private readonly _onDidChangeFile = this._register(new Emitter<readonly IFileChange[]>());
	readonly onDidChangeFile = this._onDidChangeFile.event;

	/** `undefined` si no se pudieron copiar los ajustes: esta sesion sigue con la base de datos. */
	private readonly disk = new DeferredPromise<Disk | undefined>();

	constructor(private readonly database: Provider, private readonly logService: ILogService) {
		super();
		this._register(database.onDidChangeFile(changes => this._onDidChangeFile.fire(changes)));
	}

	async connect(fileService: IFileService, remoteAgentService: IRemoteAgentService): Promise<void> {
		const environment = await remoteAgentService.getRawEnvironment();
		await fileService.activateProvider(Schemas.vscodeRemote);
		const provider = fileService.getProvider(Schemas.vscodeRemote) as Provider | undefined;
		if (!environment || !provider) {
			throw new Error('Sin conexion con el servidor');
		}
		const disk: Disk = { provider, root: dirname(environment.globalStorageHome) };
		try {
			await this.migrate(disk);
		} catch (error) {
			this.logService.error('[obsidium] no se pudieron pasar los ajustes a archivos; siguen en la base de datos:', error);
			this.disk.complete(undefined);
			return;
		}
		const prefix = `${disk.root.path}/`.toLowerCase();
		this._register(provider.onDidChangeFile(changes => {
			const own = changes
				.filter(change => change.resource.path.toLowerCase().startsWith(prefix))
				.map(change => ({ type: change.type, resource: URI.from({ scheme: Schemas.vscodeUserData, path: `${HOME}/${change.resource.path.slice(prefix.length)}` }) }))
				.filter(change => USER_FILE.test(change.resource.path) && !change.resource.path.endsWith(TEMPORARY));
			if (own.length) {
				this._onDidChangeFile.fire(own);
			}
		}));
		this.disk.complete(disk);
	}

	/** Copia una sola vez lo que haya en la base de datos, que queda de respaldo. Un archivo que ya exista manda. */
	private async migrate(disk: Disk): Promise<void> {
		if (localStorage.getItem(MIGRATED)) {
			return;
		}
		const copied: URI[] = [];
		const visit = async (folder: string): Promise<void> => {
			for (const [name, type] of await this.database.readdir(this.resource(folder))) {
				const path = `${folder}/${name}`;
				if (type === FileType.Directory) {
					if (USER_FILE.test(path) || USER_FOLDER.test(path) || path === `${HOME}/profiles`) {
						await visit(path);
					}
				} else if (USER_FILE.test(path)) {
					const target = this.target(disk, path);
					try {
						await this.save(disk, target, await this.database.readFile(this.resource(path)), { create: true, overwrite: false, unlock: false, atomic: false });
						copied.push(target);
					} catch (error) {
						if (!isExisting(error)) {
							throw error;
						}
					}
				}
			}
		};
		try {
			await visit(HOME);
		} catch (error) {
			// A medias no: la proxima vez se tomarian por buenos unos archivos ya viejos.
			await Promise.allSettled(copied.map(target => disk.provider.delete(target, { recursive: false, useTrash: false, atomic: false })));
			throw error;
		}
		localStorage.setItem(MIGRATED, '1');
		if (copied.length) {
			this.logService.info(`[obsidium] ajustes copiados a archivos: ${copied.length}`);
		}
	}

	private resource(path: string): URI {
		return URI.from({ scheme: Schemas.vscodeUserData, path });
	}

	private target(disk: Disk, path: string): URI {
		return joinPath(disk.root, path.slice(HOME.length));
	}

	async getDisk(): Promise<Disk | undefined> {
		let expired = false;
		const disk = await raceTimeout(this.disk.p, CONNECT_TIMEOUT, () => expired = true);
		if (expired) {
			throw createFileSystemProviderError('Sin conexion con el servidor', FileSystemProviderErrorCode.Unavailable);
		}
		return disk;
	}

	/** Donde vive `resource`: en disco, si es del usuario, o en la base de datos. */
	private async locate(resource: URI): Promise<{ disk?: Disk; provider: Provider; resource: URI }> {
		const disk = USER_FILE.test(resource.path) ? await this.getDisk() : undefined;
		return disk ? { disk, provider: disk.provider, resource: this.target(disk, resource.path) } : { provider: this.database, resource };
	}

	private changed(resource: URI, type: FileChangeType): void {
		this._onDidChangeFile.fire([{ resource, type }]);
	}

	/** Atomico: si se corta a medias queda el archivo de antes. */
	private async save(disk: Disk, target: URI, content: Uint8Array, opts: IFileWriteOptions): Promise<void> {
		await this.createFolder(disk, dirname(target));
		await disk.provider.writeFile(target, content, { ...opts, atomic: { postfix: TEMPORARY } });
	}

	private async createFolder(disk: Disk, folder: URI): Promise<void> {
		try {
			await disk.provider.stat(folder);
		} catch (error) {
			if (!isNotFound(error)) {
				throw error;
			}
			await this.createFolder(disk, dirname(folder));
			await disk.provider.mkdir(folder).catch(error => {
				if (!isExisting(error)) {
					throw error;
				}
			});
		}
	}

	watch(resource: URI, opts: IWatchOptions): IDisposable {
		const store = new DisposableStore();
		if (USER_FILE.test(resource.path) || USER_FOLDER.test(resource.path)) {
			void this.disk.p.then(disk => {
				if (disk && !store.isDisposed) {
					store.add(disk.provider.watch(this.target(disk, resource.path), opts));
				}
			});
		}
		return store;
	}

	async stat(resource: URI): Promise<IStat> {
		const to = await this.locate(resource);
		return to.provider.stat(to.resource);
	}

	async readdir(resource: URI): Promise<[string, FileType][]> {
		const to = await this.locate(resource);
		try {
			return await to.provider.readdir(to.resource);
		} catch (error) {
			if (to.disk && isNotFound(error)) {
				return []; // Como la base de datos.
			}
			throw error;
		}
	}

	async readFile(resource: URI): Promise<Uint8Array> {
		const to = await this.locate(resource);
		return to.provider.readFile(to.resource);
	}

	async mkdir(resource: URI): Promise<void> {
		const to = await this.locate(resource);
		return to.disk ? this.createFolder(to.disk, to.resource) : to.provider.mkdir(to.resource);
	}

	async writeFile(resource: URI, content: Uint8Array, opts: IFileWriteOptions): Promise<void> {
		const to = await this.locate(resource);
		if (!to.disk) {
			return to.provider.writeFile(to.resource, content, opts);
		}
		await this.save(to.disk, to.resource, content, opts);
		this.changed(resource, FileChangeType.UPDATED);
	}

	async delete(resource: URI, opts: IFileDeleteOptions): Promise<void> {
		const inside = opts.recursive && !USER_FILE.test(resource.path) && resource.path.startsWith(`${HOME}/profiles/`);
		const disk = inside ? await this.getDisk() : undefined;
		const to = await this.locate(resource);
		const remove = async (target: URI, provider: Provider) => {
			try {
				await provider.delete(target, { ...opts, useTrash: false, atomic: false });
			} catch (error) {
				if (!isNotFound(error)) {
					throw error;
				}
			}
		};
		await remove(to.resource, to.provider);
		if (disk) { // Un perfil entero: tiene parte en cada sitio.
			await remove(this.target(disk, resource.path), disk.provider);
		}
		if (to.disk || disk) {
			this.changed(resource, FileChangeType.DELETED);
		}
	}

	async rename(from: URI, to: URI, opts: IFileOverwriteOptions): Promise<void> {
		const [source, target] = [await this.locate(from), await this.locate(to)];
		if (source.provider !== target.provider) {
			await this.writeFile(to, await this.readFile(from), { create: true, overwrite: opts.overwrite, unlock: false, atomic: false });
			return this.delete(from, { recursive: false, useTrash: false, atomic: false });
		}
		if (target.disk) {
			await this.createFolder(target.disk, dirname(target.resource));
		}
		await source.provider.rename(source.resource, target.resource, opts);
		if (source.disk) {
			this.changed(from, FileChangeType.DELETED);
			this.changed(to, FileChangeType.ADDED);
		}
	}

	/** "Reset User Data": la base de datos ya la vacia VS Code. */
	async reset(): Promise<void> {
		for (const name of ['settings.json', 'keybindings.json', 'tasks.json', 'mcp.json', 'chatLanguageModels.json', 'snippets', 'prompts']) {
			await this.delete(this.resource(`${HOME}/${name}`), { recursive: true, useTrash: false, atomic: false });
		}
	}
}

let current: UserFilesProvider | undefined;

export function createUserFiles(database: Provider, logService: ILogService): UserFilesProvider {
	return current = new UserFilesProvider(database, logService);
}

export function connectUserFiles(fileService: IFileService, remoteAgentService: IRemoteAgentService, logService: ILogService): void {
	current?.connect(fileService, remoteAgentService).catch(error => logService.error('[obsidium] ajustes sin conexion:', error));
}

/** Espera a que se copien los de la base de datos. `false` si no se pudo. */
export async function userFilesOnDisk(): Promise<boolean> {
	return !!await current?.getDisk();
}

export async function resetUserFiles(): Promise<void> {
	await current?.reset();
}
