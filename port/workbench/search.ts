// Buscar en archivos y Ctrl+P con el servidor de Rust (search.rs) en vez del extension host. Que se incluye y que se excluye lo
// decide el mismo codigo de VS Code, aqui en la ventana: Rust lanza ripgrep, lee sus resultados y ordena los de Ctrl+P.

import { CancellationToken } from 'vs/base/common/cancellation.js';
import { isEqualOrParent } from 'vs/base/common/extpath.js';
import { getExcludeExceptions, IExpression, parse, parseExcludeExpression } from 'vs/base/common/glob.js';
import { DisposableStore, IDisposable } from 'vs/base/common/lifecycle.js';
import { ResourceMap } from 'vs/base/common/map.js';
import { Schemas } from 'vs/base/common/network.js';
import { basename, dirname, relative } from 'vs/base/common/path.js';
import { dirname as parent } from 'vs/base/common/resources.js';
import { URI } from 'vs/base/common/uri.js';
import { generateUuid } from 'vs/base/common/uuid.js';
import { localize } from 'vs/nls.js';
import { IConfigurationService } from 'vs/platform/configuration/common/configuration.js';
import { IFileService } from 'vs/platform/files/common/files.js';
import { IRemoteAgentService } from 'vs/workbench/services/remote/common/remoteAgentService.js';
import {
	DEFAULT_MAX_SEARCH_RESULTS, DEFAULT_TEXT_SEARCH_PREVIEW_OPTIONS, hasSiblingPromiseFn, IFileMatch, IFileQuery, IFolderQuery, IRawFileMatch,
	ISearchComplete, ISearchProgressItem, ISearchResultProvider, ITextQuery, ITextSearchResult, QueryGlobTester, resultIsMatch, SearchError,
	SearchErrorCode, serializeSearchError, TextSearchCompleteMessageType,
} from 'vs/workbench/services/search/common/search.js';
import { TextSearchManager } from 'vs/workbench/services/search/common/textSearchManager.js';
import { toCanonicalName } from 'vs/workbench/services/textfile/common/encoding.js';

type Files = { files: [folder: number, path: string][]; limitHit: boolean };
type FileResults = { folder: number; path: string; results: ITextSearchResult[] };
type TextEvent = { files?: FileResults[]; end?: { limitHit?: boolean; loops?: string[]; error?: string } };
type RunEvent = { out?: string; end?: { code: number; errors: string; loops: boolean; failed?: string } };
/** Una pasada de ripgrep por una carpeta. Con excepciones hace falta otra, que solo acepta lo que ellas recuperan. */
type Run = { folder: number; path: string; args: string[]; isExcepted?: (path: string) => boolean };
// VS Code no exporta estas dos funciones: lo hace build-workbench.mjs.
type FileArgs = { getRgArgs(query: IFileQuery, folder: IFolderQuery, include?: IExpression, exclude?: IExpression, threads?: number, exceptions?: readonly string[]): { args: string[]; siblingClauses: IExpression } };
type TextErrors = { rgErrorMsgForDisplay(message: string): { message: string; code: SearchErrorCode } | undefined };

const hasSiblings = (expression: IExpression | undefined) => Object.values(expression ?? {}).some(value => typeof value === 'object');
const slashes = (path: string) => path.replaceAll('\\', '/');

export class RustSearch implements ISearchResultProvider {
	/** Listas ya filtradas que se estan preparando para Ctrl+P. */
	private readonly preparing = new Map<string, Promise<unknown>>();

	constructor(
		@IRemoteAgentService private readonly remoteAgentService: IRemoteAgentService,
		@IConfigurationService private readonly configurationService: IConfigurationService,
		@IFileService private readonly fileService: IFileService,
	) { }

	async getAIName(): Promise<undefined> {
		return undefined;
	}

	async clearCache(cacheKey: string): Promise<void> {
		await this.channel.call('clear', [cacheKey]);
	}

