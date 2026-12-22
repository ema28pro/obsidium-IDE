// Escenario de secretos: un secreto de extension debe sobrevivir a recarga y reinicio del servidor.
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq, fail } from '../harness.mjs';

function escribirExtensionPrueba(dataDir) {
  const extDir = path.join(dataDir, 'extensions', 'obsidium-e2e.secrets-test-0.0.1');
  fs.mkdirSync(extDir, { recursive: true });

  const manifest = {
    name: 'secrets-test',
    publisher: 'obsidium-e2e',
    version: '0.0.1',
    engines: { vscode: '*' },
    main: './extension.js',
    extensionKind: ['workspace'],
    activationEvents: ['onStartupFinished'],
    capabilities: {
      untrustedWorkspaces: { supported: true },
    },
  };
  fs.writeFileSync(path.join(extDir, 'package.json'), JSON.stringify(manifest, null, 2), 'utf8');

  const code = [
    "const vscode = require('vscode');",
    "const fs = require('node:fs');",
    "const path = require('node:path');",
    "const crypto = require('node:crypto');",
    '',
    'async function activate(context) {',
    '  const folder = vscode.workspace.workspaceFolders && vscode.workspace.workspaceFolders[0];',
    '  if (!folder) return;',
    '  const wsDir = folder.uri.fsPath;',
    '  const existentes = fs.readdirSync(wsDir).filter((f) => /^leido-\\d+\\.txt$/.test(f));',
    '  const n = existentes.length + 1;',
    "  const leido = await context.secrets.get('prueba');",
    "  fs.writeFileSync(path.join(wsDir, `leido-${n}.txt`), leido || 'vacio', 'utf8');",
    '  if (!leido) {',
    "    const valor = 'sec-' + crypto.randomBytes(16).toString('hex');",
    "    await context.secrets.store('prueba', valor);",
    "    fs.writeFileSync(path.join(wsDir, 'guardado.txt'), valor, 'utf8');",
    '  }',
    '}',
    '',
    'function deactivate() {}',
    'module.exports = { activate, deactivate };',
    '',
  ].join('\n');
  fs.writeFileSync(path.join(extDir, 'extension.js'), code, 'utf8');
}

function esperarArchivo(ctx, filePath, timeoutMs = 20000) {
  return ctx.until(() => {
    if (!fs.existsSync(filePath)) return false;
    const texto = fs.readFileSync(filePath, 'utf8').trim();
    return texto.length > 0 ? texto : false;
  }, timeoutMs, 150);
}

function buscarEnCarpeta(dir, agujaUtf8, agujaUtf16) {
  const encontrados = [];
  let revisados = 0;
  const recorrer = (actual) => {
    for (const ent of fs.readdirSync(actual, { withFileTypes: true })) {
      const full = path.join(actual, ent.name);
      if (ent.isDirectory()) {
        recorrer(full);
      } else if (ent.isFile()) {
        revisados++;
        const buf = fs.readFileSync(full);
        if (buf.includes(agujaUtf8) || buf.includes(agujaUtf16)) {
          encontrados.push(path.relative(dir, full));
        }
      }
    }
  };
  recorrer(dir);
  return { revisados, encontrados };
}

