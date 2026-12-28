# Lo pendiente

Cómo funciona hoy está en el [README](../README.md#cómo-funciona). Aquí solo va lo que falta por hacer.

## Lo propio de Obsidium

Vault, wikilinks, vista previa y grafo como **extensión integrada**, usando el
crate `vault`. Así no se modifica VS Code y actualizar de versión cuesta menos.

## Extensiones integradas en Rust

De las 90 extensiones integradas de la 0.1.5, 61 son solo datos (gramáticas, temas e
iconos) y no hay nada que migrar. Las otras 29 tienen código JavaScript.

Una extensión no puede ser solo Rust: la API de VS Code se llama desde JavaScript.
Lo que se puede migrar es su parte pesada, a un servidor nativo que hable LSP, y
dejar en JavaScript lo justo para arrancarlo.

| Extensiones | Idea |
|---|---|
| `json-language-features` | Hecha: su servidor es `crates/json-language` |
| `css-` y `html-language-features` | Las candidatas: cada una usa un servidor de lenguaje, que podría ser nativo |
| `typescript-language-features` | Hecha con TypeScript 7, que es nativo pero en Go. Falta que ofrezca refactorizaciones |
| `git` | Descartada: otras extensiones usan su API, y el trabajo lo hace `git.exe` |
| `copilot`, `github`, `github-authentication` | No: dependen de servicios y código de terceros |
| `mermaid-markdown-features`, `markdown-math`, `pdf-preview` | No: dibujan dentro de la ventana |
| Las demás | Sin revisar; casi todas son pequeñas |

Antes de migrar una:

- [ ] Medir cuánta RAM gasta con un archivo suyo abierto. Si es poca, no se migra.
- [ ] Comprobar que el servidor nativo no pierde autocompletado, errores, formato ni
      esquemas: grabar lo que contesta el original y compararlo, como en `crates/json-language/tests`.
- [ ] Sumar lo que añade al instalador.

## Riesgos

- **Memoria:** WebView2 es Chromium. Puede ahorrar los procesos de Electron,
  pero no será tan ligero como Zed. Conservar el chat tiene un coste en memoria.
- **Marketplace:** el de Microsoft no permite otros editores. Usamos Open VSX,
  y extensiones propietarias como Pylance no estarán disponibles.
- **Seguridad:** el servidor local da acceso a archivos y terminal. Solo escucha
  en `127.0.0.1`, exige token y valida el origen desde la fase 1.
- **Actualizaciones:** cada cambio sobre VS Code complica la siguiente versión.
  Pocos y pequeños; los propios, en `src/vs/obsidium/` de obsidium-vscode.
