// Construye la extension de pruebas en .parity/ext y prepara los workspaces.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

export const VSCODE_CLONE = 'C:/dev/rscode-study/vscode';
export const SRC_EXT = path.join(VSCODE_CLONE, 'extensions/vscode-api-tests');
const SRC_TESTS = path.join(SRC_EXT, 'src/singlefolder-tests');

const posix = (p) => p.replaceAll('\\', '/');

function loadEsbuild() {
  const req = createRequire(import.meta.url);
  for (const id of ['esbuild', path.join(VSCODE_CLONE, 'node_modules/esbuild'), path.join(VSCODE_CLONE, 'extensions/node_modules/esbuild')]) {
    try { return req(id); } catch {}
  }
  throw new Error('No se encontro esbuild en node_modules');
}

// Fuente del runner Mocha que se empaqueta como index.js. Las pruebas van en el mismo paquete:
// comparten utils.ts, que registra un sistema de archivos una sola vez.
const runnerSource = (testFiles) => `
const TESTS = {
${testFiles.map((f) => `  ${JSON.stringify(f)}: () => require(${JSON.stringify(posix(path.join(SRC_TESTS, f)))}),`).join('\n')}
};
const fs = require('fs');
const path = require('path');
const tty = require('tty');
if (!tty.getWindowSize) tty.getWindowSize = () => [80, 75];
const Mocha = require('mocha');

class SilentReporter {
  constructor(runner) {
    this.runner = runner;
  }
}

exports.run = function run() {
  return new Promise((resolve, reject) => {
    try {
      const extDir = path.resolve(__dirname, '../..');
      const cfg = JSON.parse(fs.readFileSync(path.join(extDir, 'out-path.json'), 'utf8'));
      const outPath = typeof cfg === 'string' ? cfg : cfg.outPath;
      const donePath = outPath + '.done';
      fs.mkdirSync(path.dirname(outPath), { recursive: true });
      fs.writeFileSync(outPath, '');

      const writeLine = (obj) => {
        fs.appendFileSync(outPath, JSON.stringify(obj) + '\\n');
      };

      const mocha = new Mocha({
        ui: 'tdd',
        timeout: 15000,
        color: false,
        reporter: SilentReporter,
      });

      // Lo mismo que hace mocha.addFile, pero con modulos ya empaquetados.
      for (const [file, load] of Object.entries(TESTS)) {
        mocha.suite.emit('pre-require', globalThis, file, mocha);
        mocha.suite.emit('require', load(), file, mocha);
        mocha.suite.emit('post-require', globalThis, file, mocha);
      }

      const runner = mocha.run((failures) => {
        try { fs.writeFileSync(donePath, JSON.stringify({ failures, total: runner.total })); } catch {}
        resolve();
      });

      const fileOf = (t) => path.basename(t.file || 'unknown');
      runner.on('pass', (t) => {
        writeLine({ file: fileOf(t), title: t.fullTitle(), state: 'passed', ms: t.duration || 0, error: null });
      });
      runner.on('fail', (t, err) => {
        const msg = err ? (err.message || String(err)) : 'Unknown error';
        writeLine({ file: fileOf(t), title: t.fullTitle(), state: 'failed', ms: t.duration || 0, error: msg });
      });
      runner.on('pending', (t) => {
        writeLine({ file: fileOf(t), title: t.fullTitle(), state: 'pending', ms: 0, error: null });
      });
    } catch (err) {
      reject(err);
    }
  });
};
`;

// Microsoft salta en modo web las pruebas de funciones de escritorio. Obsidium es de escritorio
// aunque su interfaz sea la web, asi que tambien debe pasarlas.
const runDesktopTests = {
  name: 'pruebas-de-escritorio',
  setup(build) {
    build.onLoad({ filter: /singlefolder-tests[\\/].*\.test\.ts$/ }, ({ path: file }) => {
      let contents = fs.readFileSync(file, 'utf8');
      if (!file.endsWith('env.test.ts')) {
        contents = contents
          .replace(/\b(vscode\.)?env\.uiKind === (vscode\.)?UIKind\.Web\b/g, 'false')
          .replace(/\b(vscode\.)?env\.uiKind !== (vscode\.)?UIKind\.Desktop\b/g, 'false');
      }
      return { loader: 'ts', contents };
    });
  },
};

export function listTestFiles(onlyPrefixes) {
  const all = fs.readdirSync(SRC_TESTS).filter((f) => f.endsWith('.test.ts')).sort();
  if (!onlyPrefixes || onlyPrefixes.length === 0) return all;
  return all.filter((f) => onlyPrefixes.some((p) => f.toLowerCase().startsWith(p.toLowerCase())));
}

export async function buildSuite(extDir, onlyPrefixes) {
  const esbuild = loadEsbuild();
  const testFiles = listTestFiles(onlyPrefixes);
  if (testFiles.length === 0) {
    throw new Error(`Ningun archivo de prueba coincide con: ${onlyPrefixes.join(',')}`);
  }

  fs.rmSync(extDir, { recursive: true, force: true });
  const outDir = path.join(extDir, 'out');
  const testsOutDir = path.join(outDir, 'singlefolder-tests');
  fs.mkdirSync(testsOutDir, { recursive: true });

  const nodePaths = [
    path.join(SRC_EXT, 'node_modules'),
    path.join(VSCODE_CLONE, 'node_modules'),
  ];

  // Compila extension.ts.
  const entryPoints = {
    extension: path.join(SRC_EXT, 'src/extension.ts'),
  };

  await esbuild.build({
    entryPoints,
    outdir: outDir,
    bundle: true,
    platform: 'node',
    format: 'cjs',
    external: ['vscode'],
    nodePaths,
    logLevel: 'warning',
  });

  // Empaqueta el runner, las pruebas y Mocha, que sale del clon.
  await esbuild.build({
    stdin: {
      contents: runnerSource(testFiles),
      resolveDir: VSCODE_CLONE,
      loader: 'js',
    },
    outfile: path.join(testsOutDir, 'index.js'),
    bundle: true,
    platform: 'node',
    format: 'cjs',
    external: ['vscode'],
    plugins: [runDesktopTests],
    nodePaths,
    logLevel: 'warning',
  });

  // Copia package.json con main ajustado y media si existe.
  const pkg = JSON.parse(fs.readFileSync(path.join(SRC_EXT, 'package.json'), 'utf8'));
  pkg.main = './out/extension.js';
  fs.writeFileSync(path.join(extDir, 'package.json'), JSON.stringify(pkg, null, 2));

  const mediaSrc = path.join(SRC_EXT, 'media');
  if (fs.existsSync(mediaSrc)) {
    fs.cpSync(mediaSrc, path.join(extDir, 'media'), { recursive: true });
  }

  return testFiles;
}

export function prepareWorkspace(destDir) {
  fs.rmSync(destDir, { recursive: true, force: true });
  fs.cpSync(path.join(SRC_EXT, 'testWorkspace'), destDir, { recursive: true });
}
