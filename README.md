<div align="center">
  <img src="src-tauri/icons/icon.png" alt="Icono de Obsidium" width="96">
  <h1>Obsidium</h1>
  <p><strong>La interfaz y las extensiones de Visual Studio Code, sin Electron y con el motor en Rust.</strong></p>
  <p>Hecho con Tauri, Monaco y un servidor propio en Rust. Tus extensiones, atajos y temas de siempre, sin cargar con un navegador propio.</p>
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
    <a href="https://github.com/ema28pro/obsidium-IDE/releases/latest"><b>Descargar</b></a> ·
    <a href="#funciones">Funciones</a> ·
    <a href="#instalación">Instalación</a> ·
    <a href="#uso">Uso</a> ·
    <a href="#compilar">Compilar</a> ·
    <a href="#hoja-de-ruta">Hoja de ruta</a> ·
    <a href="https://github.com/ema28pro/obsidium-IDE/issues">Incidencias</a>
  </p>
</div>

<p align="center">
  <img src="docs/readme/inicio.webp" alt="Obsidium recién abierto, con el tema claro y todos los paneles cerrados" width="80%">
</p>

## Por qué Obsidium

VS Code lleva su propio navegador dentro. Obsidium usa el que ya trae Windows y pasa a Rust los archivos, la búsqueda,
el terminal y el servidor de JSON. La interfaz es la misma, y las extensiones se ejecutan en el mismo extension host.

| | Obsidium | VS Code |
| --- | --- | --- |
| Memoria con una carpeta abierta | **376 MB** | 657 MB |
| Memoria con la ventana minimizada | **113 MB** | 580 MB |
| Memoria con las mismas 6 extensiones | 1.207 MB | **930 MB** |
| Procesador hasta estar listo | **8,5 s** | 15,1 s |
| Listo para usar | 5,8 s | **5,3 s** |
| Primera ventana visible | 0,36 s | **0,21 s** |
| Descarga | **84 MB** (`.7z`) | 348 MB (`.zip`) |
| Instalado | **365 MB** | 966 MB |
| Navegador propio incluido | No | Sí |

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/sin-extensiones-oscuro.svg">
  <img src="docs/readme/sin-extensiones-claro.svg" alt="Obsidium 0.1.5 y VS Code 1.151.1 sin extensiones añadidas: Obsidium usa menos memoria y procesador; VS Code muestra antes la ventana y queda listo un poco antes" width="100%">
</picture>

Con las mismas seis extensiones, un archivo de TypeScript y otro de Python abiertos, **VS Code usa menos memoria y queda
listo antes**. Es lo próximo que hay que mejorar.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/con-extensiones-oscuro.svg">
  <img src="docs/readme/con-extensiones-claro.svg" alt="Obsidium 0.1.5 y VS Code 1.151.1 con las mismas seis extensiones: VS Code usa menos memoria y queda listo antes; minimizados quedan igual" width="100%">
</picture>

<sub>Obsidium 0.1.5 con Bun y VS Code 1.151.1, los dos con el proyecto de TypeScript y perfiles nuevos, cinco vueltas en la
misma máquina de GitHub Actions (una por gráfico). La tabla es sin extensiones añadidas, salvo donde lo dice.
Cómo se mide: <a href="port/tools/bench">port/tools/bench</a>.</sub>

## Contenido