	async fileSearch(query: IFileQuery, token: CancellationToken = CancellationToken.None): Promise<ISearchComplete> {
		const folders = await this.localFolders(query);
		const extra = new Map((query.extraFileResources ?? []).map(uri => [URI.file(uri.path).fsPath, uri]));
		const localQuery: IFileQuery = { ...query, folderQueries: folders, extraFileResources: [...extra.keys()].map(path => URI.file(path)) };
		const resource = (folder: number, path: string) => folder < 0 ? extra.get(path)! : URI.joinPath(query.folderQueries[folder].folder, slashes(path));
		if (!query.sortByScore || query.exists || query.shouldGlobMatchFilePattern) {
			const { matches, limitHit } = await this.walk(localQuery, token);
			return { limitHit, messages: [], results: matches.map(([folder, path]) => ({ resource: resource(folder, path) })) };
		}
		const { files, limitHit } = await this.rank(localQuery, token);
		return { limitHit, messages: [], results: files.map(([folder, path]) => ({ resource: resource(folder, path) })) };
	}

	/** Ctrl+P: Rust guarda la lista de archivos, la filtra con lo escrito y devuelve los mejores. */
	private async rank(query: IFileQuery, token: CancellationToken): Promise<Files> {
		const cacheKey = query.cacheKey ?? generateUuid();
		const excluded = parseExcludeExpression(query.excludePattern ?? {}, { ignoreCase: query.ignoreGlobCase }).matches;
		const included = query.includePattern && parse(query.includePattern, { ignoreCase: query.ignoreGlobCase });
		const direct = included ? undefined : await this.directFolders(query);
		const request = {
			cacheKey, limit: query.maxResults ?? DEFAULT_MAX_SEARCH_RESULTS, pattern: query.filePattern,
			extra: (query.extraFileResources ?? []).map(uri => uri.fsPath).filter(path => !excluded(path, basename(path)) && (!included || included(path, basename(path)))),
			folders: direct ?? query.folderQueries.map(folder => ({ path: folder.folder.fsPath, name: folder.folderName })),
			prepared: !direct,
		};
		try {
			let found = await this.channel.call<Files | null>('files', [request]);
			while (!found && !token.isCancellationRequested) {
				await this.prepare(cacheKey, query);
				found = await this.channel.call<Files | null>('files', [request]);
			}
			return found ?? { files: [], limitHit: false };
		} finally {
			if (cacheKey !== query.cacheKey) {
				await this.clearCache(cacheKey);
			}
		}
	}

	/** Deja en Rust la lista de archivos ya filtrada por VS Code. */
	private async prepare(cacheKey: string, query: IFileQuery): Promise<void> {
		let preparing = this.preparing.get(cacheKey);
		if (!preparing) {
			// No se cancela: la aprovechan las letras siguientes.
			preparing = this.walk({ ...query, filePattern: undefined, maxResults: undefined, extraFileResources: [] }, CancellationToken.None).then(({ matches }) => {
				const lists: string[][] = query.folderQueries.map(() => []);
				matches.forEach(([folder, path]) => lists[folder].push(path));
				return this.channel.call('keep', [cacheKey, lists.map(list => list.join('\n'))]);
			}).finally(() => this.preparing.delete(cacheKey));
			this.preparing.set(cacheKey, preparing);
		}
		await preparing;
	}

	/** Las carpetas con sus argumentos si ripgrep basta para filtrar. Las exclusiones son las de `FileWalker`. */
	private async directFolders(query: IFileQuery): Promise<{ path: string; name?: string; args: string[] }[] | undefined> {
		const { getRgArgs } = await import('vs/workbench/services/search/node/ripgrepFileSearch.js') as unknown as FileArgs;
		const found: { path: string; name?: string; args: string[] }[] = [];
		for (const folder of query.folderQueries) {
			const path = folder.folder.fsPath;
			const exclude: IExpression = Object.assign({}, ...(folder.excludePattern ?? []).map(({ pattern }) => pattern), query.excludePattern);
			for (const other of query.folderQueries) {
				if (other !== folder && isEqualOrParent(other.folder.fsPath, path, query.ignoreGlobCase)) {
					exclude[relative(path, other.folder.fsPath)] = true;
				}
			}
			if (folder.includePattern || getExcludeExceptions(exclude).length || hasSiblings(exclude)) {
				return undefined;
			}
			found.push({ path, name: folder.folderName, args: getRgArgs(query, folder, undefined, exclude, this.threads).args });
		}
		return found;
	}