export const secretsPersist = {
  id: 'secrets-persist',
  lesson: 'Persistencia y cifrado de context.secrets',
  title: 'Un secreto guardado por una extension sobrevive a recarga y reinicio del servidor',
  async run(ctx) {
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({
        'git.openRepositoryInParentFolders': 'never',
      }, null, 2));
    }
    escribirExtensionPrueba(ctx.dataDir);

    // 1. Primer arranque: no hay secreto previo, la extension guarda uno nuevo.
    await ctx.launch({ trust: false });
    const leido1Path = path.join(ctx.wsDir, 'leido-1.txt');
    const guardadoPath = path.join(ctx.wsDir, 'guardado.txt');

    const leido1 = await esperarArchivo(ctx, leido1Path, 20000);
    assert(leido1, 'La extension no escribio leido-1.txt');
    assertEq(leido1, 'vacio', 'leido-1.txt');

    const guardado = await esperarArchivo(ctx, guardadoPath, 10000);
    assert(guardado && guardado.length >= 20, `guardado.txt vacio o invalido: ${JSON.stringify(guardado)}`);
    ctx.note(`paso 1: leido-1=${leido1}, guardado=${guardado.slice(0, 12)}...`);

    // LocalStorageSecretStorageProvider.set no espera a save(); aguardar a que cifre y persista.
    const cookies = await ctx.ev(`document.cookie`);
    assert(
      typeof cookies === 'string' && cookies.includes('vscode-secret-key-path='),
      'Falta la cookie vscode-secret-key-path del servidor',
    );
    const cifrado = await ctx.until(
      () => ctx.ev(`localStorage.getItem('secrets.provider')`),
      12000,
      150,
    );
    assert(
      typeof cifrado === 'string' && cifrado.length > 0,
      'secrets.provider no se guardo en localStorage (posible fallo del endpoint de clave)',
    );
    assert(
      !cifrado.includes(guardado) && /^[A-Za-z0-9+/]+=*$/.test(cifrado),
      'secrets.provider no esta cifrado en base64 (posible fallback a TransparentCrypto)',
    );
    const bytesCifrados = Buffer.from(cifrado, 'base64');
    assert(
      bytesCifrados.length >= 60,
      `secrets.provider no tiene formato AES-GCM esperado (${bytesCifrados.length} bytes)`,
    );

    // 2. Recargar pagina: el secreto debe recuperarse.
    await ctx.reload();
    const leido2 = await esperarArchivo(ctx, path.join(ctx.wsDir, 'leido-2.txt'), 20000);
    assert(leido2, 'La extension no escribio leido-2.txt tras recargar');
    assertEq(leido2, guardado, 'leido-2.txt tras recarga');
    ctx.note('paso 2: leido-2 coincide tras recarga');

    // 3. Reiniciar servidor con la misma carpeta de datos y el mismo puerto (mismo origen).
    const puerto = Number(new URL(ctx.baseUrl).port);
    assert(puerto > 0, `Puerto invalido en baseUrl: ${ctx.baseUrl}`);
    await ctx.stopServer();
    let nuevaUrl;
    try {
      nuevaUrl = await ctx.startServer(ctx.wsDir, { port: puerto });
    } catch {
      await ctx.sleep(600);
      nuevaUrl = await ctx.startServer(ctx.wsDir, { port: puerto });
    }
    assertEq(Number(new URL(nuevaUrl).port), puerto, 'puerto tras reiniciar servidor');

    await ctx.cdp('Page.navigate', { url: nuevaUrl });
    await ctx.sleep(1500);
    const listo = await ctx.until(async () => {
      try {
        return await ctx.ev(`!!document.querySelector('.monaco-workbench .part.statusbar')`, 3000);
      } catch {
        return false;
      }
    }, 20000, 250);
    assert(listo, 'El workbench no cargo tras reiniciar el servidor');

    const leido3 = await esperarArchivo(ctx, path.join(ctx.wsDir, 'leido-3.txt'), 20000);
    assert(leido3, 'La extension no escribio leido-3.txt tras reiniciar el servidor');
    assertEq(leido3, guardado, 'leido-3.txt tras reinicio de servidor');
    ctx.note(`paso 3: leido-3 coincide tras reiniciar servidor en puerto ${puerto}`);

    await ctx.snap('shot.png');

    // 4. El valor en claro no debe aparecer en ningun archivo bajo dataDir.
    await ctx.stopServer();
    const { revisados, encontrados } = buscarEnCarpeta(
      ctx.dataDir,
      Buffer.from(guardado, 'utf8'),
      Buffer.from(guardado, 'utf16le'),
    );
    assert(revisados > 0, 'No se encontro ningun archivo en dataDir para comprobar');
    if (encontrados.length > 0) {
      fail(`El secreto aparecio en claro en dataDir: ${encontrados.join(', ')}`);
    }
    ctx.note(`paso 4: ${revisados} archivos revisados en dataDir sin secreto en claro`);
  },
};
