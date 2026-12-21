# Ext host real de VSCode en Obsidium — blueprint (Opción A)

Fuente: ingeniería inversa de RSCode (Apache-2.0) + pruebas propias. Harness de
humo funcional: `C:\dev\rscode-study\harness-exthost.mjs` (vscode y rscode
clonados en `C:\dev\rscode-study`).

## Pipeline validado hoy

1. `vscode@1.151.0` (clone depth-1) + `pnpm install --ignore-scripts`
   (env `VSCODE_SKIP_NODE_VERSION_CHECK=1`; no requiere Visual Studio).
2. Copiar de RSCode: `port/patches/*.patch`, `port/product.json`,
   `port/tools/build/build-exthost` (Apache-2.0). `VSCODE_SRC=../vscode`.
3. `bun port/tools/build/build-exthost` → `out-exthost/bootstrap-exthost.js`
   (bundle ESM, `packages: 'external'`, node_modules por junction).
4. Spawn con Bun o Node:
   - env `VSCODE_EXTHOST_IPC_HOOK = \\.\pipe\<nombre>` (Windows),
     `VSCODE_HANDLES_UNCAUGHT_ERRORS=true`, arg `--skipWorkspaceStorageLock`.
   - El host conecta al pipe como cliente.

## Protocolo (frame.rs + rpc.rs de RSCode)

- **Frames** `PersistentProtocol` de `ipc.net.ts`: header 13 bytes
  (type u8, id u32 BE, ack u32 BE, len u32 BE) + data.
  Tipos: 1 Regular, 2 Control, 3 Ack, 5 Disconnect, 6 ReplayRequest,
  7 Pause, 8 Resume, 9 KeepAlive.
- **Handshake**: host → frame Regular de 1 byte con `2` (READY) →
  main envía frame Regular con `IExtensionHostInitData` (JSON) →
  host → frame Regular de 1 byte con `1` (INITIALIZED).
- **RPC** (`rpcProtocol.ts`): type u8 (RequestJsonArgs=1…ReplyErrError=12),
  request id u32 BE, args tipados (String=1, VSBuffer=2,
  SerializedObjectWithBuffers=3, Undefined=4 con `{"$$ref$$":-1}`).
  VSBuffer viaja como `{"$vsbuffer": "<base64>"}`.

## init_data (shape exacta, validada por iteración)

```jsonc
{
  "version": "1.151.0", "quality": null, "parentPid": <pid>,
  "environment": { "isExtensionDevelopmentDebug": false, "appName": "…",
    "appHost": "desktop", "appRoot": <muri>, "appLanguage": "en",
    "isExtensionTelemetryLoggingOnly": false, "appUriScheme": "…",
    "globalStorageHome": <muri>, "workspaceStorageHome": <muri>,
    "extensionLogLevel": [] },
  "workspace": { "id": "…", "name": "…", "folders": [{ "uri": <muri>, "name": "…", "index": 0 }], "configuration": null },
  "remote": { "isRemote": false, "authority": null, "connectionData": null },
  "extensions": { "versionId": 1, "allExtensions": [<manifests>],
    "activationEvents": {}, "myExtensions": [] },
  "telemetryInfo": { "sessionId": "…", "machineId": "…", "sqmId": "", "devDeviceId": "", "firstSessionDate": "" },
  "logLevel": 3, "loggers": [], "logsLocation": <muri>, "autoStart": false
}
```

- `<muri>` = URI marshalizada: `{$mid:1, scheme, authority, path:"/C:/…",
  fsPath:"C:\\…", external:"file:///C:/…", query, fragment}`.
- `autoStart: false` → el host espera EagerManualStart: el main envía el RPC
  `$startExtensionHost` para activar extensiones.
- El logger: si `@vscode/spdlog` (nativo) no existe, el host hace fallback y
  sigue funcionando (validado). Con `--ignore-scripts` no hay nativos.

## Adopción (lo que queda)

1. Vendear de RSCode (Apache-2.0, con NOTICE): `frame.rs`, `pipe.rs`, `rpc.rs`,
   `request.rs`, `session.rs`, `main_thread*.rs`, `stores/`, `scan.rs`,
   `activation_events.rs` — el crate está diseñado como costura adoptable:
   `impl MainThread for <nuestro handler>` responde las shapes con estado
   (documents/editors/files/commands) y `Session` responde el resto.
2. Spawn: `ExtensionHost::start(HostOptions, init_data)` tal cual RSCode.
3. Nuestro `MainThread` conecta: `files/workspace` → vault,
   `documents/editors` → Monaco (vía eventos Tauri), `commands` → paleta.
4. `$startExtensionHost` + extensiones escaneadas (`scan.rs`) → activación real.
5. El shim actual (`ext-host/host.mjs`) queda como fallback ligero.