- [Por qué Obsidium](#por-qué-obsidium)
- [Funciones](#funciones)
- [Capturas](#capturas)
- [Instalación](#instalación)
- [Uso](#uso)
- [Estado](#estado)
- [Hoja de ruta](#hoja-de-ruta)
- [Cómo funciona](#cómo-funciona)
- [Compilar](#compilar)
- [Contribuir](#contribuir)
- [Agradecimientos](#agradecimientos)
- [Licencia](#licencia)

## Funciones

**Editor**
- **La interfaz de VS Code:** el mismo workbench, con Monaco, la paleta de comandos, los atajos, los temas y los ajustes.
- **Archivos:** los cambios hechos desde fuera se ven al momento, con un solo vigilante por ventana.
- **Búsqueda:** en toda la carpeta, con el motor en Rust.
- **Markdown:** la vista previa de VS Code, con diagramas Mermaid opcionales.

**Extensiones**
- **Open VSX como tienda:** se buscan e instalan desde el panel de siempre.
- **Recomendadas:** según los archivos que abres.
- **Depurar JavaScript:** al abrir un archivo se ofrece instalar **JavaScript Debugger**. No viene incluido.
- **Node o Bun:** eliges al instalar el motor que las ejecuta. Sirve el que ya tengas.
- **Las de fábrica, a la vista:** están en el apartado **Built-in** del panel y se pueden desactivar.
  Los temas van juntos en una sola, que siempre está activa.
- **Copilot:** es opcional al instalar y se desactiva desde el panel. Al apagarlo se van el chat y sus sugerencias; la cuenta de
  GitHub y el autocompletado de otras extensiones siguen funcionando.
- **Copilot sin chat:** desde su icono en la barra de estado o desde su ⚙ en el panel puedes quedarte solo con las sugerencias
  al escribir. El chat no se carga y la sesión se inicia desde ese mismo icono.
- **Para crear extensiones:** la ayuda al editar sus `package.json` y temas no viene incluida, porque casi nadie la usa.
  Si haces extensiones, instala [Extension Editing](https://open-vsx.org/extension/vscode/extension-editing) desde el
  panel: busca `vscode.extension-editing`.

**Trabajo diario**
- **Terminal:** PowerShell, Símbolo del sistema y Git Bash.
- **Git:** cambios y comparación de archivos. Arriba salen tus repositorios y worktrees: pulsa la rama para cambiarla, **+** para
  abrir otro repositorio y clic derecho para quitarlo de la lista. Si no preparas archivos, el commit los incluye
  todos (`git.enableSmartCommit`). Los cambios, las ramas y el historial los lee el servidor en Rust; para guardar,
  subir y bajar se usa tu Git.
- **TypeScript 7:** viene activado y usa mucha menos memoria. Con extensiones como Vue o Svelte se usa TypeScript 6 sin tocar
  nada. TypeScript 7 aún no tiene refactorizaciones, como extraer una función: si las necesitas, `Ctrl+Shift+P` y **TypeScript:
  Stop Using TypeScript 7**.
- **Ajustes en archivos:** `settings.json`, atajos y fragmentos están en `%APPDATA%\com.fixerr.obsidium\workbench\User`, como en
  VS Code. Puedes copiarlos a otro equipo o editarlos con otro programa.
- **Abrir con Obsidium:** clic derecho en una carpeta o un archivo; en Windows 11, dentro de *Mostrar más opciones*. Si
  Obsidium ya está abierto, se usa ese mismo.
- **Mensajes de commit con IA:** el botón ✨ los escribe con Claude Code o Antigravity si los tienes instalados, también con
  Copilot apagado. Envía tus cambios con tu propia cuenta y gasta de tu cuota. No envía `.env` ni claves, y si hay
  demasiados cambios pregunta antes.
- **Importar:** trae ajustes, atajos, fragmentos y extensiones de VS Code, VSCodium, Cursor, Windsurf, Antigravity,
  Trae, Kiro o Positron. No copia cuentas ni contraseñas.
- **Avisos de inicio:** la barra de estado dice qué falta por cargar: la cuenta, Git o las extensiones.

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

## Instalación

**[Descargar la última versión](https://github.com/ema28pro/obsidium-IDE/releases/latest)** · [Todas las versiones](https://github.com/ema28pro/obsidium-IDE/releases)

| Archivo | Para qué | Cómo |
| --- | --- | --- |
| `Obsidium-…-instalador.exe` | Uso normal | Se instala para tu usuario y usa el Node.js o el Bun que tengas. |
| `Obsidium-…-instalador-sin-internet.exe` | Equipos sin conexión | Igual, pero trae Node.js y todo lo opcional. |
| `Obsidium-…-sin-instalar.7z` | Probarlo sin instalar nada | Se descomprime y se abre `obsidium.exe`. |

> [!NOTE]
> El instalador todavía no está firmado, así que Windows puede avisar de que no reconoce la aplicación.
> Descárgalo solo desde este repositorio.

<details>
<summary><b>Qué pregunta el instalador</b></summary>

- **Motor de extensiones:** Node.js (22.12 o más nuevo) o Bun (1.5 o más nuevo). Si ya lo tienes, usa ese; si no
  lo encuentra, puedes indicarle dónde está. Si no lo tienes, instala el oficial aparte: Node.js pide permiso de
  administrador y Bun va en tu usuario. Al desinstalar Obsidium se queda.
- **Componentes opcionales:** el chat de Copilot (40 MB), sus fondos animados (19 MB, sin marcar) y los diagramas Mermaid (19 MB).
- **Importar:** ajustes, atajos, fragmentos y extensiones de otro editor que tengas instalado.

</details>

<details>
<summary><b>Comprobar la descarga</b></summary>

Compara el resultado con el de `SHA256SUMS.txt`, que está en la misma página:

```powershell
Get-FileHash .\Obsidium-*-instalador.exe -Algorithm SHA256
```

</details>

## Uso

| Para… | Haz esto |
| --- | --- |
| **Abrir una carpeta** | **File › Open Folder**, o pásala como argumento a `obsidium.exe`. |
| **Buscar cualquier comando** | `Ctrl+Shift+P` |
| **Abrir un archivo por su nombre** | `Ctrl+P` |
| **Instalar extensiones** | `Ctrl+Shift+X`, busca y pulsa **Install**. |
| **Traer lo de otro editor** | `Ctrl+Shift+P` y **Obsidium: Import from Another Editor...** |
| **Cambiar el tema** | `Ctrl+K` y después `Ctrl+T` |
| **Reiniciar las extensiones** | `Ctrl+Shift+P` y **Restart Extension Host** |

## Estado

En desarrollo, solo para Windows x64. Lo de la lista de funciones ya está; falta comprobar en la aplicación instalada:

- Las extensiones de IA completas: Claude Code, Antigravity y OpenCode.
- Importar desde otro editor con una configuración real.

**Fallo conocido:** al preparar por partes los cambios de un archivo en Git, el segundo fragmento puede no quedar
preparado.

El vault, los wikilinks y el grafo **todavía no están**: están pendientes en [docs/PLAN.md](docs/PLAN.md). Los riesgos y
su estado, en [docs/LECCIONES.md](docs/LECCIONES.md).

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

## Cómo funciona

```
Ventana de Tauri v2 (WebView2)
  └─ workbench web de Visual Studio Code (TypeScript, incluye Monaco)
        │ WebSocket en 127.0.0.1, con un token por arranque
        ▼
  Servidor en Rust: crates/workbench-server
        ├─ archivos                  un solo vigilante de cambios por ventana (notify)
        ├─ búsqueda                  ripgrep, y la lista de archivos de Ctrl+P
        ├─ terminal                  portable-pty
        ├─ JSON                      servidor de lenguaje, en su propio proceso: crates/json-language
        ├─ extensiones               escaneo, instalación y Open VSX
        └─ relevo del extension host: solo reenvía bytes
              │ pipe                 crates/exthost
              ▼
        extension host de Visual Studio Code en Node o Bun
```

- El workbench se empaqueta con esbuild en `out-workbench/`
  (`port/tools/build/build-workbench.mjs`), con el producto renombrado y Open VSX
  como tienda de extensiones.
- El extension host se empaqueta en `out-exthost/` desde el mismo código
  (`port/tools/build/build-exthost`).
- La ventana la crea `src-tauri/src/workbench/window.rs`: abre el workbench, sirve la
  carpeta desde el servidor y manda los enlaces externos al navegador.
- El servidor solo escucha en `127.0.0.1`, exige el token y valida el origen. El
  puerto es 28549; si está ocupado, usa uno libre.

## Compilar

Necesitas Rust, Node.js, Bun, pnpm y WebView2 (viene con Windows).

La interfaz sale de [obsidium-vscode](https://github.com/ema28pro/obsidium-vscode): Visual Studio Code 1.151.0, reducido y
con los cambios de Obsidium. Descárgalo al lado de esta carpeta. Si lo tienes en otro sitio, pon su ruta en la variable
de entorno `VSCODE_SRC`.

```bash
git clone https://github.com/ema28pro/obsidium-vscode ../obsidium-vscode
git -C ../obsidium-vscode checkout "$(cat port/vscode-commit)"
(cd ../obsidium-vscode && pnpm install --frozen-lockfile --ignore-scripts)

npm install
bun port/tools/build/build-workbench.mjs
bun port/tools/build/build-extensions.mjs
bun port/tools/build/build-exthost
cargo run -p obsidium -- C:/ruta/de/la/carpeta
```

Los instaladores los crea [GitHub Actions](.github/workflows/instalador.yml) desde cero: los instala en una máquina limpia
con cada motor y comprueba que abren.

<details>
<summary><b>Publicar una versión</b></summary>

Cada cambio va en una rama con su PR a `main`. GitHub lo compila y lo prueba, y deja el
instalador en la ejecución. Fusionarlo **no** publica nada: los cambios se acumulan en `main`.

Para publicar el [release](https://github.com/ema28pro/obsidium-IDE/releases): **Run workflow**
sobre `main` en [Instalador](https://github.com/ema28pro/obsidium-IDE/actions/workflows/instalador.yml).
La versión sube sola (por ejemplo, 0.1.3 → 0.1.4) y las notas listan los PR incluidos. Para elegir otra, un PR con
`npm version 0.2.0 --no-git-tag-version`: ese se publica al fusionarlo.

</details>

<details>
<summary><b>Estructura del repositorio</b></summary>

```
crates/
  workbench-server/  servidor HTTP/WebSocket del workbench y sus canales
                     (entorno, archivos, terminal, extensiones)
  exthost/           elige Node o Bun, arranca el extension host y su pipe de Windows
  json-language/     servidor de lenguaje de JSON: errores, sugerencias y formato según los esquemas
  nls/               herramienta de compilación: numera los textos traducibles de la interfaz
  vault/             vault, wikilinks, backlinks y grafo (aún sin usar)
src-tauri/           aplicación Tauri: ventana del workbench e instalador
port/                commit de obsidium-vscode que se usa, product.json y
                     herramientas de build y de prueba
docs/                PLAN.md (lo pendiente) y LECCIONES.md (fallos de otros editores)
out-workbench/       workbench empaquetado (generado, fuera de git)
out-exthost/         extension host empaquetado (generado, fuera de git)
```

</details>

<details>
<summary><b>Pruebas</b></summary>

De la interfaz, en Edge sin ventana:

```bash
OBSIDIUM_ROOT=C:/ruta/con/los/builds bun port/tools/e2e/run.mjs [--only nombre]
```

De compatibilidad con VS Code. `port/tools/parity` ejecuta la suite `vscode-api-tests` de Visual Studio Code en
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

</details>

<details>
<summary><b>Imágenes del README</b></summary>

Las capturas se generan con un perfil vacío, al doble de resolución:

```bash
OBSIDIUM_ROOT=C:/ruta/con/los/builds bun port/tools/readme/capturas.mjs
```

</details>

## Contribuir

¿Un fallo o una idea? [Abre una incidencia](https://github.com/ema28pro/obsidium-IDE/issues). Los cambios van en una rama con su PR a `main`; GitHub los
compila y los prueba.

## Agradecimientos

Obsidium existe gracias al trabajo abierto de otros. **Gracias.**

**Usamos su código** (licencias y detalle en [NOTICE.txt](NOTICE.txt)):

- [Visual Studio Code](https://github.com/microsoft/vscode) (MIT): el workbench,
  Monaco, el extension host y las extensiones integradas.
- [RSCode](https://github.com/rokartur/rscode) (Apache-2.0): el arranque del
  extension host y su pipe, y los parches para Bun.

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

## Licencia

[MIT](LICENSE). Incluye código derivado de RSCode (Apache-2.0) y de Visual Studio Code (MIT), y los iconos Codicons
(CC BY 4.0); el detalle está en [NOTICE.txt](NOTICE.txt).

<sub>Obsidium no es Visual Studio Code ni está afiliado a Microsoft. Visual Studio Code es una marca de Microsoft.</sub>

<a href="https://www.star-history.com/?repos=ema28pro%2Fobsidium-IDE&type=date&legend=top-left">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=ema28pro/obsidium-IDE&type=date&theme=dark&legend=top-left">
    <img alt="Historial de estrellas" src="https://api.star-history.com/chart?repos=ema28pro/obsidium-IDE&type=date&legend=top-left">
  </picture>
</a>
