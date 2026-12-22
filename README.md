# Obsidium

**Editor de código ligero estilo VSCode / Zed, escrito en Rust** — con extras para notas Markdown al estilo Obsidian.

La prioridad es el editor: abre cualquier carpeta de código y trabaja con tabs, búsqueda y resaltado de sintaxis. Las funciones de Obsidian son *opcionales* y se activan con los archivos `.md`.

- **Núcleo en Rust** (Tauri v2): indexado de carpetas, enlaces, backlinks, grafo, búsqueda con los motores de ripgrep y watcher de archivos.
- **UI web** en WebView2 (como la Obsidian moderna): CodeMirror 6 para editar.
- **Multi-crate**: `vault`, `search`, `editor-core`, `lsp-core`.

## Funciones actuales (MVP)

- ✅ Abrir cualquier carpeta (se recuerda entre sesiones) + "vault de notas" fijable con un clic
- ✅ **Editor Monaco** — el componente real de VSCode (MIT): minimap, multi-cursor, resaltado para decenas de lenguajes
- ✅ Tabs con **drag & drop** y **split view** (dos columnas) + breadcrumbs
- ✅ Menú contextual del árbol (renombrar / eliminar / nueva nota aquí)
- ✅ **Panel inferior** (Ctrl+J): Problemas / Output / **Terminal** (ConPTY + xterm.js)
- ✅ Paleta de comandos Ctrl+Shift+P · búsqueda Ctrl+Shift+F (ripgrep) · Ctrl+P · Ctrl+S
- ✅ **LSP nativo en Rust**: rust-analyzer, marksman, pyright, tsserver — diagnósticos en vivo, completado y hover
- ✅ **Extension host para .vsix reales** (sidecar Bun/Node): comandos, diagnósticos, formateo (Shift+Alt+F), quick pick, temas contribuidos
- ✅ **Funciones Obsidian**: wikilinks con autocompletado, embeds de imágenes, backlinks, grafo interactivo, notas faltantes
- ✅ Escritura atómica de notas, watcher de cambios en disco

## Arquitectura (opción A en curso)

Obsidium **no compite** con los clones de VSCode (RSCode ya portó VS Code 1:1 a
Rust/GPUI — Apache-2.0, y su ingeniería es nuestra referencia). Nuestro nicho:
**vault de notas + editor de código liviano**, Windows-first.

- **Extension host real de VSCode**: el bundle `out-exthost/` (construido con
  los parches de RSCode, Apache-2.0) corre el vscode.* auténtico sobre Bun/Node,
  conectado por pipe + `PersistentProtocol` al núcleo Rust. Vendido de RSCode el
  crate `exthost` (frame/pipe/rpc/session/main_thread) — atribución pendiente de
  formalizar en NOTICE al distribuir.
- El shim ligero (`src-tauri/ext-host/host.mjs`) queda como fallback mientras
  el host real se integra.
- El escáner de extensiones (`scripts/scan-extensions.mjs`, Open VSX) dirige qué
  APIs se traducen por demanda real.

## Estructura

```
├── crates/
│   ├── vault/        # escaneo del vault, wikilinks, backlinks, grafo
│   ├── search/       # búsqueda full-text (grep-regex / grep-searcher)
│   ├── editor-core/  # buffers con ropey (semilla del núcleo Zed-like)
│   └── lsp-core/     # esqueleto fase 2 (LSP + host VSIX)
├── src-tauri/        # app Tauri: comandos, watcher, settings
└── src/              # frontend: CodeMirror, tree, paneles, grafo
```

## Desarrollo

Requisitos: Rust, Node.js 18+, WebView2 (viene con Windows).

```bash
npm install        # dependencias del frontend
npm run tauri dev  # compila Rust y abre la app en modo desarrollo
```

Compilar instalador (NSIS):

```bash
npm run tauri build
```

Para probar: crea una carpeta con notas `.md`, ábrela como vault y enlaza notas
con `[[Nombre de nota]]`.

## Hoja de ruta

**Estado actual (opción A en marcha):** el extension host REAL de VSCode corre
validado sobre nuestro pipe (bundle + protocolo verificados con harness), y el
crate `exthost` de RSCode está vendido; la integración en Tauri (`exthost_real.rs`,
`impl MainThread`) está en curso.

**Política anti-fallback:** un solo sistema por función. Cuando el host real
esté validado, el shim ligero (`src-tauri/ext-host/host.mjs` + `ext_host.rs` +
sus comandos) **se elimina** — no convive como modo alternativo. El historial
git lo conserva; el repo no. Lo mismo aplicará a cualquier duplicado que
aparezca (p. ej. `editor-core` dormido: se usa o se elimina).

1. **Cerrar la opción A:** `exthost_real_start` con init_data del scan, `impl
   MainThread` conectado a vault/Monaco, `$startExtensionHost` activando una
   extensión real de Open VSX.
2. **Núcleo del editor en Rust:** migrar el editing a `editor-core` (ropey) con
   la UI como renderer, al estilo Zed — solo si el uso diario lo pide.
3. **Extras Obsidian que sí piden datos:** incrustaciones `![[bloque]]`,
   sincronización de scroll de la preview, propiedades YAML, `#tags` en el grafo.
4. **Stabilización de uso diario:** instalador NSIS (`npm run tauri build`),
   íconos, autoupdate, telemetría ninguna.

## Agradecimientos

Obsidium existe gracias al trabajo abierto de otros. **Gracias.**

**Usamos su código** (licencias y detalle en [NOTICE.txt](NOTICE.txt)):

- [Visual Studio Code](https://github.com/microsoft/vscode) (MIT): el workbench,
  Monaco, el extension host y las extensiones integradas.
- [RSCode](https://github.com/rokartur/rscode) (Apache-2.0): crates del extension
  host, archivos, búsqueda y configuración, y los parches para Bun.

**Aprendimos de ellos**, de sus ideas y de los problemas que documentaron en
público ([docs/LECCIONES.md](docs/LECCIONES.md)):
[SideX](https://github.com/Sidenai/sidex),
[Zed](https://github.com/zed-industries/zed),
[DSCode](https://github.com/dmware-net/dscode),
[TauCode](https://github.com/christianvanin/taucode),
[Veyra Studio](https://github.com/fcopensource/veyraeditor),
[Codetta](https://github.com/getcodetta/codetta) y
[Fluxel](https://github.com/ifbars/fluxel).

Para las notas: **Obsidian**, **Opensidian**, **Silica** y **Rustidian**.

Obsidium es un proyecto independiente, sin relación con Microsoft ni con los
proyectos citados.
