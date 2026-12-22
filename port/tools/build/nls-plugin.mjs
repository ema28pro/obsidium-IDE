// Textos traducibles, como build/next/nls-plugin.ts de VS Code: `localize('clave', 'texto')` pasa a `localize(<indice>, 'texto')`.
// A diferencia de VS Code el texto en ingles se queda en la llamada: sin paquete de idioma el bundle es el de siempre
// (`lookupMessage` usa ese texto) y el servidor solo manda la tabla cuando hay otro idioma.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join, relative } from 'node:path';

const NLS_IMPORT = /from\s+['"][^'"]*\/nls(?:\.js)?['"]/;
const UNSAFE_KEY = /[^\x20-\x7e]|[%"'`\\]/;
const PLACEHOLDER = /["'`]%%NLS:([^%]+)%%["'`]/g;

const loadTypescript = (repo, src) => {
	for (const base of [join(src, 'package.json'), join(repo, 'package.json'), join(src, 'extensions/package.json')]) {
		try {
			if (existsSync(base)) {
				return createRequire(base)('typescript');
			}
		} catch {}
	}
	throw new Error('No se encontro typescript en VSCODE_SRC: hace falta para extraer los textos traducibles');
};

export function createNls({ repo, src }) {
	const ts = loadTypescript(repo, src);
	const srcDir = join(src, 'src').replaceAll('\\', '/');
	const entries = new Map();

	const literal = node => {
		if (ts.isStringLiteralLike(node)) {
			return node.text;
		}
		if (ts.isParenthesizedExpression(node)) {
			return literal(node.expression);
		}
		if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken) {
			const left = literal(node.left);
			const right = literal(node.right);
			return left === undefined || right === undefined ? undefined : left + right;
		}
	};
	const keyOf = node => {
		if (!ts.isObjectLiteralExpression(node)) {
			return literal(node);
		}
		for (const property of node.properties) {
			if (ts.isPropertyAssignment(property) && (ts.isIdentifier(property.name) || ts.isStringLiteralLike(property.name)) && property.name.text === 'key') {
				return literal(property.initializer);
			}
		}
	};

	// Devuelve el codigo con las claves cambiadas por marcadores, o `undefined` si no hay nada que traducir.
	const transform = (path, text) => {
		const file = path.replaceAll('\\', '/');
		if (!file.startsWith(srcDir + '/') || !file.endsWith('.ts') || file.endsWith('.d.ts') || !text.includes('localize') || !NLS_IMPORT.test(text)) {
			return undefined;
		}
		const moduleId = relative(srcDir, file).replaceAll('\\', '/').replace(/\.ts$/, '');
		const source = ts.createSourceFile('file.ts', text, ts.ScriptTarget.ES2022, false, ts.ScriptKind.TS);
		const named = new Map();
		const namespaces = new Set();
		for (const statement of source.statements) {
			if (!ts.isImportDeclaration(statement) || !ts.isStringLiteral(statement.moduleSpecifier) || !/(^|\/)nls(\.js)?$/.test(statement.moduleSpecifier.text)) {
				continue;
			}
			const bindings = statement.importClause?.namedBindings;
			if (bindings && ts.isNamespaceImport(bindings)) {
				namespaces.add(bindings.name.text);
			} else if (bindings) {
				for (const element of bindings.elements) {
					const original = (element.propertyName ?? element.name).text;
					if (original === 'localize' || original === 'localize2') {
						named.set(element.name.text, original);
					}
				}
			}
		}
		const isLocalize = callee => {
			if (ts.isIdentifier(callee)) {
				return named.has(callee.text);
			}
			return ts.isPropertyAccessExpression(callee) && ts.isIdentifier(callee.expression) && namespaces.has(callee.expression.text) && /^localize2?$/.test(callee.name.text);
		};

		const edits = [];
		const visit = node => {
			if (ts.isCallExpression(node) && node.arguments.length > 1 && isLocalize(node.expression)) {
				const key = keyOf(node.arguments[0]);
				const message = literal(node.arguments[1]);
				if (typeof key === 'string' && typeof message === 'string' && !UNSAFE_KEY.test(key)) {
					const placeholder = `%%NLS:${moduleId}#${key}%%`;
					entries.set(placeholder, { moduleId, key, message });
					edits.push({ start: node.arguments[0].getStart(source), end: node.arguments[0].getEnd(), text: JSON.stringify(placeholder) });
				}
			}
			ts.forEachChild(node, visit);
		};
		visit(source);
		if (edits.length === 0) {
			return undefined;
		}
		let result = text;
		for (const edit of edits.sort((a, b) => b.start - a.start)) {
			result = result.slice(0, edit.start) + edit.text + result.slice(edit.end);
		}
		return result;
	};

	// Un `onLoad` que ya devuelve codigo propio (parches) tambien pasa por aqui.
	const patched = (path, result) => {
		if (!result || typeof result.contents !== 'string' || (result.loader ?? 'ts') !== 'ts') {
			return result;
		}
		const contents = transform(path, result.contents);
		return contents === undefined ? result : { ...result, contents };
	};
	const wrap = plugin => ({
		...plugin,
		setup: build => plugin.setup({
			...build,
			onLoad: (options, callback) => build.onLoad(options, args => {
				const result = callback(args);
				return typeof result?.then === 'function' ? result.then(done => patched(args.path, done)) : patched(args.path, result);
			}),
		}),
	});
	// Va el ultimo: solo los archivos que ningun parche ha cargado.
	const plugin = {
		name: 'obsidium-nls',
		setup(build) {
			build.onLoad({ filter: /\.ts$/ }, args => {
				if (!args.path.endsWith('.d.ts')) {
					const contents = transform(args.path, readFileSync(args.path, 'utf8'));
					return contents === undefined ? undefined : { contents, loader: 'ts' };
				}
			});
		},
	};

	// Reemplaza los marcadores por el indice en la tabla ordenada y escribe nls.keys.json / nls.messages.json en `out`.
	const finalize = (out, files) => {
		const sorted = [...entries.values()].sort((a, b) => (a.moduleId === b.moduleId ? (a.key < b.key ? -1 : a.key > b.key ? 1 : 0) : a.moduleId < b.moduleId ? -1 : 1));
		const indexes = new Map(sorted.map((entry, index) => [`%%NLS:${entry.moduleId}#${entry.key}%%`, index]));
		const keys = [];
		for (const { moduleId, key } of sorted) {
			if (keys.at(-1)?.[0] !== moduleId) {
				keys.push([moduleId, []]);
			}
			keys.at(-1)[1].push(key);
		}
		let replaced = 0;
		let delta = 0;
		for (const file of files) {
			const before = readFileSync(file, 'utf8');
			const after = before.replace(PLACEHOLDER, (match, inner) => {
				const index = indexes.get(`%%NLS:${inner}%%`);
				replaced += index === undefined ? 0 : 1;
				return index === undefined ? match : String(index);
			});
			if (after !== before) {
				writeFileSync(file, after);
				delta += Buffer.byteLength(after) - Buffer.byteLength(before);
			}
		}
		const messages = JSON.stringify(sorted.map(entry => entry.message));
		writeFileSync(join(out, 'nls.keys.json'), JSON.stringify(keys));
		writeFileSync(join(out, 'nls.messages.json'), messages);
		console.log(`nls: ${sorted.length} textos en ${keys.length} modulos, ${replaced} llamadas indexadas, bundle ${(delta / 1024).toFixed(0)} KB, nls.messages.json ${(Buffer.byteLength(messages) / 1048576).toFixed(2)} MB (solo servidor)`);
	};

	return { wrap, plugin, finalize };
}
