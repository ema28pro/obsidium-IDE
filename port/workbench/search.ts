// Buscar en archivos y Ctrl+P con el servidor de Rust (search.rs) en vez del extension host. Los argumentos de ripgrep los prepara
// el codigo de VS Code. Lo poco habitual (excepciones con `!`, exclusiones con `when`, filtros al listar) sigue por el camino original.

import { CancellationToken } from 'vs/base/common/cancellation.js';
import { getExcludeExceptions, IExpression, parseExcludeExpression } from 'vs/base/common/glob.js';
import { isEqualOrParent } from 'vs/base/common/extpath.js';
import { DisposableStore } from 'vs/base/common/lifecycle.js';
import { ResourceMap } from 'vs/base/common/map.js';
import { basename, relative } from 'vs/base/common/path.js';
import { URI } from 'vs/base/common/uri.js';
import { localize } from 'vs/nls.js';
import { IConfigurationService } from 'vs/platform/configuration/common/configuration.js';
import { IRemoteAgentService } from 'vs/workbench/services/remote/common/remoteAgentService.js';
import {
	DEFAULT_MAX_SEARCH_RESULTS, DEFAULT_TEXT_SEARCH_PREVIEW_OPTIONS, IFileMatch, IFileQuery, IFolderQuery, ISearchComplete, ISearchProgressItem, ISearchResultProvider, ITextQuery,
	ITextSearchResult, QueryGlobTester, SearchError, SearchErrorCode, serializeSearchError, TextSearchCompleteMessageType,
} from 'vs/workbench/services/search/common/search.js';
import { TextSearchManager } from 'vs/workbench/services/search/common/textSearchManager.js';
import { toCanonicalName } from 'vs/workbench/services/textfile/common/encoding.js';

type Folder = { path: string; name?: string; args: string[] };
type Files = { files: [folder: number, path: string][]; limitHit: boolean };
type TextEvent = {
	files?: { folder: number; path: string; results: ITextSearchResult[] }[];
	end?: { limitHit?: boolean; loops?: string[]; error?: string };
};
// VS Code no exporta estas dos funciones: lo hace build-workbench.mjs.
type FileArgs = { getRgArgs(query: IFileQuery, folder: IFolderQuery, include: undefined, exclude: IExpression, threads?: number): { args: string[]; siblingClauses: IExpression } };
type TextErrors = { rgErrorMsgForDisplay(message: string): { message: string; code: SearchErrorCode } | undefined };

/** El servidor esta en este equipo: la misma ruta, como archivo local. */
const local = (uri: URI) => URI.file(uri.path);
const localFolders = (query: IFileQuery | ITextQuery) => query.folderQueries.map(folder => ({ ...folder, folder: local(folder.folder) }));

export class RustSearch implements ISearchResultProvider {

	constructor(
		private readonly original: ISearchResultProvider,
		@IRemoteAgentService private readonly remoteAgentService: IRemoteAgentService,
		@IConfigurationService private readonly configurationService: IConfigurationService,
	) { }

	getAIName(): Promise<string | undefined> {
		return this.original.getAIName();
	}

	async clearCache(cacheKey: string): Promise<void> {
		await Promise.all([this.channel?.call('clear', [cacheKey]), this.original.clearCache(cacheKey)]);
	}

	async fileSearch(query: IFileQuery, token?: CancellationToken): Promise<ISearchComplete> {
		const folders = query.sortByScore && !query.includePattern && !query.exists && !query.shouldGlobMatchFilePattern ? await this.fileFolders(query) : undefined;
		if (!this.channel || !folders) {
			return this.original.fileSearch(query, token);
		}
		const excluded = parseExcludeExpression(query.excludePattern ?? {}, { ignoreCase: query.ignoreGlobCase }).matches;
		const extra = new Map((query.extraFileResources ?? []).map(uri => [local(uri).fsPath, uri] as const).filter(([path]) => !excluded(path, basename(path))));
		const { files, limitHit } = await this.channel.call<Files>('files', [{
			cacheKey: query.cacheKey, pattern: query.filePattern, limit: query.maxResults ?? DEFAULT_MAX_SEARCH_RESULTS, extra: [...extra.keys()], folders,
		}]);
		return {
			limitHit,
			messages: [],
			results: files.map(([folder, path]) => ({ resource: folder < 0 ? extra.get(path)! : URI.joinPath(query.folderQueries[folder].folder, path) })),
		};
	}

