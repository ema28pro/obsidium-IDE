// Las extensiones de JSON no deben activarse solas por haber un package.json en la carpeta.
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq } from '../harness.mjs';

// Extension de prueba: espera al arranque, lista las tareas de npm y apunta si la de JSON esta activa.
const ESPIA = `const v = require('vscode'), fs = require('node:fs'), path = require('node:path');
exports.activate = () => setTimeout(async () => {
  const r = {}, raiz = v.workspace.workspaceFolders[0].uri;
  const json = () => v.extensions.getExtension('vscode.json-language-features').isActive;
  const tareas = async () => (await v.tasks.fetchTasks({ type: 'npm' })).map(t => t.name).sort().join(',');
  const paso = t => fs.writeFileSync(path.join(raiz.fsPath, 'paso.txt'), t);
  try {
    paso('listar tareas');
    r.tareas = await tareas();
    paso('contar documentos');
    r.documentos = v.workspace.textDocuments.filter(d => d.languageId === 'json').length;
    await new Promise(f => setTimeout(f, 3000));
    r.sinAbrir = json();
    paso('abrir package.json');
    const doc = await v.workspace.openTextDocument(v.Uri.joinPath(raiz, 'package.json'));
    paso('editarlo');
    const cambio = new v.WorkspaceEdit();
    cambio.replace(doc.uri, new v.Range(0, 0, 99, 0), JSON.stringify({ name: 'x', scripts: { hola: 'echo 1', nueva: 'echo 2' } }));
    await v.workspace.applyEdit(cambio);
    paso('refrescar npm');
    await v.commands.executeCommand('npm.refresh');
    paso('listar tareas sin guardar');
    r.sinGuardar = await tareas();
    paso('esperar a JSON');
    for (let i = 0; i < 40 && !json(); i++) await new Promise(f => setTimeout(f, 250));
    r.alAbrir = json();
  } catch (e) { r.error = String(e && e.stack); }
  fs.writeFileSync(path.join(raiz.fsPath, 'espia.tmp'), JSON.stringify(r));
  fs.renameSync(path.join(raiz.fsPath, 'espia.tmp'), path.join(raiz.fsPath, 'espia.txt'));
}, 10000);
`;

export const builtinActivation = {
  id: 'builtin-activation',
  lesson: 'npm abria package.json como documento y despertaba las extensiones de JSON y su proceso',
  title: 'Con un package.json sin abrir, npm lista sus tareas y JSON sigue sin activarse hasta abrir uno',
  async run(ctx) {
    fs.writeFileSync(path.join(ctx.wsDir, 'package.json'), JSON.stringify({ name: 'x', scripts: { hola: 'echo 1' } }, null, 2));
    const dir = path.join(ctx.dataDir, 'extensions', 'obsidium-e2e.espia-0.0.1');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({
      name: 'espia', publisher: 'obsidium-e2e', version: '0.0.1', engines: { vscode: '*' },
      main: './extension.js', extensionKind: ['workspace'], activationEvents: ['onStartupFinished'],
      capabilities: { untrustedWorkspaces: { supported: true } },
    }));
    fs.writeFileSync(path.join(dir, 'extension.js'), ESPIA);

    await ctx.launch({ trust: true });
    const salida = path.join(ctx.wsDir, 'espia.txt');
    const paso = path.join(ctx.wsDir, 'paso.txt');
    assert(await ctx.until(() => fs.existsSync(salida), 40000, 250), `La extension de prueba no termino; paso: ${fs.existsSync(paso) ? fs.readFileSync(paso, 'utf8') : 'no arranco'}`);
    const r = JSON.parse(fs.readFileSync(salida, 'utf8'));
    ctx.note(JSON.stringify(r));
    assertEq(r.error, undefined, 'error de la extension de prueba');
    assertEq(r.tareas, 'hola,install', 'tareas de npm');
    assertEq(r.documentos, 0, 'documentos JSON abiertos sin que nadie los pida');
    assertEq(r.sinAbrir, false, 'JSON activo sin abrir ninguno');
    assertEq(r.sinGuardar, 'hola,install,nueva', 'tareas con package.json sin guardar');
    assertEq(r.alAbrir, true, 'JSON activo tras abrir uno');
  },
};
