// Revisa los tipos de port/workbench contra el codigo de VS Code. esbuild los quita sin mirarlos: si VS Code cambia una
// interfaz que `noChat` u otro modulo imita, sin esto se rompe al usarlo y no al empaquetar.
import { globSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const src = join(resolve(process.env.VSCODE_SRC ?? join(repo, '../vscode')), 'src');
const ts = createRequire(join(src, 'tsconfig.json'))('typescript');

// Las opciones de VS Code, para que sus propios archivos se lean como alli.
const config = ts.getParsedCommandLineOfConfigFile(join(src, 'tsconfig.json'), { noEmit: true }, { ...ts.sys, onUnRecoverableConfigFileDiagnostic: fail });
const own = globSync('port/workbench/**/*.ts', { cwd: repo }).map(file => join(repo, file).replaceAll('\\', '/'));
const program = ts.createProgram([...own, ...config.fileNames.filter(file => file.endsWith('.d.ts'))], {
	...config.options,
	rootDir: undefined,
	outDir: undefined,
	// Los modulos propios se importan entre ellos sin extension, como los resuelve esbuild.
	module: ts.ModuleKind.ESNext,
	moduleResolution: ts.ModuleResolutionKind.Bundler,
	paths: { ...config.options.paths, 'vs/*': [`${src.replaceAll('\\', '/')}/vs/*`] },
});

const found = [...program.getOptionsDiagnostics(), ...own.flatMap(file => {
	const source = program.getSourceFile(file);
	return [...program.getSyntacticDiagnostics(source), ...program.getSemanticDiagnostics(source)];
})];

const errors = found.map(({ file, start, messageText, code }) => {
	const at = file && file.getLineAndCharacterOfPosition(start);
	return { file: file && relative(repo, file.fileName).replaceAll('\\', '/'), line: at && at.line + 1, text: `TS${code}: ${ts.flattenDiagnosticMessageText(messageText, '\n')}` };
});
const describe = ({ file, line, text }) => `${file ?? 'opciones'}:${line ?? 0} ${text}`;
for (const error of errors) {
	console.log(describe(error));
}
if (process.env.GITHUB_ACTIONS) {
	// GitHub solo muestra 10 avisos por paso: el ultimo lleva los que no caben.
	const escape = text => text.replaceAll('%', '%25').replaceAll('\r', '').replaceAll('\n', '%0A');
	for (const { file, line, text } of errors.slice(0, 9)) {
		console.log(`::error ${file ? `file=${file},line=${line}` : ''}::${escape(text)}`);
	}
	if (errors.length > 9) {
		console.log(`::error title=Y ${errors.length - 9} mas::${escape(errors.slice(9).map(describe).join('\n'))}`);
	}
}
console.log(`${own.length} archivos revisados, ${errors.length} errores`);
process.exitCode = errors.length ? 1 : 0;

function fail(diagnostic) {
	throw new Error(ts.flattenDiagnosticMessageText(diagnostic.messageText, '\n'));
}
