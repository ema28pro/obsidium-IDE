// La carpeta de obsidium-vscode: la de la variable de entorno VSCODE_SRC o, si no existe, la de .cargo/config.toml.
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const repo = resolve(import.meta.dirname, '../../..');
export const vscodeSrc = resolve(repo, process.env.VSCODE_SRC
	?? readFileSync(join(repo, '.cargo/config.toml'), 'utf8').match(/^VSCODE_SRC\s*=[^"\n]*"([^"]+)"/m)[1]);
