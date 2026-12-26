# Para agentes de código

Obsidium es el workbench web de VS Code en una ventana de Tauri, con un servidor en Rust. Lo de aquí manda sobre lo que
encuentres en el historial: hubo antes otro editor (CodeMirror, `exthost_real.rs`) que ya no existe.

## Dónde está cada cosa

- `port/workbench/`: lo que Obsidium añade a la interfaz. `port/tools/build/build-workbench.mjs` lo mezcla con VS Code.
- `port/patches/src-*.patch`: cambios al extension host de VS Code.
- `crates/workbench-server/`: servidor. `crates/exthost/`: arranque de Bun o Node. `crates/nls/`: numera los
  textos traducibles al empaquetar. `src-tauri/`: ventana e instalador.
- `port/tools/e2e/scenarios/`: pruebas de la interfaz, una por fallo que ya ocurrió.
- El código de VS Code no está en el repositorio y no se edita: se cambia al empaquetar, con `rewrite(...)`.

## Reglas

- **No compiles en el equipo del usuario**, ni Rust ni la interfaz: lo hace GitHub Actions en cada PR.
- esbuild no mira los tipos: los de `port/workbench` los revisa el flujo **Tipos** de GitHub al subir la rama.
- Cada cambio va en una rama con su PR a `main`. Sin líneas de coautoría en los commits.
- Trabaja en la carpeta en la que te abrieron. Si Git dice que una rama está en uso en otro worktree, crea otra desde
  `origin/main` en vez de irte a esa carpeta.
- Si algo se sustituye, se borra lo viejo en el mismo cambio.
