<div align="center">
  <img src="src-tauri/icons/icon.png" alt="Icono de Obsidium" width="96">
  <h1>Obsidium</h1>
  <p><strong>La interfaz y las extensiones de Visual Studio Code, sin Electron y con el motor en Rust.</strong></p>
  <p>
    <a href="https://github.com/ema28pro/obsidium-IDE/releases/latest"><img src="https://img.shields.io/github/v/release/ema28pro/obsidium-IDE?style=flat&color=7c5cff&label=versi%C3%B3n" alt="Última versión"></a>
    <a href="https://github.com/ema28pro/obsidium-IDE/releases"><img src="https://img.shields.io/github/downloads/ema28pro/obsidium-IDE/total?style=flat&color=7c5cff&label=descargas" alt="Descargas"></a>
    <a href="https://github.com/ema28pro/obsidium-IDE/stargazers"><img src="https://img.shields.io/github/stars/ema28pro/obsidium-IDE?style=flat&color=7c5cff&label=estrellas" alt="Estrellas"></a>
    <a href="https://github.com/ema28pro/obsidium-IDE/actions/workflows/instalador.yml"><img src="https://img.shields.io/github/actions/workflow/status/ema28pro/obsidium-IDE/instalador.yml?branch=main&style=flat&label=instalador" alt="Estado del instalador"></a>
    <img src="https://img.shields.io/badge/Windows-x64-333?style=flat" alt="Windows x64">
    <a href="LICENSE"><img src="https://img.shields.io/badge/licencia-MIT-333?style=flat" alt="Licencia MIT"></a>
  </p>
  <p>
    <img src="https://img.shields.io/badge/Rust-CE412B?style=flat&logo=rust&logoColor=white" alt="Rust">
    <img src="https://img.shields.io/badge/TypeScript-3178C6?style=flat&logo=typescript&logoColor=white" alt="TypeScript">
    <img src="https://img.shields.io/badge/JavaScript-555?style=flat&logo=javascript&logoColor=F7DF1E" alt="JavaScript">
    <img src="https://img.shields.io/badge/Tauri_2-0E7C86?style=flat&logo=tauri&logoColor=white" alt="Tauri 2">
    <img src="https://img.shields.io/badge/Monaco_Editor-0065A9?style=flat" alt="Monaco Editor">
    <img src="https://img.shields.io/badge/WebView2-0078D4?style=flat" alt="WebView2">
    <img src="https://img.shields.io/badge/Bun-6B4F3A?style=flat&logo=bun&logoColor=white" alt="Bun">
    <img src="https://img.shields.io/badge/Node.js-3C873A?style=flat&logo=nodedotjs&logoColor=white" alt="Node.js">
  </p>
  <p>
    <a href="https://github.com/ema28pro/obsidium-IDE/releases/latest">Descargar</a> ·
    <a href="#instalar">Instalar</a> ·
    <a href="#cómo-funciona">Cómo funciona</a> ·
    <a href="#hoja-de-ruta">Hoja de ruta</a> ·
    <a href="#compilar-y-ejecutar-en-windows">Compilar</a>
  </p>
</div>

<p align="center">
  <img src="docs/readme/inicio.webp" alt="Obsidium recién abierto, con el tema claro y todos los paneles cerrados" width="80%">
</p>

Obsidium es un editor de código pensado para Windows. La interfaz es el
workbench web de Visual Studio Code (MIT) con Monaco; los archivos, la búsqueda,
el terminal y las extensiones los sirve un servidor escrito en Rust, y las
extensiones se ejecutan en el extension host original sobre Bun o Node.

El vault, los wikilinks y el grafo **todavía no están**: llegarán como extensión
integrada (fase 4 de [docs/PLAN.md](docs/PLAN.md)). La vista previa de Markdown es la de VS Code.

Obsidium no es Visual Studio Code y no está afiliado a Microsoft.

## Instalar

