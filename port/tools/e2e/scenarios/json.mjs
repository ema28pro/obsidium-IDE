// El servidor de JSON es el propio programa en Rust: tiene que arrancar y contestar a la extension.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq, installTestExtension } from '../harness.mjs';

const ASK = `const v = require('vscode'), fs = require('node:fs'), path = require('node:path');
exports.activate = () => (async () => {
  const r = {}, root = v.workspace.workspaceFolders[0].uri;
  try {
    const doc = await v.workspace.openTextDocument(v.Uri.joinPath(root, 'datos.json'));
    await v.window.showTextDocument(doc);
    for (let i = 0; i < 100 && !v.languages.getDiagnostics(doc.uri).length; i++) await new Promise(f => setTimeout(f, 200));
    r.problems = v.languages.getDiagnostics(doc.uri).map(d => d.message);
    const run = (name, ...args) => v.commands.executeCommand('vscode.execute' + name, doc.uri, ...args);
    r.completions = (await run('CompletionItemProvider', new v.Position(2, 2))).items.map(i => i.label.label ?? i.label);
    r.hover = (await run('HoverProvider', new v.Position(1, 4))).flatMap(h => h.contents.map(c => c.value));
    r.symbols = (await run('DocumentSymbolProvider')).map(s => s.name);
    r.edits = (await run('FormatDocumentProvider', { tabSize: 4, insertSpaces: true })).length;
  } catch (e) { r.error = String(e && e.stack); }
  fs.writeFileSync(path.join(root.fsPath, 'r.tmp'), JSON.stringify(r));
  fs.renameSync(path.join(root.fsPath, 'r.tmp'), path.join(root.fsPath, 'respuesta.txt'));
})();
`;

export const jsonLanguage = {
  id: 'json-language',
  lesson: 'El servidor de JSON paso de TypeScript a Rust',
  title: 'JSON marca errores, sugiere, explica y da formato con el servidor en Rust',
  async run(ctx) {
    const write = (name, text) => fs.writeFileSync(path.join(ctx.wsDir, name), text);
    write('esquema.json', JSON.stringify({ type: 'object', properties: { edad: { type: 'number', description: 'Los años' }, nombre: { type: 'string' } } }));
    write('datos.json', '{ "$schema": "./esquema.json",\n  "edad": "x",\n  \n  "otro": 1 }');
    installTestExtension(ctx, 'pregunta', ASK);
    await ctx.launch({ trust: true });
    const file = path.join(ctx.wsDir, 'respuesta.txt');
    const answered = await ctx.until(() => fs.existsSync(file), 45000, 250);
    const servers = process.platform === 'win32' ? execFileSync('powershell.exe', ['-NoProfile', '-Command',
      "Get-CimInstance Win32_Process | Where-Object CommandLine -match 'json-language-server|jsonServerMain' | Where-Object Name -ne 'powershell.exe' | ForEach-Object { $_.Name + ' ' + [math]::Round((Get-Process -Id $_.ProcessId).PrivateMemorySize64 / 1MB, 1) + ' MB' }"], { encoding: 'utf8' }).trim() : '';
    ctx.note(`servidor: ${servers}`);
    assert(answered, 'La extension de prueba no contesto');
    const r = JSON.parse(fs.readFileSync(file, 'utf8'));
    ctx.note(JSON.stringify(r));
    assertEq(r.error, undefined, 'error de la extension de prueba');
    assert(r.problems.some(text => /Incorrect type/.test(text)), 'No marca el tipo equivocado');
    assert(r.completions.includes('nombre'), 'No sugiere las propiedades del esquema');
    assert(r.hover.some(text => text.includes('Los años')), 'No explica la propiedad');
    assertEq(r.symbols.join(','), '$schema,edad,otro', 'esquema del documento');
    assert(r.edits > 0, 'No da formato');
    assert(/^workbench-server/.test(servers), 'El servidor no es el de Obsidium');
  },
};
