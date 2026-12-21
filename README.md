# Obsidium

**Editor de código ligero estilo VSCode / Zed, escrito en Rust** — con extras para notas Markdown al estilo Obsidian.

La prioridad es el editor: abre cualquier carpeta de código y trabaja con tabs, búsqueda y resaltado de sintaxis. Las funciones de Obsidian son *opcionales* y se activan con los archivos `.md`.

- **Núcleo en Rust** (Tauri v2): indexado de carpetas, enlaces, backlinks, grafo, búsqueda con los motores de ripgrep y watcher de archivos.
- **UI web** en WebView2 (como la Obsidian moderna): CodeMirror 6 para editar.
- **Multi-crate**: `vault`, `search`, `editor-core`, `lsp-core`.

## Funciones actuales (MVP)

- ✅ Abrir cualquier carpeta (se recuerda entre sesiones)
- ✅ Árbol de archivos, tabs, guardar (Ctrl+S), apertura rápida (Ctrl+P)
- ✅ Resaltado de sintaxis multi-lenguaje (TS/JS, Python, Rust, C/C++, JSON, HTML/CSS, YAML… via tree-sitter/Lezer) y bloques de código resaltados dentro de Markdown
- ✅ Vista previa Markdown opcional (Ctrl+Shift+V): tablas, tareas, tachado, renderizada **en Rust** (pulldown-cmark)
- ✅ Imágenes incrustadas `![[foto.png]]` y `![](ruta.png)` dentro del vault
- ✅ **Wikilinks** `[[nota]]`, `[[nota|alias]]`, `[[nota#sección]]` — clic para navegar
- ✅ Notas faltantes: clic en un enlace inexistente ofrece crear la nota
- ✅ **Backlinks** con contexto, y **Esquema** de encabezados
- ✅ **Grafo** del vault interactivo (arrastra nodos, clic para abrir)
- ✅ Búsqueda full-text con regex (motores de ripgrep, respeta `.gitignore`)
- ✅ Detección de cambios en disco (watcher) y reindexado automático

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

1. **Fase 2a — LSP:** cliente LSP en Rust (`lsp-types` + JSON-RPC) para
   rust-analyzer, marksman (Markdown), pyright… con hover, completado,
   go-to-definition y diagnósticos.
2. **Fase 2b — Extensiones VSIX:** host de extensiones compatible con VSCode:
   ejecutar `package.json` + JS de un `.vsix` en un proceso Node.js separado
   (mismo modelo del extension host de VSCode) y puentear el subconjunto de la
   API `vscode.*` que soportemos.
3. **Núcleo del editor en Rust:** migrar el editing a `editor-core` (ropey +
   deshacer) con la UI como renderer, al estilo Zed.
4. **Extras Obsidian:** incrustaciones `![[imagen]]`, bloques, sincronización
   de scroll en la vista previa, propiedades YAML, etiquetas `#tag` en el grafo.

## Créditos e inspiración

Obsidium toma *patrones* (no código) de estos proyectos:

- **Zed** (GPL): núcleo del editor con ropes (`editor-core`).
- **VSCode** (MIT): layout del workbench, keybindings, quick open.
- **Obsidian** (cerrado): concepto de vault, wikilinks, backlinks, grafo.
- **Opensidian** (GPLv3, Rust+Tauri v2): referencia de arquitectura Tauri.
- **Silica** (MIT, Rust+GPUI): idea del autocompletado de wikilinks.
- **Rustidian** (MIT): escritura atómica de notas.

