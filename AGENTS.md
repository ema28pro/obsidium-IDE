# Para agentes de código

Obsidium es el workbench web de VS Code en una ventana de Tauri, con un servidor en Rust. Lo de aquí manda sobre lo que
encuentres en el historial: hubo antes otro editor (CodeMirror, `exthost_real.rs`) que ya no existe.

## Dónde está cada cosa

- **La interfaz y el motor de extensiones** están en otro repositorio,
  [obsidium-vscode](https://github.com/ema28pro/obsidium-vscode): VS Code reducido, con los cambios escritos en su código.
  Lo propio está allí en `src/vs/obsidium/`. Aquí, `port/vscode-commit` dice qué commit se usa.
- `port/tools/build/`: empaquetan ese código en `out-workbench/` y `out-exthost/`.
- `crates/workbench-server/`: servidor. `crates/exthost/`: elige Node o Bun y lo arranca. `crates/json-language/`:
  servidor de JSON, que arranca su extensión. `crates/nls/`: numera los textos traducibles al empaquetar. `src-tauri/`: ventana e instalador.
- `port/tools/e2e/scenarios/`: pruebas de la interfaz, una por fallo que ya ocurrió.

## Reglas

- **No compiles en el equipo del usuario**, ni Rust ni la interfaz: lo hace GitHub Actions en cada PR.
- Un cambio en la interfaz son dos pasos: subirlo directo a `main` de obsidium-vscode, sin PR, donde se revisan los
  tipos (esbuild no los mira), y aquí un PR que ponga ese commit en `port/vscode-commit`.
- Cada cambio va en una rama con su PR a `main`. Sin líneas de coautoría en los commits.
- Trabaja en la carpeta en la que te abrieron. Si Git dice que una rama está en uso en otro worktree, crea otra desde
  `origin/main` en vez de irte a esa carpeta.
- Si algo se sustituye, se borra lo viejo en el mismo cambio.