Descarga la [última versión](https://github.com/ema28pro/obsidium-IDE/releases/latest):

- **`Obsidium-…-instalador.exe`**: se instala para tu usuario, sin permisos de administrador. Deja elegir el motor
  de extensiones (Bun o Node), si incluir Copilot y Mermaid, y si traer los ajustes, atajos y extensiones de otro
  editor compatible: VS Code, VSCodium, Cursor, Windsurf, Antigravity, Trae, Kiro o Positron. No copia cuentas ni
  contraseñas.
- **`Obsidium-…-sin-instalar.7z`**: se descomprime y se abre.

El instalador todavía no está firmado, así que Windows puede avisar de que no reconoce la aplicación. `SHA256SUMS.txt`
sirve para comprobar la descarga.

## Capturas

<table>
  <tr>
    <td width="50%"><img src="docs/readme/editor.webp" alt="Obsidium con un archivo de Rust abierto, el explorador y el terminal"></td>
    <td width="50%"><img src="docs/readme/extensiones.webp" alt="Panel de extensiones de Obsidium con resultados de Open VSX"></td>
  </tr>
  <tr>
    <td align="center">Código, explorador y terminal</td>
    <td align="center">Extensiones de Open VSX</td>
  </tr>
</table>

## Cómo funciona

```
Ventana de Tauri v2 (WebView2)
  └─ workbench web de Visual Studio Code (TypeScript, incluye Monaco)
        │ WebSocket en 127.0.0.1, con un token por arranque
        ▼
  Servidor en Rust: crates/workbench-server
        ├─ archivos                  un solo vigilante de cambios por ventana (notify)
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

En desarrollo. Funciona:

- **Ventana:** abre la carpeta indicada, tiene una sola barra de título y al cerrarla no quedan procesos abiertos.
  Los enlaces externos se abren en el navegador.
- **Archivos:** se editan y se ven al momento los cambios hechos desde fuera.
- **Terminal:** PowerShell, Símbolo del sistema y Git Bash.
- **Git y lenguajes:** Git muestra la rama y los cambios, y TypeScript subraya los errores.
- **Extensiones:** se buscan e instalan desde el panel, con Open VSX como tienda. Las recomendadas
  dependen de los archivos que se abren.
- **Inicio:** la barra de estado avisa mientras cargan la cuenta, Git y las extensiones.

Falta comprobar en la aplicación instalada:

- Las extensiones de IA completas: Claude Code, Antigravity y OpenCode.
- Importar desde otro editor con una configuración real.

Fallo conocido: al preparar por partes los cambios de un archivo en Git, el segundo fragmento puede no quedar
preparado.

La lista de riesgos y su estado está en [docs/LECCIONES.md](docs/LECCIONES.md), y las fases en
[docs/PLAN.md](docs/PLAN.md). Los cambios de cada versión están en
[Releases](https://github.com/ema28pro/obsidium-IDE/releases).

## Hoja de ruta

Ideas anotadas, sin fecha ni orden:

- Pantalla de bienvenida con estilo propio y tutoriales dentro del editor.
- Instalar extensiones desde un archivo `.vsix`, comprobado de principio a fin.
- Instalar Obsidium con un comando de terminal.
- Página web del editor.
- Vault, modos de edición y grafo: decidir si van integrados o como extensión.
- Grafo compatible con herramientas que hacen grafos de código.
- Medir qué otras partes conviene pasar a Rust.
- Actualizaciones automáticas.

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
La versión sube sola (por ejemplo, 0.1.3 → 0.1.4) y las notas listan los PR incluidos. Para elegir otra, un PR con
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
  rscode-files/      utilidades de archivos que usan la búsqueda y el extension host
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

### Imágenes del README

Se generan con un perfil vacío, al doble de resolución:

```bash
OBSIDIUM_ROOT=C:/ruta/con/los/builds bun port/tools/readme/capturas.mjs
```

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