	/** Lista archivos con el `FileWalker` de VS Code, que recibe de Rust la salida de ripgrep. */
	private async walk(query: IFileQuery, token: CancellationToken): Promise<{ matches: [folder: number, path: string][]; limitHit: boolean }> {
		const [{ FileWalker }, { getRgArgs }] = await Promise.all([
			import('vs/workbench/services/search/node/fileSearch.js'),
			import('vs/workbench/services/search/node/ripgrepFileSearch.js') as unknown as Promise<FileArgs>,
		]);
		const spawn = async (...args: Parameters<FileArgs['getRgArgs']>) => {
			const rgArgs = getRgArgs(...args);
			const cwd = args[1].folder.fsPath;
			return { cmd: new RipgrepProcess(this.channel, cwd, rgArgs.args), rgDiskPath: 'rg', siblingClauses: rgArgs.siblingClauses, rgArgs, cwd };
		};
		const walker = new FileWalker(query, spawn as unknown as ConstructorParameters<typeof FileWalker>[1]);
		const folders = new Map(query.folderQueries.map(({ folder }, index) => [folder.fsPath, index]));
		const matches: [number, string][] = [];
		const cancellation = token.onCancellationRequested(() => walker.cancel());
		try {
			const limitHit = await new Promise<boolean>((resolve, reject) => walker.walk(query.folderQueries, query.extraFileResources ?? [], this.threads,
				({ base, relativePath }: IRawFileMatch) => matches.push([base === undefined ? -1 : folders.get(base)!, relativePath]),
				() => { }, (error, limitHit) => error ? reject(error) : resolve(limitHit)));
			return { matches, limitHit };
		} finally {
			cancellation.dispose();
		}
	}

	async textSearch(query: ITextQuery, onProgress?: (item: ISearchProgressItem) => void, token: CancellationToken = CancellationToken.None): Promise<ISearchComplete> {
		const runs = await this.textRuns(query);
		const { rgErrorMsgForDisplay } = await import('vs/workbench/services/search/node/ripgrepTextSearchEngine.js') as unknown as TextErrors;
		const maxResults = query.maxResults ?? DEFAULT_MAX_SEARCH_RESULTS;
		const matches = new ResourceMap<IFileMatch & { run: number }>();
		const store = new DisposableStore();
		try {
			const end = await new Promise<NonNullable<TextEvent['end']>>((resolve, reject) => {
				let left = maxResults;
				const add = ({ folder: run, path, results }: FileResults) => {
					const resource = URI.joinPath(query.folderQueries[runs[run].folder].folder, path);
					const existing = matches.get(resource);
					if (left < 0 || existing && existing.run !== run) {
						return; // Ya se llego al tope, o lo encontro la otra pasada.
					}
					const kept: ITextSearchResult[] = [];
					for (const result of results) {
						if (!resultIsMatch(result)) {
							kept.push(result);
							continue;
						}
						const { rangeLocations } = result;
						if (rangeLocations.length <= left) {
							kept.push(result);
						} else if (left > 0) {
							kept.push({ ...result, rangeLocations: rangeLocations.slice(0, left) });
						}
						left -= rangeLocations.length;
						if (left < 0) {
							resolve({ limitHit: true });
							break;
						}
					}
					if (existing) {
						existing.results!.push(...kept);
					} else if (kept.length) {
						matches.set(resource, { resource, results: kept, run });
					}
					if (kept.length) {
						onProgress?.({ resource, results: kept });
					}
				};
				const accepts = this.textFilter(query, runs);
				const waiting: Promise<void>[] = [];
				store.add(token.onCancellationRequested(() => resolve({})));
				store.add(this.channel.listen<TextEvent>('text', {
					folders: runs.map(({ path, args }) => ({ path, args })),
					// Con excepciones sobran resultados, que se quitan aqui.
					limit: runs.some(run => run.isExcepted) ? Number.MAX_SAFE_INTEGER : maxResults,
					preview: query.previewOptions ?? DEFAULT_TEXT_SEARCH_PREVIEW_OPTIONS,
				})(event => {
					for (const file of event.files ?? []) {
						const accepted = accepts(file);
						if (accepted === true) {
							add(file);
						} else if (accepted) {
							waiting.push(accepted.then(accepted => { if (accepted) { add(file); } }));
						}
					}
					if (event.end) {
						Promise.all(waiting).then(() => resolve(event.end!), reject);
					}
				}));
			});
			if (end.error && !matches.size) {
				const shown = end.limitHit === undefined ? { message: end.error, code: SearchErrorCode.rgProcessError } : rgErrorMsgForDisplay(end.error);
				if (shown) {
					throw serializeSearchError(new SearchError(shown.message, shown.code));
				}
			}
			return {
				limitHit: !!end.limitHit,
				results: [...matches.values()].map(({ resource, results }) => ({ resource, results })),
				messages: [...new Set(end.loops)].map(folder => ({
					type: TextSearchCompleteMessageType.Warning,
					text: localize('obsidium.search.loops', "Symbolic links in '{0}' were not followed because they form too many loops, so results may be incomplete.", folder),
				})),
			};
		} finally {
			store.dispose(); // Tambien para la busqueda si se cancelo.
		}
	}

