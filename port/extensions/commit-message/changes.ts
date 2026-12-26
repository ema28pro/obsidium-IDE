// Los cambios que se mandan a la IA: lo preparado o, si no hay nada preparado, todo. Nunca los archivos que suelen llevar claves.
import { execFile } from 'node:child_process';
import { open, stat } from 'node:fs/promises';
import { join } from 'node:path';

const SECRETS = ['.env', '.env.*', '*.env', '.envrc', '*.pem', '*.key', '*.pfx', '*.p12', '*.jks', '*.keystore', 'id_rsa*', 'id_ed25519*', '.npmrc', '.netrc', '.pypirc', 'credentials', 'credentials.json', 'secrets.json', 'secrets.y*ml'];
const WITHOUT_SECRETS = ['--', '.', ...SECRETS.flatMap(name => [`:(exclude,icase,glob)**/${name}`, `:(exclude,icase,glob)**/${name}/**`])];
const MAX_NEW_FILE = 100_000;
const MAX_NEW_FILES = 500;

export interface Changes {
	/** Un texto por archivo. */
	readonly files: string[];
	/** Nombres y lineas cambiadas, sin contenido. */
	readonly summary: string;
	readonly size: number;
	readonly omitted: number;
	readonly recent: string;
}

export async function readChanges(git: string, root: string): Promise<Changes> {
	const run = (...args: string[]) => new Promise<string>((done, fail) => execFile(git, args,
		{ cwd: root, windowsHide: true, maxBuffer: 256 * 1024 * 1024 }, (error, stdout) => error ? fail(error) : done(stdout)));
	const names = async (...args: string[]) => (await run(...args)).split('\0').filter(Boolean);

	const staged = (await names('diff', '--cached', '--name-only', '-z')).length > 0;
	// Ni programas externos ni conversores que haya configurado el repositorio.
	const diff = ['diff', ...(staged ? ['--cached'] : []), '--no-ext-diff', '--no-textconv', '--no-color'];
	const others = ['ls-files', '--others', '--exclude-standard', '-z'];
	const [all, safe, text, stats, newAll, newSafe, recent] = await Promise.all([
		names(...diff, '--name-only', '-z'),
		names(...diff, '--name-only', '-z', ...WITHOUT_SECRETS),
		run(...diff, ...WITHOUT_SECRETS),
		run(...diff, '--stat=160', ...WITHOUT_SECRETS),
		staged ? [] : names(...others),
		staged ? [] : names(...others, ...WITHOUT_SECRETS),
		run('log', '-8', '--format=%s').catch(() => ''), // Sin commits todavia.
	]);

	const files = text.split(/^(?=diff --git )/m).filter(Boolean);
	let size = text.length;
	for (const name of newSafe.slice(0, MAX_NEW_FILES)) {
		const file = await readNewFile(join(root, name));
		files.push(`new file: ${name}\n${file.text}\n`);
		size += file.size;
	}
	return {
		files, size, recent,
		summary: stats + newSafe.map(name => ` ${name} (new file)\n`).join(''),
		omitted: all.length - safe.length + newAll.length - newSafe.length,
	};
}

async function readNewFile(path: string): Promise<{ text: string; size: number }> {
	try {
		const { size } = await stat(path);
		const file = await open(path);
		try {
			const { buffer, bytesRead } = await file.read(Buffer.alloc(Math.min(size, MAX_NEW_FILE)));
			const content = buffer.subarray(0, bytesRead);
			return content.includes(0) ? { text: '(binary)', size: 0 } : { text: content.toString('utf8'), size: bytesRead };
		} finally {
			await file.close();
		}
	} catch {
		return { text: '(unreadable)', size: 0 };
	}
}

/** Un trozo de cada archivo, sin pasar de `limit` en total. */
export function trim(files: string[], limit: number): string {
	const each = Math.max(200, Math.floor(limit / files.length));
	return files.map(file => file.length > each ? `${file.slice(0, each)}\n[...]\n` : file).join('').slice(0, limit);
}
