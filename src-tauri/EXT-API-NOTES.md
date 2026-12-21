# Notas de la API `vscode.*` del extension host

Estado de la traducción de la API `vscode.*` en `src-tauri/ext-host/host.mjs`,
con las firmas IPC que el frontend/Rust debe cablear. El protocolo es JSON por
líneas: **requests** con `id` (se envían con el `request()` genérico de
`ExtHostProcess` y se responden con `{"id", "result"}` o `{"id", "error"}`) y
**notificaciones** sin `id` (el callback de `ensure_host` las reenvía como
eventos Tauri).

---

## 1. APIs implementadas de verdad

### 1.1 Formateo de documentos

| API | Estado |
|---|---|
| `vscode.languages.registerDocumentFormattingEditProvider(selector, provider)` | ✅ real |
| `vscode.languages.registerDocumentRangeFormattingEditProvider(selector, provider)` | ✅ real |
| `vscode.TextEdit` (constructor, `replace`, `insert`, `delete`) | ✅ real (antes caía en el Proxy y devolvía `undefined`) |

El proveedor recibe `(document, options, token)`; `document` es el documento
falso de `makeDocument()` alimentado por `openText`/`changeText`. Los
TextEdits devueltos se serializan a JSON plano antes de responder.

**Método IPC** (request con id, se llama con el `request()` genérico):

- `provideFormatting` `{ path, language, options?, range? }`
  → `[{ range: { start: {line, character}, end: {line, character} }, newText: string }]`
  - `options`: `{ tabSize, insertSpaces }` (por defecto `{ tabSize: 4, insertSpaces: true }`).
  - `range` (opcional, solo para range-formatting): `{ start: {line, character}, end: {line, character} }`.
    Si se omite con un proveedor de rango registrado, se usa el documento completo.
  - El matching por `language` id es igual que en `provide`: un proveedor con
    selector vacío acepta cualquier lenguaje; si tiene lenguajes, `language`
    debe estar en la lista.
  - Si hay varios proveedores que aceptan el lenguaje, se concatenan sus
    ediciones en orden de registro.

### 1.2 `window.activeTextEditor`

✅ real (limitado): getter que devuelve un editor falso del **último documento
notificado vía `openText`/`changeText`** (el host guarda `lastOpenPath` junto
con `textMap`). Devuelve `null` si no hay ninguno.

Forma devuelta:

```json
{
  "document": {
    "uri": { "fsPath": "...", "scheme": "file", "path": "...", "toString": "file:///..." },
    "languageId": "typescript",           // inferido de la extensión del archivo
    "lineCount": 12,
    "getText(range?)": "...",
    "lineAt(n)": { "lineNumber": n, "text": "...", "range": {...} },
    "getWordUntilPosition(pos)": { "word": "...", "startColumn": 1, "endColumn": 5 },
    "positionAt(offset)": {...}, "offsetAt(pos)": 42
  },
  "selection": { "anchor": {...}, "active": {...}, "start": {...}, "end": {...} }, // siempre (0,0)
  "edit(cb)": true   // builder sin efecto real
}
```

Limitaciones: sin selección real, sin `revealRange`, sin `TextEditorEdit`
efectivo (`edit()` no modifica nada).

### 1.3 Temas (`contributes.themes`)

✅ real. Al cargar una extensión cuyo manifiesto declara
`contributes.themes: [{ label, path }]` (JSON de tema estándar de VSCode), el
host lee **el primer tema declarado**, extrae `colors` (workbench colors:
`editor.background`, `sideBar.background`, `statusBar.background`,
`focusBorder`, …) y emite la **notificación**:

- `theme` `{ name: string, colors: { [clave: string]: string } }`
  → en `ext_host.rs` se reenvía como evento Tauri **`ext-theme`**.

Limitación conocida: se notifica el primer tema declarado; el host no sabe qué
tema está activo, así que la selección entre varios temas la haría el
frontend. `themes` también se marca como contribución soportada en el
`compatibility` del resultado de `load`.

### 1.4 UI asíncrona: quickpick, inputbox y mensajes con items

✅ real, con el patrón "llamada pendiente": la promesa de la extensión queda
guardada en `pendingUi` (id `uiN`) hasta que el frontend la resuelve con los
métodos `resolve*`. Las notificaciones de UI van **todas por el evento Tauri
`ext-ui`** (objeto completo, ver §2.2 en el match de `ext_host.rs`):

| API `vscode.*` | Notificación IPC | Resolución |
|---|---|---|
| `window.showQuickPick(items, options?)` | `window_quickpick` | `resolveQuickPick` |
| `window.showInputBox(options?)` | `window_inputbox` | `resolveInputBox` |
| `window.show{Information,Warning,Error}Message(msg, items?)` | `window_message` | `resolveMessage` |