	private async textRuns(query: ITextQuery): Promise<Run[]> {
		const { getRgArgs } = await import('vs/workbench/services/search/node/ripgrepTextSearchEngine.js');
		const { pattern, isRegExp, isCaseSensitive, isWordMatch, isMultiline } = query.contentPattern;
		const provider = { supportsExcludeExceptions: true, provideTextSearchResults: () => Promise.resolve({}) };
		const folders = await this.localFolders(query);
		const manager = new TextSearchManager({ query: { ...query, folderQueries: folders }, provider }, { readdir: () => Promise.resolve([]), toCanonicalName }, 'textSearchProvider');
		return folders.flatMap((folderQuery, folder) => {
			const folderOptions = manager['getSearchOptionsForFolder'](folderQuery);
			const path = folderQuery.folder.fsPath;
			const args = (exceptions?: readonly string[]) => getRgArgs({ pattern, isRegExp: !!isRegExp, isCaseSensitive: !!isCaseSensitive, isWordMatch: !!isWordMatch, isMultiline: !!isMultiline }, {
				folderOptions,
				numThreads: this.threads,
				maxResults: query.maxResults ?? DEFAULT_MAX_SEARCH_RESULTS,
				previewOptions: query.previewOptions ?? DEFAULT_TEXT_SEARCH_PREVIEW_OPTIONS,
				maxFileSize: query.maxFileSize,
				surroundingContext: query.surroundingContext ?? 0,
			}, exceptions);
			const runs: Run[] = [{ folder, path, args: args() }];
			const exceptions = folderOptions.excludeExceptions ?? [];
			if (exceptions.length) {
				const ignoreCase = !!folderOptions.ignoreGlobCase;
				const { isExcepted } = parseExcludeExpression(Object.fromEntries(exceptions.map(exception => [`!${exception}`, true])), { ignoreCase });
				runs.push({ folder, path, args: args(exceptions), isExcepted });
			}
			return runs;
		});
	}

