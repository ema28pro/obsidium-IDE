# Obsidium

Editor de notas **estilo VSCode** con superpoderes de **Obsidian**, escrito en **Rust**.

- **Núcleo en Rust** (Tauri v2): vault, indexado de enlaces, backlinks, grafo, búsqueda con los motores de ripgrep y watcher de archivos.
- **UI web** en WebView2 (como la Obsidian moderna): CodeMirror 6 para editar Markdown.
- **Multi-crate**: `vault`, `search`, `editor-core`, `lsp-core`.

## Funciones actuales (MVP)

- ✅ Abrir carpeta como *vault* (se recuerda entre sesiones)
- ✅ Árbol de archivos, tabs, guardar (Ctrl+S), apertura rápida (Ctrl+P)
- ✅ Resaltado de Markdown con CodeMirror 6
- ✅ Vista previa Markdown (tablas, tareas, tachado) renderizada **en Rust** (pulldown-cmark)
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
   CRDT/deshacer) con la UI como renderer, al estilo Zed.
4. **Extras Obsidian:** incrustaciones `![[imagen]]`, bloques, sincronización
   de scroll en la vista previa, propiedades YAML, etiquetas `#tag` en el grafo.
