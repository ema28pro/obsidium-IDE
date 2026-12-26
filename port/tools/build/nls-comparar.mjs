import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createNls as nuevo } from './nls-plugin.mjs';
import { createNls as viejo } from './nls-viejo.mjs';
const repo = join(import.meta.dirname, '../../..'), src = process.env.VSCODE_SRC;
const files = readdirSync(join(src, 'src/vs'), { recursive: true }).filter(file => file.endsWith('.ts') && !file.endsWith('.d.ts') && !file.includes('/test/')).map(file => join(src, 'src/vs', file));
const run = async (create, name) => {
	const nls = create({ repo, src }); let load; nls.plugin.setup({ onLoad: (_, callback) => load = callback });
	if (name === 'nuevo') { await load({ path: files.find(file => readFileSync(file, 'utf8').includes('localize(')) }); } // Que compile antes de medir.
	const start = performance.now(), results = await Promise.all(files.map(async path => (await load({ path }))?.contents ?? ''));
	console.log(name, (performance.now() - start) | 0, 'ms');
	const out = join(repo, `comparar-${name}`); mkdirSync(out, { recursive: true });
	const bundle = join(out, 'bundle.js'); writeFileSync(bundle, results.join('\n')); await nls.finalize(out, [bundle]);
	return { results, tables: ['bundle.js', 'nls.keys.json', 'nls.messages.json'].map(file => readFileSync(join(out, file), 'utf8')) };
};
const a = await run(viejo, 'viejo'), b = await run(nuevo, 'nuevo');
const different = files.filter((_, i) => a.results[i] !== b.results[i]);
console.log(`::notice title=Comparacion::${files.length} archivos, ${a.results.filter(Boolean).length} con textos, ${different.length} distintos, tablas iguales: ${a.tables.map((text, i) => text === b.tables[i])}`);
if (different.length || a.tables.some((text, i) => text !== b.tables[i])) { console.log('::error title=Distintos::' + different.slice(0, 15).join(' ')); process.exit(1); }