	async textSearch(query: ITextQuery, onProgress?: (item: ISearchProgressItem) => void, token: CancellationToken = CancellationToken.None): Promise<ISearchComplete> {
		const folders = await this.textFolders(query);
		const channel = this.channel;
		if (!channel || !folders) {
			return this.original.textSearch(query, onProgress, token);
		}
		const { rgErrorMsgForDisplay } = await import('vs/workbench/services/search/node/ripgrepTextSearchEngine.js') as unknown as TextErrors;
		const testers = query.folderQueries.map(folder => new QueryGlobTester(query, folder));
		const matches = new ResourceMap<IFileMatch>();
		const add = ({ folder, path, results }: NonNullable<TextEvent['files']>[number]) => {
			if (!testers[folder].includedInQuerySync(path, basename(path))) {
				return;
			}
			const match = { resource: URI.joinPath(query.folderQueries[folder].folder, path), results };
			const existing = matches.get(match.resource);
			if (existing) {
				existing.results?.push(...results);
			} else {
				matches.set(match.resource, match);
			}
			onProgress?.(match);
		};
		const store = new DisposableStore();
		try {
			const end = await new Promise<NonNullable<TextEvent['end']>>(resolve => {
				store.add(token.onCancellationRequested(() => resolve({})));
				store.add(channel.listen<TextEvent>('text', { folders, limit: query.maxResults ?? DEFAULT_MAX_SEARCH_RESULTS, preview: query.previewOptions ?? DEFAULT_TEXT_SEARCH_PREVIEW_OPTIONS })(event => {
					event.files?.forEach(add);
					if (event.end) {
						resolve(event.end);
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
				results: [...matches.values()],
				messages: (end.loops ?? []).map(folder => ({
					type: TextSearchCompleteMessageType.Warning,
					text: localize('obsidium.search.loops', "Symbolic links in '{0}' were not followed because they form too many loops, so results may be incomplete.", folder),
				})),
			};
		} finally {
			store.dispose(); // Tambien para la busqueda si se cancelo.
		}
	}

	private get channel() {
		return this.remoteAgentService.getConnection()?.getChannel('obsidiumSearch');
	}

	private get threads(): number | undefined {
		return this.configurationService.getValue<number | undefined>('search.ripgrep.maxThreads') || undefined;
	}

	/** Las exclusiones de cada carpeta, como en `FileWalker`: las suyas, las de la busqueda y las carpetas del proyecto que lleva dentro. */
	private async fileFolders(query: IFileQuery): Promise<Folder[] | undefined> {
		const { getRgArgs } = await import('vs/workbench/services/search/node/ripgrepFileSearch.js') as unknown as FileArgs;
		const folders = localFolders(query);
		const found: Folder[] = [];
		for (const folder of folders) {
			const path = folder.folder.fsPath;
			const exclude: IExpression = Object.assign({}, ...(folder.excludePattern ?? []).map(({ pattern }) => pattern), query.excludePattern);
			for (const other of folders) {
				if (other !== folder && isEqualOrParent(other.folder.fsPath, path, query.ignoreGlobCase)) {
					exclude[relative(path, other.folder.fsPath)] = true;
				}
			}
			const { args, siblingClauses } = getRgArgs(query, folder, undefined, exclude, this.threads);
			if (getExcludeExceptions(exclude).length || Object.keys(siblingClauses).length) {
				return undefined;
			}
			found.push({ path, name: folder.folderName, args });
		}
		return found;
	}

	private async textFolders(query: ITextQuery): Promise<Folder[] | undefined> {
		const patterns = [query.excludePattern, ...query.folderQueries.flatMap(folder => folder.excludePattern?.map(({ pattern }) => pattern))];
		if (patterns.some(pattern => pattern && (getExcludeExceptions(pattern).length || Object.values(pattern).some(value => typeof value === 'object')))) {
			return undefined;
		}
		const { getRgArgs } = await import('vs/workbench/services/search/node/ripgrepTextSearchEngine.js');
		const { pattern, isRegExp, isCaseSensitive, isWordMatch, isMultiline } = query.contentPattern;
		if (!pattern) {
			return undefined;
		}
		const provider = { provideTextSearchResults: () => Promise.resolve({}) };
		const manager = new TextSearchManager({ query, provider }, { readdir: () => Promise.resolve([]), toCanonicalName }, 'textSearchProvider');
		return localFolders(query).map(folder => ({
			path: folder.folder.fsPath,
			args: getRgArgs({ pattern, isRegExp: !!isRegExp, isCaseSensitive: !!isCaseSensitive, isWordMatch: !!isWordMatch, isMultiline: !!isMultiline }, {
				folderOptions: manager['getSearchOptionsForFolder'](folder),
				numThreads: this.threads,
				maxResults: query.maxResults ?? DEFAULT_MAX_SEARCH_RESULTS,
				previewOptions: query.previewOptions ?? DEFAULT_TEXT_SEARCH_PREVIEW_OPTIONS,
				maxFileSize: query.maxFileSize,
				surroundingContext: query.surroundingContext ?? 0,
			}),
		}));
	}
}
