// Textos traducibles, como build/next/nls-plugin.ts de VS Code. El trabajo lo hace `crates/nls`, en Rust; aqui solo se conecta con esbuild.
import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { createInterface } from 'node:readline';

export function createNls({ repo, src }) {
	const srcDir = join(src, 'src').replaceAll('\\', '/');
	const waiting = new Map();
	let nextId = 0;
	let failure;
	const fail = error => {
		failure ??= error;
		waiting.forEach(({ reject }) => reject(failure));
		waiting.clear();
	};

	const tool = spawn('cargo', ['run', '--quiet', '--locked', '--profile', 'herramienta', '-p', 'nls'], { cwd: repo, stdio: ['pipe', 'pipe', 'inherit'] });
	tool.on('error', fail);
	tool.on('exit', code => fail(new Error(`crates/nls termino con codigo ${code}`)));
	tool.stdin.on('error', fail);
	createInterface({ input: tool.stdout, crlfDelay: Infinity }).on('line', line => {
		const { id, text, error } = JSON.parse(line);
		const { resolve, reject } = waiting.get(id);
		waiting.delete(id);
		error ? reject(new Error(error)) : resolve(text ?? undefined);
	});
	const ask = request => new Promise((resolve, reject) => {
		if (failure) {
			return reject(failure);
		}
		waiting.set(++nextId, { resolve, reject });
		tool.stdin.write(JSON.stringify({ ...request, id: nextId }) + '\n');
	});

	// Devuelve el codigo con las claves cambiadas por marcadores, o `undefined` si no hay nada que traducir.
	const transform = async (path, text) => {
		const file = path.replaceAll('\\', '/');
		if (file.startsWith(srcDir + '/') && file.endsWith('.ts') && !file.endsWith('.d.ts') && text.includes('localize')) {
			return ask({ op: 'extract', module: relative(srcDir, file).replaceAll('\\', '/').replace(/\.ts$/, ''), text });
		}
	};

	const plugin = {
		name: 'obsidium-nls',
		setup(build) {
			build.onLoad({ filter: /\.ts$/ }, async args => {
				const contents = await transform(args.path, readFileSync(args.path, 'utf8'));
				return contents === undefined ? undefined : { contents, loader: 'ts' };
			});
		},
	};

	// Cambia los marcadores por el indice en la tabla ordenada y escribe nls.keys.json / nls.messages.json en `out`.
	const finalize = async (out, files) => {
		console.log(await ask({ op: 'finish', out, files }));
		tool.stdin.end();
	};

	return { plugin, finalize };
}
