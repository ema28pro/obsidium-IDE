// TypeScript 7 viene incluido y activado; el 6 vuelve al desactivarlo o si una extension necesita sus complementos.
import { execFileSync, execSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq, installTestExtension } from '../harness.mjs';
import { install } from './real-extensions.mjs';

// Usa el servidor activo cada vez que aparece un archivo `pide-N`, y contesta en `respuesta-N`.
const SPY = `const v = require('vscode'), fs = require('node:fs'), path = require('node:path');
exports.activate = () => (async () => {
  const root = v.workspace.workspaceFolders[0].uri, at = name => v.Uri.joinPath(root, name);
  const until = async get => { for (let i = 0; i < 160; i++) { const r = await get(); if (r) return r; await new Promise(f => setTimeout(f, 250)); } };
  const code = d => d.code?.value ?? d.code;
  for (let n = 1; ; n++) {
    await until(() => fs.existsSync(path.join(root.fsPath, 'pide-' + n))) || n--;
    const r = {}, run = (name, uri, ...args) => v.commands.executeCommand('vscode.execute' + name, uri, ...args);
    try {
      const uri = at('a.ts');
      // El 6 solo marca los errores de lo que esta a la vista.
      await v.window.showTextDocument(uri);
      r.errores = await until(() => { const d = v.languages.getDiagnostics(uri).filter(d => d.severity === 0).map(code); return d.length && d; });
      r.completa = !!await until(async () => (await run('CompletionItemProvider', uri, new v.Position(3, 8))).items.some(i => (i.label.label ?? i.label) === 'nombre'));
      r.definicion = (await run('DefinitionProvider', uri, new v.Position(1, 18))).map(x => path.basename((x.targetUri ?? x.uri).path));
      await v.workspace.openTextDocument(at('b.ts'));
      r.renombra = (await run('DocumentRenameProvider', at('b.ts'), new v.Position(0, 18), 'otra')).entries().map(([u]) => path.basename(u.path)).sort();
      r.imports = (await v.commands.executeCommand('vscode.executeCodeActionProvider', uri, new v.Range(0, 0, 4, 0), 'source.organizeImports')).length > 0;
      r.tareas = (await v.tasks.fetchTasks({ type: 'typescript' })).map(t => t.name).sort();
    } catch (e) { r.fallo = String(e && e.stack); }
    fs.writeFileSync(path.join(root.fsPath, 'r.tmp'), JSON.stringify(r));
    fs.renameSync(path.join(root.fsPath, 'r.tmp'), path.join(root.fsPath, 'respuesta-' + n));
  }
})();
`;

/** Los servidores de TypeScript en marcha: `7` el nativo, `6` el de siempre, con su memoria en MB. */
function servers() {
  const lines = execFileSync('powershell.exe', ['-NoProfile', '-Command',
    "Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'typescript-win32-x64.*--lsp|tsserver\\.js' -and $_.Name -ne 'powershell.exe' } | ForEach-Object { $(if ($_.Name -eq 'tsc.exe') { 7 } else { 6 }).ToString() + ' ' + [math]::Round((Get-Process -Id $_.ProcessId).PrivateMemorySize64 / 1MB) }"], { encoding: 'utf8' });
  return lines.split(/\r?\n/).filter(Boolean).map(line => line.split(' ').map(Number)).map(([version, mb]) => ({ version, mb }));
}
const versions = () => [...new Set(servers().map(server => server.version))].join();
const write = (ctx, files) => {
  for (const [name, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(ctx.wsDir, name)), { recursive: true });
    fs.writeFileSync(path.join(ctx.wsDir, name), text);
  }
};

export const typescript7 = {
  id: 'typescript-7', timeoutMs: 170_000,
  lesson: 'Dos servidores de TypeScript a la vez duplican los errores y la memoria',
  title: 'TypeScript 7 viene activado, no pierde funciones y se cambia por el 6 y al reves sin recargar',
  async run(ctx) {
    write(ctx, {
      'tsconfig.json': '{"compilerOptions":{"strict":true,"module":"esnext","moduleResolution":"bundler","jsx":"preserve"}}',
      'b.ts': 'export function saluda(p: { nombre: string }) { return p; }\nexport const sobra = 1;\n',
      'a.ts': "import { sobra, saluda } from './b';\nconst persona = saluda({ nombre: 'Ana' });\nconst x: number = 'hola';\npersona.nombre;\n",
      'c.tsx': 'export const caja = () => \n',
    });
    installTestExtension(ctx, 'espia', SPY);
    await ctx.launch({ trust: true });
    await ctx.openInExplorer('a.ts');
    let turn = 0;
    const check = async version => {
      assert(await ctx.until(() => versions() === version, 30000, 700), `Se esperaba solo TypeScript ${version}: ${JSON.stringify(servers())}`);
      const file = path.join(ctx.wsDir, `respuesta-${++turn}`);
      write(ctx, { [`pide-${turn}`]: '' });
      assert(await ctx.until(() => fs.existsSync(file), 45000, 250), `TypeScript ${version} no contesto`);
      const r = JSON.parse(fs.readFileSync(file, 'utf8'));
      ctx.note(`TypeScript ${version}: ${JSON.stringify(servers())} ${JSON.stringify(r)}`);
      assertEq(r.fallo, undefined, `fallo con ${version}`);
      assertEq(r.errores?.join(), '2322', `errores con ${version}`);
      assert(r.completa, `No completa con ${version}`);
      assertEq(r.definicion.join(), 'b.ts', `definicion con ${version}`);
      assertEq(r.renombra.join(), 'a.ts,b.ts', `renombrar con ${version}`);
      assert(r.imports, `No ordena los imports con ${version}`);
      assertEq(r.tareas.join(), 'build - tsconfig.json,watch - tsconfig.json', `tareas con ${version}`);
    };
    const closesTag = async version => {
      await ctx.openInExplorer('c.tsx');
      await ctx.click(`[...document.querySelectorAll('.editor-instance .view-line')].find(l => /caja/.test(l.textContent))`, 8000);
      await ctx.key('End', 'End', 35);
      await ctx.typeText('<p>');
      assert(await ctx.until(`[...document.querySelectorAll('.editor-instance .view-line')].some(l => l.textContent.includes('<p></p>'))`, 8000), `No cierra la etiqueta con ${version}`);
    };
    await check('7');
    await closesTag('7');
    await ctx.runCommand('TypeScript: Stop Using TypeScript 7', 'Stop Using TypeScript 7');
    await check('6');
    await ctx.runCommand('TypeScript: Use TypeScript 7', 'Use TypeScript 7');
    await check('7');
  },
};

