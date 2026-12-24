// Junta los temas de fabrica en una sola extension. Se conserva `vscode.theme-defaults`, la que VS Code busca por su nombre.
import { cpSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const json = path => JSON.parse(readFileSync(path, 'utf8'));

export const themePackId = 'vscode.theme-defaults';

// Devuelve cuantas carpetas de temas quedaron dentro del paquete.
export function buildThemePack(extensionsDir) {
	const base = join(extensionsDir, 'theme-defaults');
	const manifest = json(join(base, 'package.json'));
	const nls = json(join(base, 'package.nls.json'));
	manifest.displayName = 'Theme Pack';
	manifest.description = 'Color and file icon themes included with Obsidium';

	const others = readdirSync(extensionsDir).filter(name => name.startsWith('theme-') && name !== 'theme-defaults');
	for (const name of others) {
		const dir = join(extensionsDir, name);
		const { contributes } = json(join(dir, 'package.json'));
		const texts = json(join(dir, 'package.nls.json'));
		for (const [kind, items] of Object.entries(contributes)) {
			if (!['themes', 'iconThemes', 'productIconThemes'].includes(kind)) {
				throw new Error(`${name} aporta ${kind}: no cabe en el paquete de temas`);
			}
			for (const item of items) {
				const key = item.label.match(/^%(.+)%$/)?.[1];
				if (key) {
					nls[`${name}.${key}`] = texts[key];
					item.label = `%${name}.${key}%`;
				}
				item.path = `./${name}/${item.path.replace(/^\.\//, '')}`;
				(manifest.contributes[kind] ??= []).push(item);
			}
		}
		// La carpeta entera: lleva tambien sus avisos de licencia.
		cpSync(dir, join(base, name), { recursive: true });
		rmSync(dir, { recursive: true });
	}
	writeFileSync(join(base, 'package.json'), JSON.stringify(manifest, null, '\t'));
	writeFileSync(join(base, 'package.nls.json'), JSON.stringify(nls, null, '\t'));
	return others.length + 1;
}