Detalles:

- `showQuickPick(items, options?)`: `items` acepta strings o `{ label, description, detail }`.
  Se notifican normalizados como `{ label, description?, detail? }` junto con
  `placeHolder`, `canPickMany`, `ignoreFocusOut`. Devuelve **el item original**
  (string u objeto tal cual lo pasó la extensión) o `undefined` si se cancela.
  ⚠️ `canPickMany` no soportado (siempre devuelve un único item).
- `showInputBox(options?)`: notifica `placeholder` (`placeHolder` de VSCode),
  `value`, `prompt`, `password`. Devuelve el string escrito o `undefined` si
  se cancela.
- `show*Message(message, ...items)`: acepta el segundo parámetro como **array
  de strings**, items sueltos (`string | MessageItem`), o un objeto
  `{ modal: true }` (MessageOptions, que se ignora). Sin items resuelve
  `undefined` inmediatamente (comportamiento anterior, sin id). Con items
  notifica `{ id, kind, message, items: [{ title, isCloseAffordance }] }` y
  devuelve el item **original** elegido o `undefined` si se cancela.

**Métodos IPC de resolución** (requests con id, `request()` genérico):

- `resolveQuickPick` `{ id: string, picked?: number | string }` → `true/false`
  (false si no hay promesa pendiente con ese id, p. ej. tras un timeout).
- `resolveInputBox` `{ id: string, value?: string }` → `true/false`.
  `value` omitido o `null` → la promesa resuelve `undefined` (cancelado).
- `resolveMessage` `{ id: string, picked?: number | string }` → `true/false`.

Semántica de `picked` (quickpick y mensajes): **se recomienda enviar el índice
(numérico)** del item elegido; también se acepta un string, que se compara
contra `label`/`title`. Cualquier otra cosa (`null`, omitido) resuelve
`undefined` (cancelado).

---

## 2. Eventos Tauri (lado Rust, match de notificaciones en `ext_host.rs`)

| Notificación del host | Evento Tauri | Contenido |
|---|---|---|
| `log` | `ext-log` | string (p. ej. `"[Canal] línea"`) |
| `window_message` | `ext-ui` | `{ id?: string, kind: "info"|"warning"|"error", message: string, items: [{ title, isCloseAffordance }] }` |
| `window_quickpick` | `ext-ui` | `{ id: string, items: [{ label, description?, detail? }], placeHolder?, canPickMany, ignoreFocusOut }` |
| `window_inputbox` | `ext-ui` | `{ id: string, placeholder?, value?, prompt?, password }` |
| `diagnostics` | `ext-diagnostics` | `{ owner, uri, diagnostics: [...] }` |
| `theme` | `ext-theme` | `{ name: string, colors: Record<string, string> }` |
| `provider_registered` | (sin evento; ignorado en Rust) | `{ id, languages, triggerCharacters }` |

⚠️ **Cambio de comportamiento**: `window_message` ya **no** se emite por
`ext-log`; ahora va por `ext-ui` (un único evento para toda la UI pendiente).
El frontend debe escuchar `ext-ui` y, si el payload lleva `id` con items,
responder con `resolveMessage` (los mensajes sin items no llevan `id` y solo
hay que mostrarlos).

---

## 3. APIs no-op deliberadas (requieren el núcleo Rust)

El host **no conoce la ruta del vault del usuario** (esa ruta vive en el
núcleo Rust y el host no debe pedirla). Implementar `findFiles`/
`openTextDocument` con `node:fs` sobre `extensionsDirPath` sería el alcance
equivocado (sería la carpeta de extensiones instaladas, no el vault), así que
se dejan como no-op con un warning claro (una sola vez por API, vía
notificación `log`):

| API | Comportamiento actual |
|---|---|
| `workspace.findFiles(include, exclude?)` | warning + resuelve `undefined` (debería ser `Uri[]`) |
| `workspace.openTextDocument(uriOrPath)` | warning + resuelve `undefined` (debería ser `TextDocument`) |
| `workspace.applyEdit(workspaceEdit)` | warning + resuelve `false` |

**Integración futura con el núcleo Rust** (pendiente, lo cablea el
maintainer): añadir comandos Tauri tipo `ext_find_files(glob) → string[]` y
`ext_read_file(path) → string` que hablen con el core del vault, y en el host
puentearlos con métodos IPC `findFiles`/`readTextDocument`. Mientras tanto,
una extensión que dependa de estas APIs no funcionará correctamente (recibirá
`undefined` con el warning en el log).