// Escribe los errores de un archivo cada vez que cambian.
const watchErrors = file => `const v = require('vscode'), fs = require('node:fs'), path = require('node:path');
exports.activate = async () => {
  const root = v.workspace.workspaceFolders[0].uri, open = ${JSON.stringify(file)};
  const save = () => fs.writeFileSync(path.join(root.fsPath, 'errores.json'), JSON.stringify(Object.fromEntries(v.languages.getDiagnostics().map(([uri, list]) => [path.basename(uri.path), list.map(d => (d.code?.value ?? d.code) + ': ' + d.message.split('\\n')[0])]))));
  v.languages.onDidChangeDiagnostics(save);
  await v.window.showTextDocument(v.Uri.joinPath(root, 'src/otro.ts'), { preview: false });
  await v.window.showTextDocument(v.Uri.joinPath(root, open), { preview: false });
};
`;

function framework({ id, extension, packages, files, open, expected }) {
  return {
    id: `typescript-${id}`, timeoutMs: 200_000,
    lesson: 'TypeScript 7 no admite los complementos del 6', title: `${extension}: errores en su archivo y en uno de TypeScript`,
    async run(ctx) {
      write(ctx, { 'package.json': '{"name":"prueba","private":true}', 'src/otro.ts': "export const y: number = 'hola';\n", ...files });
      execSync(`npm install --no-audit --no-fund --ignore-scripts ${packages}`, { cwd: ctx.wsDir, stdio: 'ignore' });
      await install(ctx, extension);
      installTestExtension(ctx, 'errores', watchErrors(open));
      await ctx.launch({ trust: true });
      let seen = {};
      const read = () => { try { seen = JSON.parse(fs.readFileSync(path.join(ctx.wsDir, 'errores.json'), 'utf8')); } catch { /* aun no existe */ } return seen; };
      const all = await ctx.until(() => expected.test((read()[path.basename(open)] ?? []).join('\n')) && /2322/.test((seen['otro.ts'] ?? []).join()), 90000, 500);
      ctx.note(`servidores: ${JSON.stringify(servers())}; errores: ${JSON.stringify(seen)}`);
      assert(all, `Faltan errores: ${JSON.stringify(seen)}`);
      assertEq(seen['otro.ts'].filter(text => text.startsWith('2322')).length, 1, 'errores repetidos');
    },
  };
}
const strict = '{"compilerOptions":{"strict":true,"target":"es2022","module":"esnext","moduleResolution":"bundler","experimentalDecorators":true,"skipLibCheck":true},"include":["src"]';

export const frameworks = [
  framework({
    id: 'vue', extension: 'Vue.volar', packages: 'vue typescript@6', open: 'src/App.vue', expected: /noExiste/,
    files: { 'tsconfig.json': `${strict}}`, 'src/App.vue': '<script setup lang="ts">\nconst nombre = "Ana";\n</script>\n\n<template>\n  <p>{{ nombre.noExiste }}</p>\n</template>\n' },
  }),
  framework({
    id: 'svelte', extension: 'svelte.svelte-vscode', packages: 'svelte typescript@6', open: 'src/App.svelte', expected: /noExiste/,
    files: { 'tsconfig.json': `${strict}}`, 'src/App.svelte': '<script lang="ts">\n  const nombre = "Ana";\n</script>\n\n<p>{nombre.noExiste}</p>\n' },
  }),
  framework({
    id: 'angular', extension: 'Angular.ng-template', packages: '@angular/core @angular/compiler @angular/compiler-cli @angular/language-service rxjs', open: 'src/app.component.html', expected: /noExiste/,
    files: {
      'tsconfig.json': `${strict},"angularCompilerOptions":{"strictTemplates":true}}`, 'angular.json': '{"version":1,"projects":{}}',
      'src/app.component.ts': "import { Component } from '@angular/core';\n@Component({ selector: 'app-root', templateUrl: './app.component.html' })\nexport class AppComponent { nombre = 'Ana'; }\n",
      'src/app.component.html': '<p>{{ nombre.noExiste }}</p>\n',
    },
  }),
];
