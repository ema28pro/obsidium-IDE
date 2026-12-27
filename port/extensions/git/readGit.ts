// Pregunta al servidor de Obsidium (git.rs) lo que la extension de Git sacaba arrancando `git.exe`.
// Los cambios que lo usan estan en `REWRITES`, en port/tools/build/build-extensions.mjs.
import { relative } from 'node:path';
import { commands } from 'vscode';

/** `undefined`: el servidor no lo sabe y hay que preguntarselo a Git. */
export async function readGit<T>(root: string, method: string, request: object = {}): Promise<T | undefined> {
	try {
		return await commands.executeCommand<T>('_obsidium.git', method, { root, ...request });
	} catch {
		return undefined;
	}
}

interface Commit {
	commitDate?: unknown;
}

/** Como `getRefs` de la extension. */
export async function readRefs<T extends { readonly commitDetails?: Commit }>(root: string, query: { contains?: string; count?: number; pattern?: string | string[]; sort?: string; includeCommitDetails?: boolean }): Promise<T[] | undefined> {
	if (query.contains) {
		return undefined;
	}
	const patterns = (query.pattern ? [query.pattern].flat() : []).map(pattern => pattern.startsWith('refs/') ? pattern : `refs/${pattern}`);
	const refs = await readGit<T[]>(root, 'refs', { patterns, count: query.count, sort: query.sort, details: !!query.includeCommitDetails });
	for (const { commitDetails } of refs ?? []) {
		if (commitDetails) {
			commitDetails.commitDate = new Date(Number(commitDetails.commitDate) * 1000);
		}
	}
	return refs;
}

interface LogOptions {
	range?: string;
	refNames?: string[];
	maxEntries?: number;
	skip?: number;
	shortStats?: boolean;
}

/** Como `log` de la extension, para lo que pide el historial: ramas enteras, sin buscar ni limitar a un archivo. */
export async function readLog(root: string, options: LogOptions = {}) {
	const known = new Set(['refNames', 'maxEntries', 'skip', 'shortStats', 'silent']);
	if (!options.refNames || Object.entries(options).some(([name, value]) => value !== undefined && !known.has(name))) {
		return undefined;
	}
	interface Commit {
		readonly hash: string;
		readonly message: string;
		readonly parents: string[];
		readonly authorName: string;
		readonly authorEmail: string;
		readonly authorDate: number;
		readonly commitDate: number;
		readonly refNames: string[];
		readonly shortStat?: { files: number; insertions: number; deletions: number };
	}
	const commits = await readGit<Commit[]>(root, 'log', { refs: options.refNames, count: options.maxEntries, skip: options.skip, stats: !!options.shortStats });
	return commits?.map(commit => ({ ...commit, shortStat: commit.shortStat, authorDate: new Date(commit.authorDate * 1000), commitDate: new Date(commit.commitDate * 1000) }));
}

/** De `paths`, los que Git ignora. */
export async function readIgnored(root: string, paths: string[]): Promise<Set<string> | undefined> {
	const positions = await readGit<number[]>(root, 'ignored', { paths: paths.map(path => relative(root, path).replaceAll('\\', '/')) });
	return positions && new Set(positions.map(position => paths[position]));
}

/** Contenido de un archivo en `ref`, o en lo preparado si es "". */
export async function readContent(root: string, ref: string, path: string): Promise<Buffer | undefined> {
	const content = await readGit<{ buffer: Uint8Array }>(root, 'content', { ref, path });
	return content && Buffer.from(content.buffer.buffer, content.buffer.byteOffset, content.buffer.byteLength);
}