	/** Los globs de ripgrep aceptan mas que los de VS Code. Con `when` hay que mirar ademas que archivos tiene al lado. */
	private textFilter(query: ITextQuery, runs: Run[]): (file: FileResults) => boolean | Promise<boolean> {
		const testers = query.folderQueries.map(folder => new QueryGlobTester(query, folder));
		const siblings = [query.excludePattern, ...query.folderQueries.flatMap(folder => folder.excludePattern?.map(({ pattern }) => pattern))].some(hasSiblings);
		const names = new Map<string, Promise<string[]>>();
		// Lo de una carpeta del proyecto que esta dentro de otra lo encuentra su propia pasada, con sus exclusiones.
		const nested = query.folderQueries.map(({ folder }) => query.folderQueries
			.filter(other => other.folder.path !== folder.path && isEqualOrParent(other.folder.path, folder.path, query.ignoreGlobCase, true))
			.map(other => other.folder.path.slice(folder.path.length).replace(/^\/+/, '')));
		return ({ folder: run, path }) => {
			const { folder, isExcepted } = runs[run];
			if (isExcepted && !isExcepted(path) || nested[folder].some(other => isEqualOrParent(path, other, query.ignoreGlobCase, true))) {
				return false;
			}
			if (!siblings) {
				return testers[folder].includedInQuerySync(path, basename(path));
			}
			return testers[folder].includedInQuery(path, basename(path), hasSiblingPromiseFn(() => {
				const key = `${folder}:${dirname(path)}`;
				let found = names.get(key);
				if (!found) {
					found = this.fileService.resolve(parent(URI.joinPath(query.folderQueries[folder].folder, path))).then(({ children }) => (children ?? []).map(({ name }) => name), () => []);
					names.set(key, found);
				}
				return found;
			}));
		};
	}

	/** El servidor esta en este equipo: las mismas carpetas, como archivos locales. */
	private async localFolders(query: IFileQuery | ITextQuery): Promise<IFolderQuery[]> {
		return Promise.all(query.folderQueries.map(async folder => {
			let path = folder.folder.path;
			if (folder.folder.scheme === Schemas.vscodeUserData) {
				// La carpeta User de userFiles.ts.
				const environment = await this.remoteAgentService.getRawEnvironment();
				path = environment ? path.replace(/^\/User(?=\/|$)/, () => parent(environment.globalStorageHome).path) : path;
			}
			return { ...folder, folder: URI.file(path) };
		}));
	}

	private get channel() {
		const connection = this.remoteAgentService.getConnection();
		if (!connection) {
			throw new Error('Sin conexion con el servidor');
		}
		return connection.getChannel('obsidiumSearch');
	}

	private get threads(): number | undefined {
		return this.configurationService.getValue<number | undefined>('search.ripgrep.maxThreads') || undefined;
	}
}

type Listener = (value?: unknown) => void;

/** Lo que `FileWalker` usa de un proceso de Node, con el ripgrep que lanza Rust. */
class RipgrepProcess {
	readonly pid = 1;
	readonly stdout = { on: (_event: 'data', listener: Listener) => this.on('out', listener), once: (_event: 'data', listener: Listener) => this.on('out', listener) };
	readonly stderr = { on: (_event: 'data', listener: Listener) => this.on('err', listener) };

	private readonly listeners = new Map<string, Listener[]>();
	private readonly subscription: IDisposable;

	constructor(channel: ReturnType<NonNullable<ReturnType<IRemoteAgentService['getConnection']>>['getChannel']>, path: string, args: string[]) {
		this.subscription = channel.listen<RunEvent>('run', { path, args })(({ out, end }) => {
			if (out) {
				this.fire('out', out);
			}
			if (end?.failed) {
				this.fire('error', new Error(end.failed));
			} else if (end) {
				// Con demasiados enlaces en bucle Rust lo para; `FileWalker` los cuenta y repite sin seguirlos.
				this.fire('err', end.loops ? 'File system loop found\n'.repeat(1001) : end.errors);
				this.fire('close', end.code);
			}
		});
	}

	on(event: string, listener: Listener): void {
		this.listeners.set(event, [...this.listeners.get(event) ?? [], listener]);
	}

	once(event: string, listener: Listener): void {
		this.on(event, listener);
	}

	kill(): void {
		this.subscription.dispose();
		queueMicrotask(() => this.fire('close', 1));
	}

	private fire(event: string, value: unknown): void {
		this.listeners.get(event)?.forEach(listener => listener(value));
	}
}
