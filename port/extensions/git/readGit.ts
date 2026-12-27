// Pregunta al servidor de Obsidium (git.rs) lo que la extension de Git sacaba arrancando `git.exe`.
// Los cambios que lo usan estan en `REWRITES`, en port/tools/build/build-extensions.mjs.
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

/** Contenido de un archivo en `ref`, o en lo preparado si es "". */
export async function readContent(root: string, ref: string, path: string): Promise<Buffer | undefined> {
	const content = await readGit<{ buffer: Uint8Array }>(root, 'content', { ref, path });
	return content && Buffer.from(content.buffer.buffer, content.buffer.byteOffset, content.buffer.byteLength);
}
