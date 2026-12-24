# Plan: interfaz y funciones de VS Code, con el backend en Rust

Fecha: 21-12-2026. Base: VS Code 1.151 (MIT) y RSCode (Apache-2.0).

## Objetivo

Un editor con la interfaz y las funciones de VS Code, con Monaco, donde todo lo
que no es interfaz (archivos, búsqueda, terminal, git, procesos) corre en Rust.
Encima, lo propio de Obsidium: vault, wikilinks y grafo.

**Compatibilidad de extensiones:** la meta es que toda extensión para VS Code o
de Open VSX funcione igual que en VS Code. Por eso se usan su workbench y su
extension host sin recortar APIs, incluidas las de chat y las propuestas.

| Extensión | De dónde sale (consultado el 21-12-2026) |
|---|---|
| `Anthropic.claude-code` | Open VSX, verificada. Trae un paquete por plataforma |
| `Google.google-antigravity` | Open VSX, verificada |
| `sst-dev.opencode` | Open VSX, verificada |
| GitHub Copilot | No está en Open VSX. Su código (`extensions/copilot`, MIT) viene en el repo de VS Code; usa 67 APIs propuestas. Va integrado en el paquete; falta probar una conversación con la sesión iniciada |

Lo que no depende de nosotros: algunas extensiones cerradas de Microsoft
(Pylance, C# Dev Kit, Remote) solo se licencian para sus productos.

## Decisión

**Dejar de imitar la interfaz y usar la real.** VS Code incluye un workbench web
oficial. Lo mostramos en la ventana de Tauri y escribimos en Rust el servidor
que ese workbench espera.

```
Ventana Tauri (WebView2)
  └─ workbench real de VS Code (TypeScript, incluye Monaco)
        │ WebSocket local en 127.0.0.1, con token
        ▼
  Servidor en Rust (crates/workbench-server)
        ├─ archivos y watcher     ← crates rscode-files
        ├─ búsqueda               ← crates rscode-search
        ├─ terminal               ← portable-pty
        ├─ extensiones y ajustes  ← crates rscode-exthost, -config, -storage
        └─ extension host real (Node/Bun): Rust solo reenvía los bytes
```

Por qué:

- La interfaz actual tiene unas decenas de archivos; el workbench usa 6.148.
  Copiarlo a mano no converge.
- El extension host hablaría con el workbench original. Sobraría casi todo
  `exthost_real.rs` (1.108 líneas), que hoy imita esa parte.

Límites que aceptamos:

- La interfaz sigue siendo TypeScript, y las extensiones necesitan Node o Bun.
  "Todo en Rust" exigiría renunciar a Monaco; ese camino ya es RSCode (GPUI).
- El consumo de memoria está **sin medir**. Se mide en la fase 1.

## Qué está comprobado y qué no

| Afirmación | Estado |
|---|---|
| El workbench web se empaqueta con nuestro `esbuild` | Comprobado: 11,9 s, sin errores, en memoria |
| Tamaño minificado | Comprobado: 28,5 MB de JS y 2,4 MB de CSS |
| Chat, IA y agentes son el 42 % de las fuentes que entran | Comprobado (por ruta): 35,6 de 85,2 MB |
| Protocolo de conexión, canales y archivos | Leído en el código fuente, sin implementar |
| Arranca dentro de WebView2 contra un servidor en Rust | **Sin probar** (fase 1) |
| Nuestro `out-exthost` funciona conectado al workbench | **Sin probar** (fase 3) |
| Claude Code, Antigravity, OpenCode y Copilot funcionan | **Sin probar** (fase 3) |

## Fases

Cada fase termina con una prueba. Si no pasa, no se sigue.

### Fase 0. Espacio en disco

- [x] Borrar `target/` (11 GB).
- [ ] Reducir la información de depuración en `[profile.dev]`, que es gran parte
      de lo que hace crecer `target/`.
- [ ] Quitar crates duplicados: `search` y `rscode-search` son casi iguales.

### Fase 1. Prototipo: el workbench abre una carpeta

- Script `port/tools/build/build-workbench`, con salida en `out-workbench/`
  (fuera de git).
- Crate `workbench-server`: HTTP, WebSocket, saludo inicial, y los canales de
  entorno y de archivos.
- La interfaz actual no se toca.

**Prueba:** abrir una carpeta, editar un archivo, guardarlo y ver el cambio en
disco; detectar un cambio hecho desde fuera. Medir arranque y memoria frente al
VS Code instalado.

**Punto de decisión:** si el consumo no convence, se replantea aquí, antes de
borrar nada.

### Fase 2. Quedarnos con lo necesario y borrar el clon

1. Extraer a `vendor/vscode/` solo las fuentes que usan el workbench y el
   extension host, los paquetes de ejecución y las extensiones integradas
   (temas, gramáticas, git, TypeScript, JSON, CSS, HTML, Markdown).
2. Quitar telemetría y sincronización con parches pequeños. Chat, IA y agentes
   **se quedan**: Copilot y otras extensiones dependen de esas APIs. `extensions/copilot`
   también se extrae.
3. Apuntar `VSCODE_SRC` a `vendor/vscode/` y reemplazar el enlace
   `out-exthost/node_modules`, que hoy apunta al clon.
4. Renombrar temporalmente `C:\dev\rscode-study` y compilar todo desde cero.
5. Si compila y pasa las pruebas, borrar `C:\dev\rscode-study` (unos 3,6 GB).

Estimación de lo que queda: 100 a 200 MB. Se mantienen las licencias en
`NOTICE.txt`.

**Prueba:** compilación limpia sin el clon.

### Fase 3. Funciones principales

| Función | Trabajo en Rust |
|---|---|
| Extensiones | Reenvío entre WebSocket y pipe; escaneo e instalación desde Open VSX |
| Terminal | Canal de terminal sobre `portable-pty` |
| Búsqueda | `rscode-search` conectado al workbench |
| Git | Lo aporta la extensión oficial `git` |
| Lenguajes | Los aportan las extensiones (rust-analyzer, etc.) |
| Ajustes, atajos y temas | Ya vienen en el workbench; Rust los guarda |

**Prueba:** terminal con PowerShell, búsqueda en un repo grande, commit desde
la interfaz, y extensiones reales activas: Prettier, rust-analyzer, Python, un tema,
Claude Code, Antigravity, OpenCode y Copilot. En las de IA: abre su panel, inicia
sesión, responde y edita un archivo.

### Fase 4. Lo propio de Obsidium

Vault, wikilinks, vista previa y grafo como **extensión integrada**, usando el
crate `vault`. Así no se modifica VS Code y actualizar de versión cuesta menos.

### Fase 5. Reemplazo (hecha el 22-12-2026)

Según la política de un solo sistema por función, se elimina lo sustituido:
la interfaz de `src/`, `exthost_real.rs`, `lsp.rs`, `lsp-core`, `editor-core` y
`search`. Queda en el historial de git. Se actualiza el README.

### Fase 6. Distribución

Instalador NSIS con el extension host incluido, idioma español, depurador y
actualizaciones.

### Más adelante: extensiones integradas en Rust

De las 90 extensiones integradas de la 0.1.5, 61 son solo datos (gramáticas, temas e
iconos) y no hay nada que migrar. Las otras 29 tienen código JavaScript.

Una extensión no puede ser solo Rust: la API de VS Code se llama desde JavaScript.
Lo que se puede migrar es su parte pesada, a un servidor nativo que hable LSP, y
dejar en JavaScript lo justo para arrancarlo.

| Extensiones | Idea |
|---|---|
| `json-`, `css-` y `html-language-features` | Las candidatas: cada una usa un servidor de lenguaje, que podría ser nativo |
| `typescript-language-features` | TypeScript 7, que es nativo pero en Go (#31) |
| `git` | Descartada: otras extensiones usan su API, y el trabajo lo hace `git.exe` |
| `copilot`, `github`, `github-authentication` | No: dependen de servicios y código de terceros |
| `mermaid-markdown-features`, `markdown-math`, `pdf-preview` | No: dibujan dentro de la ventana |
| Las demás | Sin revisar; casi todas son pequeñas |

Antes de migrar una:

- [ ] Medir cuánta RAM gasta con un archivo suyo abierto. Si es poca, no se migra.
- [ ] Comprobar que el servidor nativo no pierde autocompletado, errores, formato ni
      los esquemas de JSON.
- [ ] Sumar lo que añade al instalador.

## Riesgos

- **Memoria:** WebView2 es Chromium. Puede ahorrar los procesos de Electron,
  pero no será tan ligero como Zed. Conservar el chat tiene un coste en memoria.
- **Marketplace:** el de Microsoft no permite otros editores. Usamos Open VSX,
  y extensiones propietarias como Pylance no estarán disponibles.
- **Seguridad:** el servidor local da acceso a archivos y terminal. Solo escucha
  en `127.0.0.1`, exige token y valida el origen desde la fase 1.
- **Actualizaciones:** cada parche sobre VS Code complica la siguiente versión.
  Pocos, pequeños y en `port/patches/`.
