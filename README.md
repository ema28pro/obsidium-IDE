# Obsidium

Obsidium es un editor de código pensado para Windows. La interfaz es el
workbench web de Visual Studio Code (MIT) con Monaco; los archivos, la búsqueda,
el terminal y las extensiones los sirve un servidor escrito en Rust, y las
extensiones se ejecutan en el extension host original sobre Bun o Node.

El vault, los wikilinks y el grafo **todavía no están**: llegarán como extensión
integrada (fase 4 de [docs/PLAN.md](docs/PLAN.md)). La vista previa de Markdown es la de VS Code.

Obsidium no es Visual Studio Code y no está afiliado a Microsoft.

## Cómo funciona

```
Ventana de Tauri v2 (WebView2)
  └─ workbench web de Visual Studio Code (TypeScript, incluye Monaco)
        │ WebSocket en 127.0.0.1, con un token por arranque
        ▼
  Servidor en Rust: crates/workbench-server
        ├─ archivos y watcher        crates/rscode-files
        ├─ búsqueda                  crates/rscode-search
        ├─ terminal                  portable-pty
        ├─ extensiones y ajustes     crates/rscode-{exthost,config,storage}
        └─ relevo del extension host: solo reenvía bytes
              │ pipe
              ▼
        extension host de Visual Studio Code en Bun o Node
```

- El workbench se empaqueta con esbuild en `out-workbench/`
  (`port/tools/build/build-workbench.mjs`), con el producto renombrado y Open VSX
  como tienda de extensiones.
- El extension host se empaqueta en `out-exthost/` desde el mismo árbol, con los
  parches de `port/patches/` (`port/tools/build/build-exthost`).
- La ventana la crea `src-tauri/src/workbench.rs`: abre el workbench, sirve la
  carpeta desde el servidor y manda los enlaces externos al navegador.
- El servidor solo escucha en `127.0.0.1`, exige el token y valida el origen. El
  puerto es 28549; si está ocupado, usa uno libre.

## Estado

En desarrollo. Comprobado:

- La ventana de Tauri abre el workbench con el servidor en Rust y una sola barra
  de título. Al cerrarla no quedan procesos abiertos.
- Se abre la carpeta indicada como argumento, se editan archivos y se ven los
  cambios hechos desde fuera.
- El terminal funciona con PowerShell; faltan cmd y Git Bash.
- Git muestra la rama y TypeScript subraya los errores.
- Las extensiones se buscan e instalan desde el panel (probado con Rainbow CSV).

Falta probar, entre otras cosas, las extensiones de IA completas (Claude Code,
Antigravity, OpenCode). La lista de riesgos y su estado está en
[docs/LECCIONES.md](docs/LECCIONES.md), y las fases en [docs/PLAN.md](docs/PLAN.md).

## Compilar y ejecutar en Windows

Requisitos: Rust, Node.js, Bun, WebView2 (viene con Windows) y un árbol de
Visual Studio Code 1.151.0. Los scripts leen la ruta de `VSCODE_SRC`;
`build-workbench.mjs`, `build-extensions.mjs` y `extract-vendor.mjs` también de
`.cargo/config.toml`.

1. Empaquetar las piezas, en este orden:

```bash
npm install
bun port/tools/build/build-workbench.mjs
bun port/tools/build/build-extensions.mjs
bun port/tools/build/build-exthost
```

2. Abrir Obsidium, con la carpeta que se quiera (opcional):

```bash
cargo run -p obsidium -- C:/ruta/de/la/carpeta
```

3. El instalador lo crea GitHub Actions desde cero
([instalador.yml](.github/workflows/instalador.yml)), con todo lo que necesita
para funcionar en otra PC: lo instala en una máquina limpia y comprueba que abre.

### Publicar una versión

Cada cambio va en una rama con su PR a `main`. GitHub lo compila y lo prueba, y deja el
instalador en la ejecución. Fusionarlo **no** publica nada: los cambios se acumulan en `main`.

Para publicar el [release](https://github.com/ema28pro/obsidium-IDE/releases): **Run workflow**
sobre `main` en [Instalador](https://github.com/ema28pro/obsidium-IDE/actions/workflows/instalador.yml).
La versión sube sola (0.1.2 → 0.1.3) y las notas listan los PR incluidos. Para elegir otra, un PR con
`npm version 0.2.0 --no-git-tag-version`: ese se publica al fusionarlo.

`out-workbench/` y `out-exthost/` son salidas de build y están en `.gitignore`.

4. Opcional: `bun port/tools/build/extract-vendor.mjs [--check]` copia a
   `vendor/vscode/` solo los archivos que necesitan los builds; requiere
   `build-workbench` y `build-extensions` hechos.

## Estructura

```
crates/
  workbench-server/  servidor HTTP/WebSocket del workbench y sus canales
                     (entorno, archivos, terminal, extensiones)
  rscode-exthost/    lado padre del extension host: PersistentProtocol, RPC
                     y pipes con nombre de Windows
  rscode-files/      servicio de archivos y watcher
  rscode-search/     búsqueda full-text (grep-regex / grep-searcher)
  rscode-config/     ajustes (settings.json de usuario y de espacio de trabajo)
  rscode-storage/    almacenamiento (state.vscdb)
  vault/             vault, wikilinks, backlinks y grafo (fase 4)
src-tauri/           aplicación Tauri: ventana del workbench e instalador
port/                parches de Visual Studio Code, product.json y herramientas
                     de build y de paridad
docs/                PLAN.md, LECCIONES.md y EXTHOST-REAL.md
out-workbench/       workbench empaquetado (generado, fuera de git)
out-exthost/         extension host empaquetado (generado, fuera de git)
```

## Pruebas

`port/tools/parity` ejecuta la suite `vscode-api-tests` de Visual Studio Code en
Visual Studio Code y en Obsidium, y compara los resultados:

```bash
bun port/tools/parity/run.mjs [--side vscode|obsidium|both] [--only prefijo,...] [--minutes N]
```

Por defecto corre los dos lados y da 5 minutos a cada uno. Compila la extensión
de pruebas en `.parity/ext`, prepara un espacio de trabajo por lado, abre el
Visual Studio Code instalado con `--extensionTestsPath` y, para Obsidium,
arranca `target/debug/workbench-server.exe` y abre el workbench en Edge headless
por CDP. La tabla sale por consola y en `.parity/report.md`: aprobadas por
archivo, regresiones y fallos comunes.

Necesita el árbol de Visual Studio Code en `C:/dev/rscode-study/vscode`, Visual
Studio Code instalado en `%LOCALAPPDATA%\Programs\Microsoft VS Code`, Edge, y el
binario `workbench-server` compilado en modo debug dentro de `OBSIDIUM_ROOT` (por
defecto, la ruta fijada en `run.mjs`).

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

## Licencias

Obsidium se distribuye bajo la licencia MIT ([LICENSE](LICENSE)). Incluye código
derivado de RSCode (Apache-2.0) y de Visual Studio Code (MIT), además de los
iconos Codicons (CC BY 4.0); el detalle está en [NOTICE.txt](NOTICE.txt).
