// Empaqueta en out-workbench/extensions las extensiones integradas de VS Code que llevan codigo.
// Usa los scripts `esbuild*.mts` de cada una, que escriben en su propio `dist/`, y copia lo que
// su `.vscodeignore` deja pasar, como hace build/lib/extensions.ts.
// Uso, tras build-workbench: bun port/tools/build/build-extensions.mjs [nombre...]
import { spawn } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { VSCODE_NAME } from './product-name.mjs';

const root = resolve(import.meta.dirname, '../../..');
const source = join(resolve(root, process.env.VSCODE_SRC
	?? readFileSync(join(root, '.cargo/config.toml'), 'utf8').match(/^VSCODE_SRC\s*=[^"\n]*"([^"]+)"/m)[1]), 'extensions');
const target = join(root, 'out-workbench/extensions');
// En vendor/ ya vienen empaquetadas.
if (!existsSync(join(source, 'package.json'))) {
	cpSync(source, target, { recursive: true });
	process.exit();
}

// La version 3 exporta la propia funcion.
const glob = createRequire(join(source, 'package.json'))('minimatch');
const minimatch = glob.minimatch ?? glob;

// Pruebas, servicios de Microsoft que no usamos y la ayuda para crear extensiones, que esta en Open VSX.
const EXCLUDED = /^(extension-editing|microsoft-authentication|tunnel-forwarding|vscode-.*)$/;
// `esbuild.browser.mts` es para el extension host web; aqui corren en Bun.
const SCRIPTS = ['esbuild.mts', 'esbuild.webview.mts', 'esbuild.notebook.mts', 'esbuild.markdownEditor.mts', '.esbuild.mts'];
// Copilot Chat (MIT) no esta en Open VSX: sin el paquete integrado el chat no puede configurarse.
const SCRIPT_ARGS = { copilot: ['--shipped-bundles-only'] };
const ALWAYS_IGNORED = ['.vscodeignore', '.gitignore', '**/node_modules/**', '**/.git/**', '**/*.map', '**/*.vsix'];
// Dependencias que el paquete de la extension deja fuera.
const PACKAGED = { git: ['@vscode/fs-copyfile'] };
const PARALLEL = 4;

// Cambios al empaquetar, sin tocar las fuentes: fallan si el texto original ya no esta.
const REWRITES = {
	npm: {
		entries: ['npmMain'],
		files: {
			'tasks.ts': [['const document: TextDocument = await workspace.openTextDocument(packageJsonUri);', 'const document = await readScriptSource(packageJsonUri) as TextDocument;']],
		},
		imports: { readScriptSource: 'port/extensions/npm/scriptSource.ts' },
	},
	// Las lecturas las responde el servidor. Lo que no sabe sigue el camino original.
	git: {
		entries: ['main', 'askpass-main', 'git-editor-main'],
		external: ['vscode', '@vscode/fs-copyfile', 'supports-color'],
		files: {
			'git.ts': [
				["\t\tconst args = ['for-each-ref'];\n\n\t\tlet supportsAheadBehind = true;", `
		const known = await readGit<Branch>(this.repositoryRoot, 'branch', { name });
		if (known) {
			return known;
		}
$&`],
				["\t\tconst args = ['for-each-ref'];\n\n\t\tif (query.count) {", `
		const known = await readRefs<Ref | Branch>(this.repositoryRoot, query);
		if (known) {
			return known;
		}
$&`],
				["\t\t\tconst result = await this.exec(['rev-parse', ref]);", `
			const known = await readGit<string>(this.repositoryRoot, 'resolve', { ref });
			if (known) {
				return known;
			}
$&`],
				["\t\t\tconst args = ['merge-base'];", `
			const known = refs.length ? undefined : await readGit<string | null>(this.repositoryRoot, 'mergeBase', { one: ref1, two: ref2 });
			if (known !== undefined) {
				return known ?? undefined;
			}
$&`],
				["\t\tconst child = this.stream(['show', '--textconv', `${ref}:${relativePath}`]);", `
		const known = await readContent(this.repositoryRoot, ref, relativePath);
		if (known) {
			return known;
		}
$&`],
				["\t\tif (!treeish || treeish === ':1' || treeish === ':2' || treeish === ':3') { // index", `
		const known = await readGit<{ mode: string; object: string; size: number }>(this.repositoryRoot, 'details', { ref: treeish, path: this.sanitizeRelativePath(path) });
		if (known) {
			return known;
		}
$&`],
				["const result = await this.exec(['config', '--get', 'commit.template']);", `const known = await readGit<string | null>(this.repositoryRoot, 'commitTemplate');
			const result = known === undefined ? await this.exec(['config', '--get', 'commit.template']) : { stdout: known };`],
				["\t\tconst env = { GIT_OPTIONAL_LOCKS: '0' };", `
		const known = await readGit<{ status: IFileStatus[]; statusLength: number; didHitLimit: boolean }>(this.repositoryRoot, 'status', {
			limit: opts?.limit ?? 10000, similarity: opts?.similarityThreshold, untracked: opts?.untrackedChanges
		});
		if (opts?.cancellationToken?.isCancellationRequested) {
			throw new CancellationError();
		}
		if (known) {
			return known;
		}
$&`],
				["\t\tconst result = await this.exec(args, spawnOptions);\n\t\tif (result.exitCode) {\n\t\t\t// An empty repo", `
		const known = await readLog(this.repositoryRoot, options);
		if (known) {
			return known.map(commit => ({ ...commit, coAuthors: parseCoAuthors(commit.message) }));
		}
$&`],
				["\t\t\tconst args = ['-c', 'i18n.logOutputEncoding=UTF-8', 'blame', '--root', '--incremental'];", `
			const known = ref && !ignoreWhitespace ? await readGit<BlameInformation[]>(this.repositoryRoot, 'blame', { ref, path: this.sanitizeRelativePath(path) }) : undefined;
			if (known) {
				return known;
			}
$&`],
				["\t\ttry {\n\t\t\tawait this.exec(args, spawnOptions);\n\t\t} catch (err) {\n\t\t\tif (/No remote repository specified", `
		if (!options.ref && !options.all && options.depth === undefined && await readGit<boolean>(this.repositoryRoot, 'upToDate', { remote: options.remote, prune: options.prune })) {
			return;
		}
$&`],
				],
			'repository.ts': [
				["return this.run(Operation.CheckIgnore, () => {\n", `return this.run(Operation.CheckIgnore, async () => {
			const known = await readIgnored(this.root, filePaths.filter(filePath => isDescendant(this.root, filePath)));
			if (known) {
				return known;
			}
`],
			],
		},
		imports: { 'readGit, readRefs, readContent, readLog, readIgnored': 'port/extensions/git/readGit.ts' },
	},
};

const readJson = file => JSON.parse(readFileSync(file, 'utf8'));

function run(script, cwd, args = []) {
	return new Promise((done, fail) => {
		const child = spawn('node', [script, ...args], { cwd, stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true });
		let output = '';
		child.stdout.on('data', data => output += data);
		child.stderr.on('data', data => output += data);
		child.on('error', fail);
		child.on('exit', code => code === 0 ? done() : fail(new Error(`${script} en ${cwd}: codigo ${code}\n${output.slice(-1500)}`)));
	});
}

// Misma semantica que `createVscodeignoreFilter`.
function packagedFilter(dir) {
	const file = join(dir, '.vscodeignore');
	const patterns = existsSync(file) ? readFileSync(file, 'utf8').split(/[\r\n]/).map(line => line.trim()).filter(line => line && !line.startsWith('#')) : [];
	const all = [...ALWAYS_IGNORED, ...patterns, ...patterns.filter(p => !/(^|\/)[^/]*\*[^/]*$/.test(p)).map(p => p.endsWith('/') ? `${p}**` : `${p}/**`)];
	const matches = (path, pattern) => minimatch(path, pattern, { dot: true });
	const ignored = all.filter(p => !p.startsWith('!'));
	const kept = all.filter(p => p.startsWith('!')).map(p => p.slice(1));
	return path => !ignored.some(p => matches(path, p)) || kept.some(p => matches(path, p));
}

function* walk(dir, prefix = '') {
	for (const entry of readdirSync(join(dir, prefix), { withFileTypes: true })) {
		const path = prefix + entry.name;
		if (entry.isDirectory() && entry.name !== 'node_modules') {
			yield* walk(dir, `${path}/`);
		} else if (entry.isFile()) {
			yield path;
		}
	}
}

// Lo mismo que el `esbuild.mts` de la extension, con los cambios de REWRITES.
async function buildRewritten(name) {
	const { entries, external, files, imports } = REWRITES[name];
	const srcDir = join(source, name, 'src');
	const outdir = join(source, name, 'dist');
	const pending = new Map(Object.entries(files).map(([file, replace]) => [join(srcDir, file), replace]));
	const plugin = {
		name: 'obsidium-rewrite',
		setup(build) {
			build.onLoad({ filter: /\.ts$/ }, args => {
				const file = resolve(args.path);
				const replace = pending.get(file);
				if (!replace) {
					return;
				}
				let text = readFileSync(file, 'utf8').replaceAll('\r\n', '\n');
				for (const [from, to] of replace) {
					if (text.split(from).length !== 2) {
						throw new Error(`${file}: no se encuentra ${from}`);
					}
					text = text.replace(from, () => to.replace('$&', () => from));
				}
				pending.delete(file);
				const own = Object.entries(imports).map(([id, path]) => `import { ${id} } from ${JSON.stringify(join(root, path))};\n`);
				return { contents: own.join('') + text, loader: 'ts' };
			});
		},
	};
	const { run: bundle } = await import(pathToFileURL(join(source, 'esbuild-extension-common.mts')).href);
	await bundle({ platform: 'node', entryPoints: Object.fromEntries(entries.map(entry => [entry, join(srcDir, `${entry}.ts`)])), srcDir, outdir, additionalOptions: { plugins: [plugin], ...external && { external } } }, []);
	for (const path of walk(srcDir)) {
		if (!path.endsWith('.ts')) {
			mkdirSync(dirname(join(outdir, path)), { recursive: true });
			cpSync(join(srcDir, path), join(outdir, path));
		}
	}
	if (pending.size) {
		throw new Error(`${name}: no se ha empaquetado ${[...pending.keys()]}`);
	}
}

async function build(name) {
	const from = join(source, name);
	const to = join(target, name);
	if (REWRITES[name]) {
		await buildRewritten(name);
	} else {
		for (const script of SCRIPTS.filter(script => existsSync(join(from, script)))) {
			await run(script, from, SCRIPT_ARGS[name]);
		}
	}
	rmSync(to, { recursive: true, force: true });
	const packaged = packagedFilter(from);
	let bytes = 0;
	for (const path of walk(from)) {
		if (packaged(path)) {
			mkdirSync(dirname(join(to, path)), { recursive: true });
			cpSync(join(from, path), join(to, path));
			bytes += statSync(join(to, path)).size;
		}
	}
	for (const dependency of PACKAGED[name] ?? []) {
		for (const path of ['lib', 'package.json']) {
			cpSync(join(from, 'node_modules', dependency, path), join(to, 'node_modules', dependency, path), { recursive: true, dereference: true });
		}
	}
	const { scripts, dependencies, devDependencies, ...manifest } = readJson(join(from, 'package.json'));
	manifest.main &&= manifest.main.replace('/out/', '/dist/');
	delete manifest.browser;
	writeFileSync(join(to, 'package.json'), JSON.stringify(manifest));
	const main = manifest.main && join(to, manifest.main);
	if (main && !existsSync(main) && !existsSync(`${main}.js`)) {
		throw new Error(`${name}: falta ${manifest.main}`);
	}
	return { extension: name, KB: Math.round(bytes / 1024) };
}

const requested = process.argv.slice(2);
const names = readdirSync(source).filter(name => {
	const manifest = join(source, name, 'package.json');
	return !EXCLUDED.test(name) && existsSync(manifest) && (requested.length ? requested.includes(name)
		// Las de notebooks y vistas previas no tienen `main`, pero tambien se compilan.
		: readJson(manifest).main || SCRIPTS.some(script => existsSync(join(source, name, script))));
});
const results = [], errors = [], queue = [...names];
await Promise.all(Array.from({ length: PARALLEL }, async () => {
	for (let name; (name = queue.shift());) {
		await build(name).then(result => results.push(result), error => errors.push(error));
	}
}));

// La nuestra que escribe mensajes de commit.
if (!requested.length || requested.includes('commit-message')) {
	const from = join(root, 'port/extensions/commit-message'), to = join(target, 'commit-message');
	rmSync(to, { recursive: true, force: true });
	const { run: bundle } = await import(pathToFileURL(join(source, 'esbuild-extension-common.mts')).href);
	await bundle({ platform: 'node', entryPoints: { extension: join(from, 'extension.ts') }, srcDir: from, outdir: join(to, 'dist'), additionalOptions: { sourcemap: false } }, []);
	for (const file of ['package.json', 'package.nls.json', 'package.nls.es.json']) {
		cpSync(join(from, file), join(to, file));
	}
}

// El servidor de TypeScript; la extension lo busca en `../node_modules/typescript`.
const typescript = join(target, 'node_modules/typescript');
rmSync(typescript, { recursive: true, force: true });
for (const path of ['lib', 'package.json', 'LICENSE.txt', 'ThirdPartyNoticeText.txt']) {
	cpSync(join(source, 'node_modules/typescript', path), join(typescript, path), { recursive: true, dereference: true });
}

// Con Bun, el tope de memoria del servidor de TypeScript lo pone `memory-limit.cjs`. `--require` vale tambien para Node.
const typescriptClient = join(target, 'typescript-language-features/dist');
if (existsSync(typescriptClient)) {
	const file = join(typescriptClient, 'extension.js');
	const code = readFileSync(file, 'utf8');
	const limited = code.replace(/(\w+\.push\(`--max-old-space-size=\$\{\w+\.maxTsServerMemory\}`)\)/, '$1,"--require",require("path").join(__dirname,"memory-limit.cjs"))');
	if (limited === code && !code.includes('memory-limit.cjs')) {
		throw new Error('typescript-language-features: no se encontro el limite de memoria');
	}
	// Al llegar al tope, Bun lo dice con otras palabras que V8. Sin esto se reinicia sin explicar por que.
	const recognized = limited.replace(/(\w+)\.stderr\?\.includes\((['"])JavaScript heap out of memory\2\)/, '/JavaScript heap out of memory|Bun has run out of memory/.test($1.stderr??"")');
	if (recognized === limited && !code.includes('Bun has run out of memory')) {
		throw new Error('typescript-language-features: no se encontro el aviso de falta de memoria');
	}
	writeFileSync(file, recognized);
	cpSync(join(import.meta.dirname, 'memory-limit.cjs'), join(typescriptClient, 'memory-limit.cjs'));
}

// Los textos de las extensiones integradas, con nuestro nombre.
for (const name of readdirSync(target)) {
	const file = join(target, name, 'package.nls.json');
	if (existsSync(file)) {
		writeFileSync(file, readFileSync(file, 'utf8').replace(VSCODE_NAME, 'Obsidium'));
	}
}

console.table(results.sort((a, b) => a.extension.localeCompare(b.extension)));
errors.forEach(error => console.error(error.message));
process.exit(errors.length ? 1 : 0);