Todo lo demás que no esté en este documento sigue cayendo en el Proxy con el
warning genérico `vscode.X no está implementado en Obsidium (se ignora)`.

---

## 4. Fixture de prueba: `src-tauri/ext-host/test-ext/`

⚠️ **Esto es un fixture de prueba, NO una extensión para usuarios.** Queda en
el repo a propósito para futuros tests del host. Carga igual que una extensión
real (`load { path }`) y ejercita: formateo, completado, `showQuickPick`,
`showMessage` con items, `showInputBox`, `activeTextEditor`, la notificación
`theme` y los no-ops documentados.

Prueba manual (PowerShell, sin Tauri):

```powershell
$ext = 'C:/ruta/obsidium/src-tauri/ext-host/test-ext'
$lines = @(
  ('{"id":1,"method":"load","params":{"path":"' + $ext + '"}}'),
  '{"id":2,"method":"openText","params":{"path":"C:/tmp/prueba.js","text":"hola\nmundo"}}',
  '{"id":3,"method":"provideFormatting","params":{"path":"C:/tmp/prueba.js","language":"javascript"}}',
  '{"id":4,"method":"command","params":{"name":"testExt.showMessage","args":[]}}',
  '{"id":5,"method":"resolveMessage","params":{"id":"ui2","picked":1}}',
  '{"id":6,"method":"resolveQuickPick","params":{"id":"ui1","picked":0}}',
  '{"id":7,"method":"shutdown","params":{}}'
)
$lines -join "`n" | node src-tauri/ext-host/host.mjs
```

### Registro de la prueba ejecutada (2026-12-21, Node sobre Windows)

Entrada: `ping`, `load(test-ext)`, `openText("hola\nmundo")`,
`provideFormatting(javascript)`, `provide(javascript)`,
`command testExt.showMessage`, `resolveMessage ui2 picked=1`,
`resolveQuickPick ui1 picked=0`, `command testExt.showInputBox`,
`resolveInputBox ui3 value="hola input"`, `resolveQuickPick ui99` (id
inexistente), `shutdown`. Salida relevante (verbatim):

```
{"method":"window_quickpick","params":{"id":"ui1","items":[{"label":"A"},{"label":"B"}],"placeHolder":"Elige una letra","canPickMany":false,"ignoreFocusOut":false}}
{"method":"theme","params":{"name":"Test Dark","colors":{"editor.background":"#1e1e2e","sideBar.background":"#181825","statusBar.background":"#11111b","focusBorder":"#89b4fa"}}}
{"method":"window_message","params":{"id":"ui2","kind":"info","message":"¿Continuar?","items":[{"title":"Sí"},{"title":"No"}]}}
{"id":4,"result":[{"range":{"start":{"line":0,"character":0},"end":{"line":1,"character":5}},"newText":"// formateado\nhola\nmundo"}]}
{"id":5,"result":[{"label":"testItem","insertText":"testItem","detail":"fixture","kind":3},{"label":"holaSufijo","insertText":"holaSufijo","kind":2}]}
{"id":6,"result":"No"}
{"id":9,"result":"hola input"}
{"method":"log","params":"[TestExt] mensaje elegido: \"No\""}
{"method":"log","params":"[TestExt] quickpick elegido: \"A\""}
{"method":"log","params":"[TestExt] inputbox recibido: \"hola input\""}
{"id":11,"result":false}   // resolveQuickPick con id inexistente → false
```

Segunda pasada (orden `openText` → `command testExt.activeEditor`):

```
{"method":"log","params":"[TestExt] activeTextEditor ahora: {\"path\":\"C:/tmp/prueba.ts\",\"languageId\":\"typescript\",\"lineCount\":2,\"firstLine\":\"const x = 1\"}"}
```

Tercera pasada (`command testExt.noops`): warnings claros por `findFiles` y
`openTextDocument`, y ambas promesas resuelven `undefined` sin romper el host:

```
{"method":"log","params":"vscode.workspace.findFiles no está implementado en Obsidium: requiere integración con el núcleo Rust (el host no conoce la ruta del vault del usuario); devuelve undefined en lugar de Uri[]"}
{"method":"log","params":"vscode.workspace.openTextDocument no está implementado en Obsidium: requiere integración con el núcleo Rust (el host no conoce la ruta del vault del usuario); devuelve undefined en lugar de TextDocument"}
{"method":"log","params":"[TestExt] findFiles → undefined / openTextDocument → undefined"}
```

Los ids de UI (`uiN`) son secuenciales por orden de creación: el quickpick de
la activación es `ui1`, y cada `show*` con items/pendiente incrementa el
contador (`ui2` = showMessage, `ui3` = showInputBox en esta prueba).
