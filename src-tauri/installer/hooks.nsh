; "Abrir con Obsidium" en carpetas y archivos, y el comando `obsidium` en la terminal, solo para este usuario.
; El comando va en WindowsApps, que ya esta en el PATH de cada usuario: asi no hay que modificar el PATH.
!define OBSIDIUM_CMD "$LOCALAPPDATA\Microsoft\WindowsApps\obsidium.cmd"
!define OBSIDIUM_INST_KEY "Software\Obsidium\Instalador"
!define NODE_URL "https://nodejs.org/dist/v24.22.3/win-x64/node.exe"
!define NODE_SHA256 "86fc4785327db5f5c7558dc6156c543b433c313e813a222e088086222ab4afa6"

!ifndef WS_GROUP
  !define WS_GROUP 0x00020000
!endif

Var OptMotor
Var OptCopilot
Var OptMermaid
Var OptImportar
Var OptImpAjustes
Var OptImpExtensiones
Var CtlBun
Var CtlNode
Var CtlCopilot
Var CtlMermaid
Var CtlImportar
Var CtlImpAjustes
Var CtlImpExtensiones
Var ImpCount
Var NodeEquipo
Var NodeEquipoVer
Var NodeCand
Var NodeOk
Var NodeVer
Var NodeOut
Var NodeLine
Var NodeIdx

; Tabla unica de editores (id, nombre, carpeta en %APPDATA%, carpeta en %USERPROFILE%).
!macro OBS_EDITOR_TABLE OP
  !insertmacro ${OP} "Code" "VS Code" "Code" ".vscode"
  !insertmacro ${OP} "Insiders" "VS Code Insiders" "Code - Insiders" ".vscode-insiders"
  !insertmacro ${OP} "VSCodium" "VSCodium" "VSCodium" ".vscode-oss"
  !insertmacro ${OP} "Cursor" "Cursor" "Cursor" ".cursor"
  !insertmacro ${OP} "Windsurf" "Windsurf" "Windsurf" ".windsurf"
  !insertmacro ${OP} "Antigravity" "Antigravity" "Antigravity" ".antigravity"
  !insertmacro ${OP} "AntigravityIDE" "Antigravity IDE" "Antigravity IDE" ".antigravity-ide"
  !insertmacro ${OP} "Trae" "Trae" "Trae" ".trae"
  !insertmacro ${OP} "Kiro" "Kiro" "Kiro" ".kiro"
  !insertmacro ${OP} "Positron" "Positron" "Positron" ".positron"
!macroend

!macro OBS_DETECT_EDITOR ID NAME APPDATA_DIR PROFILE_DIR
  ${If} ${FileExists} "$APPDATA\${APPDATA_DIR}\User\settings.json"
  ${OrIf} ${FileExists} "$PROFILE\${PROFILE_DIR}\extensions\extensions.json"
    IntOp $ImpCount $ImpCount + 1
  ${EndIf}
!macroend

!macro OBS_ADD_EDITOR ID NAME APPDATA_DIR PROFILE_DIR
  ${If} ${FileExists} "$APPDATA\${APPDATA_DIR}\User\settings.json"
  ${OrIf} ${FileExists} "$PROFILE\${PROFILE_DIR}\extensions\extensions.json"
    ${NSD_CB_AddString} $CtlImportar "${NAME}"
    ${If} $OptImportar == "${ID}"
      ${NSD_CB_SelectString} $CtlImportar "${NAME}"
    ${EndIf}
  ${EndIf}
!macroend

!macro OBS_MATCH_NAME ID NAME APPDATA_DIR PROFILE_DIR
  ${If} $1 == "${NAME}"
    StrCpy $OptImportar "${ID}"
  ${EndIf}
!macroend

!macro OBS_MATCH_ID ID NAME APPDATA_DIR PROFILE_DIR
  ${If} $0 == "${ID}"
    StrCpy $OptImportar "${ID}"
  ${EndIf}
!macroend

!macro OBSIDIUM_MENU KEY ARG
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium" "" "Abrir con Obsidium"
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium" "Icon" "$INSTDIR\obsidium.exe"
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium\command" "" '"$INSTDIR\obsidium.exe" "${ARG}"'
!macroend

!macro NSIS_HOOK_OPTIONSPAGE
  Page custom PageOpciones PageLeaveOpciones
!macroend

!macro NSIS_HOOK_IMPORTPAGE
  Page custom PageImportar PageLeaveImportar
!macroend

!macro NSIS_HOOK_ONINIT
  Call InitOpciones
!macroend

!macro NSIS_HOOK_LANG
  LangString OBS_OPT_TITLE ${LANG_SPANISH} "Opciones de instalacion"
  LangString OBS_OPT_TITLE ${LANG_ENGLISH} "Installation options"
  LangString OBS_OPT_SUBTITLE ${LANG_SPANISH} "Elige el motor de extensiones y los componentes opcionales."
  LangString OBS_OPT_SUBTITLE ${LANG_ENGLISH} "Choose the extension runtime and optional components."
  LangString OBS_MOTOR_LABEL ${LANG_SPANISH} "Motor de extensiones:"
  LangString OBS_MOTOR_LABEL ${LANG_ENGLISH} "Extension runtime:"
  LangString OBS_MOTOR_BUN ${LANG_SPANISH} "Bun, incluido y recomendado"
  LangString OBS_MOTOR_BUN ${LANG_ENGLISH} "Bun, included and recommended"
  LangString OBS_MOTOR_NODE ${LANG_SPANISH} "Node.js, se descarga al instalar (90 MB)"
  LangString OBS_MOTOR_NODE ${LANG_ENGLISH} "Node.js, downloaded during install (90 MB)"
  LangString OBS_MOTOR_NODE_USE ${LANG_SPANISH} "Node.js, usar el que ya tienes"
  LangString OBS_MOTOR_NODE_USE ${LANG_ENGLISH} "Node.js, use the one you already have"
  LangString OBS_EXTRA_LABEL ${LANG_SPANISH} "Componentes opcionales:"
  LangString OBS_EXTRA_LABEL ${LANG_ENGLISH} "Optional components:"
  LangString OBS_COPILOT ${LANG_SPANISH} "Chat de Copilot (40 MB)"
  LangString OBS_COPILOT ${LANG_ENGLISH} "Copilot Chat (40 MB)"
  LangString OBS_MERMAID ${LANG_SPANISH} "Diagramas Mermaid (19 MB)"
  LangString OBS_MERMAID ${LANG_ENGLISH} "Mermaid Diagrams (19 MB)"
  LangString OBS_NODE_DL ${LANG_SPANISH} "Descargando Node.js v24.22.3..."
  LangString OBS_NODE_DL ${LANG_ENGLISH} "Downloading Node.js v24.22.3..."
  LangString OBS_NODE_FAIL ${LANG_SPANISH} "No se pudo descargar o comprobar Node.js (SHA-256). Se dejara Bun y la instalacion seguira."
  LangString OBS_NODE_FAIL ${LANG_ENGLISH} "Could not download or verify Node.js (SHA-256). Bun will be kept and installation will continue."
  LangString OBS_IMP_TITLE ${LANG_SPANISH} "Importar configuracion"
  LangString OBS_IMP_TITLE ${LANG_ENGLISH} "Import settings"
  LangString OBS_IMP_SUBTITLE ${LANG_SPANISH} "Trae tus ajustes y extensiones desde otro editor compatible."
  LangString OBS_IMP_SUBTITLE ${LANG_ENGLISH} "Bring your settings and extensions from another compatible editor."
  LangString OBS_IMP_LABEL ${LANG_SPANISH} "Editor detectado:"
  LangString OBS_IMP_LABEL ${LANG_ENGLISH} "Detected editor:"
  LangString OBS_IMP_NONE ${LANG_SPANISH} "No importar"
  LangString OBS_IMP_NONE ${LANG_ENGLISH} "Do not import"
  LangString OBS_IMP_SETTINGS ${LANG_SPANISH} "Ajustes, atajos y fragmentos"
  LangString OBS_IMP_SETTINGS ${LANG_ENGLISH} "Settings, keybindings, and snippets"
  LangString OBS_IMP_EXTS ${LANG_SPANISH} "Extensiones"
  LangString OBS_IMP_EXTS ${LANG_ENGLISH} "Extensions"
  LangString OBS_IMP_NOTE ${LANG_SPANISH} "No se copian cuentas ni contrasenas."
  LangString OBS_IMP_NOTE ${LANG_ENGLISH} "Accounts and passwords are not copied."

  Function InitOpciones
    StrCpy $OptMotor "bun"
    StrCpy $OptCopilot "1"
    StrCpy $OptMermaid "1"
    StrCpy $OptImportar ""
    StrCpy $OptImpAjustes "1"
    StrCpy $OptImpExtensiones "1"
    StrCpy $ImpCount 0
    !insertmacro OBS_EDITOR_TABLE OBS_DETECT_EDITOR
    Call BuscarNodeEquipo

    ReadRegStr $0 HKCU "${OBSIDIUM_INST_KEY}" "Motor"
    ${If} $0 == "node"
    ${OrIf} $0 == "bun"
      StrCpy $OptMotor $0
    ${EndIf}
    ReadRegStr $0 HKCU "${OBSIDIUM_INST_KEY}" "Copilot"
    ${If} $0 == "0"
    ${OrIf} $0 == "1"
      StrCpy $OptCopilot $0
    ${EndIf}
    ReadRegStr $0 HKCU "${OBSIDIUM_INST_KEY}" "Mermaid"
    ${If} $0 == "0"
    ${OrIf} $0 == "1"
      StrCpy $OptMermaid $0
    ${EndIf}

    ${GetOptions} $InstallerArgs "/MOTOR=" $0
    ${IfNot} ${Errors}
      ${If} $0 == "node"
        StrCpy $OptMotor "node"
      ${ElseIf} $0 == "bun"
        StrCpy $OptMotor "bun"
      ${EndIf}
    ${EndIf}
    ${GetOptions} $InstallerArgs "/COPILOT=" $0
    ${IfNot} ${Errors}
      ${If} $0 == "0"
      ${OrIf} $0 == "1"
        StrCpy $OptCopilot $0
      ${EndIf}
    ${EndIf}
    ${GetOptions} $InstallerArgs "/MERMAID=" $0
    ${IfNot} ${Errors}
      ${If} $0 == "0"
      ${OrIf} $0 == "1"
        StrCpy $OptMermaid $0
      ${EndIf}
    ${EndIf}
    ${GetOptions} $InstallerArgs "/IMPORTAR=" $0
    ${IfNot} ${Errors}
      ${If} $0 != ""
        !insertmacro OBS_EDITOR_TABLE OBS_MATCH_ID
        ${If} $OptImportar != ""
          StrCpy $OptImpAjustes "1"
          StrCpy $OptImpExtensiones "1"
        ${EndIf}
      ${EndIf}
    ${EndIf}
  FunctionEnd

  ; Prueba en $NodeCand un Node que sea x64 y >= 22.12.0; deja $NodeOk y $NodeVer.
  Function ProbarNode
    Push $0
    Push $1
    StrCpy $NodeOk "0"
    StrCpy $NodeVer ""
    nsExec::ExecToStack /TIMEOUT=10000 '"$NodeCand" -e "const v=process.versions.node.match(/\d+/g);process.stdout.write(process.versions.node);process.exit(/x64/.test(process.arch)&&(v[0]>22||(v[0]==22&&v[1]>=12))?0:1)"'
    Pop $0
    Pop $1
    ${If} $0 == "0"
    ${AndIf} $1 != ""
      StrCpy $NodeOk "1"
      StrCpy $NodeVer $1
    ${EndIf}
    Pop $1
    Pop $0
  FunctionEnd

  ; Busca un Node compatible en el PATH (where.exe) y, si no, en el registro de Node.js.
  Function BuscarNodeEquipo
    StrCpy $NodeEquipo ""
    StrCpy $NodeEquipoVer ""
    nsExec::ExecToStack /TIMEOUT=10000 '"$SYSDIR\where.exe" $$PATH:node.exe'
    Pop $0
    Pop $1
    ${If} $0 == "0"
      StrCpy $NodeOut "$1$\r$\n"
      StrCpy $NodeLine ""
      StrCpy $NodeIdx 0
      ${Do}
        StrCpy $2 $NodeOut 1 $NodeIdx
        ${If} $2 == ""
          ${ExitDo}
        ${EndIf}
        ${If} $2 == "$\r"
        ${OrIf} $2 == "$\n"
          ${If} $NodeLine != ""
            StrCpy $NodeCand $NodeLine
            Call ProbarNode
            ${If} $NodeOk == "1"
              StrCpy $NodeEquipo $NodeCand
              StrCpy $NodeEquipoVer $NodeVer
              ${ExitDo}
            ${EndIf}
          ${EndIf}
          StrCpy $NodeLine ""
        ${Else}
          StrCpy $NodeLine "$NodeLine$2"
        ${EndIf}
        IntOp $NodeIdx $NodeIdx + 1
      ${Loop}
    ${EndIf}
    ${If} $NodeEquipo == ""
      ClearErrors
      ReadRegStr $0 HKLM "SOFTWARE\Node.js" "InstallPath"
      ${IfNot} ${Errors}
      ${AndIf} $0 != ""
        StrCpy $NodeCand "$0\node.exe"
        Call ProbarNode
        ${If} $NodeOk == "1"
          StrCpy $NodeEquipo $NodeCand
          StrCpy $NodeEquipoVer $NodeVer
        ${EndIf}
      ${EndIf}
    ${EndIf}
  FunctionEnd

  Function PageOpciones
    ${If} $PassiveMode = 1
    ${OrIf} $UpdateMode = 1
      Abort
    ${EndIf}

    !insertmacro MUI_HEADER_TEXT "$(OBS_OPT_TITLE)" "$(OBS_OPT_SUBTITLE)"
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
      Abort
    ${EndIf}

    ${NSD_CreateLabel} 0u 0u 100% 12u "$(OBS_MOTOR_LABEL)"
    Pop $0

    ${NSD_CreateRadioButton} 10u 16u 280u 12u "$(OBS_MOTOR_BUN)"
    Pop $CtlBun
    ${NSD_AddStyle} $CtlBun ${WS_GROUP}

    ${If} $NodeEquipo != ""
      StrCpy $0 "$(OBS_MOTOR_NODE_USE) (v$NodeEquipoVer)"
    ${Else}
      StrCpy $0 "$(OBS_MOTOR_NODE)"
    ${EndIf}
    ${NSD_CreateRadioButton} 10u 32u 280u 12u "$0"
    Pop $CtlNode

    ${If} $OptMotor == "node"
      ${NSD_Check} $CtlNode
    ${Else}
      ${NSD_Check} $CtlBun
    ${EndIf}

    ${NSD_CreateLabel} 0u 54u 100% 12u "$(OBS_EXTRA_LABEL)"
    Pop $0

    ${NSD_CreateCheckbox} 10u 70u 280u 12u "$(OBS_COPILOT)"
    Pop $CtlCopilot
    ${NSD_AddStyle} $CtlCopilot ${WS_GROUP}
    ${If} $OptCopilot == "1"
      ${NSD_Check} $CtlCopilot
    ${EndIf}

    ${NSD_CreateCheckbox} 10u 86u 280u 12u "$(OBS_MERMAID)"
    Pop $CtlMermaid
    ${If} $OptMermaid == "1"
      ${NSD_Check} $CtlMermaid
    ${EndIf}

    nsDialogs::Show
  FunctionEnd

  Function PageLeaveOpciones
    ${NSD_GetState} $CtlNode $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $OptMotor "node"
    ${Else}
      StrCpy $OptMotor "bun"
    ${EndIf}

    ${NSD_GetState} $CtlCopilot $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $OptCopilot "1"
    ${Else}
      StrCpy $OptCopilot "0"
    ${EndIf}

    ${NSD_GetState} $CtlMermaid $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $OptMermaid "1"
    ${Else}
      StrCpy $OptMermaid "0"
    ${EndIf}
  FunctionEnd

  Function SyncImportarControles
    ${NSD_GetText} $CtlImportar $1
    StrCpy $OptImportar ""
    !insertmacro OBS_EDITOR_TABLE OBS_MATCH_NAME
    ${If} $OptImportar == ""
      EnableWindow $CtlImpAjustes 0
      EnableWindow $CtlImpExtensiones 0
    ${Else}
      EnableWindow $CtlImpAjustes 1
      EnableWindow $CtlImpExtensiones 1
    ${EndIf}
  FunctionEnd

  Function OnImportarChange
    Pop $0
    Call SyncImportarControles
  FunctionEnd

  Function PageImportar
    ${If} $PassiveMode = 1
    ${OrIf} $UpdateMode = 1
    ${OrIf} ${Silent}
    ${OrIf} $ImpCount = 0
      Abort
    ${EndIf}

    !insertmacro MUI_HEADER_TEXT "$(OBS_IMP_TITLE)" "$(OBS_IMP_SUBTITLE)"
    nsDialogs::Create 1018
    Pop $0
    ${If} $0 == error
      Abort
    ${EndIf}

    ${NSD_CreateLabel} 0u 0u 100% 12u "$(OBS_IMP_LABEL)"
    Pop $0

    ${NSD_CreateDropList} 10u 16u 220u 120u ""
    Pop $CtlImportar
    ${NSD_CB_AddString} $CtlImportar "$(OBS_IMP_NONE)"
    ${NSD_CB_SelectString} $CtlImportar "$(OBS_IMP_NONE)"
    !insertmacro OBS_EDITOR_TABLE OBS_ADD_EDITOR
    ${NSD_OnChange} $CtlImportar OnImportarChange

    ${NSD_CreateCheckbox} 10u 42u 280u 12u "$(OBS_IMP_SETTINGS)"
    Pop $CtlImpAjustes
    ${NSD_AddStyle} $CtlImpAjustes ${WS_GROUP}
    ${If} $OptImpAjustes == "1"
      ${NSD_Check} $CtlImpAjustes
    ${EndIf}

    ${NSD_CreateCheckbox} 10u 58u 280u 12u "$(OBS_IMP_EXTS)"
    Pop $CtlImpExtensiones
    ${If} $OptImpExtensiones == "1"
      ${NSD_Check} $CtlImpExtensiones
    ${EndIf}

    ${NSD_CreateLabel} 0u 84u 100% 12u "$(OBS_IMP_NOTE)"
    Pop $0

    Call SyncImportarControles
    nsDialogs::Show
  FunctionEnd

  Function PageLeaveImportar
    Call SyncImportarControles
    ${NSD_GetState} $CtlImpAjustes $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $OptImpAjustes "1"
    ${Else}
      StrCpy $OptImpAjustes "0"
    ${EndIf}

    ${NSD_GetState} $CtlImpExtensiones $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $OptImpExtensiones "1"
    ${Else}
      StrCpy $OptImpExtensiones "0"
    ${EndIf}
  FunctionEnd
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro OBSIDIUM_MENU "Directory" "%V"
  !insertmacro OBSIDIUM_MENU "Directory\Background" "%V"
  !insertmacro OBSIDIUM_MENU "*" "%1"
  ClearErrors
  FileOpen $0 "${OBSIDIUM_CMD}" w
  ${IfNot} ${Errors}
    FileWrite $0 '@start "" "$INSTDIR\obsidium.exe" %*$\r$\n'
    FileClose $0
  ${EndIf}

  ${If} $OptCopilot != "1"
    RMDir /r "$INSTDIR\out-workbench\extensions\copilot"
  ${EndIf}
  ${If} $OptMermaid != "1"
    RMDir /r "$INSTDIR\out-workbench\extensions\mermaid-markdown-features"
  ${EndIf}

  ${If} $OptMotor == "node"
    ${If} $NodeEquipo != ""
      ClearErrors
      FileOpen $0 "$INSTDIR\node-del-equipo.txt" w
      ${IfNot} ${Errors}
        FileWriteUTF16LE /BOM $0 "$NodeEquipo"
        FileClose $0
      ${EndIf}
      Delete "$INSTDIR\node.exe"
    ${Else}
      Delete "$INSTDIR\node-del-equipo.txt"
      DetailPrint "$(OBS_NODE_DL)"
      InitPluginsDir
      StrCpy $1 "0"
      ClearErrors
      FileOpen $2 "$PLUGINSDIR\get-node.ps1" w
      ${IfNot} ${Errors}
        FileWrite $2 'param([string]$$dst)$\r$\n'
        FileWrite $2 '$$ErrorActionPreference = "Stop"$\r$\n'
        FileWrite $2 '[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12$\r$\n'
        FileWrite $2 'try {$\r$\n'
        FileWrite $2 '(New-Object Net.WebClient).DownloadFile("${NODE_URL}", $$dst)$\r$\n'
        ; Sin Get-FileHash: no carga si el instalador se abre desde PowerShell 7.
        FileWrite $2 '$$file = [IO.File]::OpenRead($$dst)$\r$\n'
        FileWrite $2 '$$hash = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($$file)) -replace "-"$\r$\n'
        FileWrite $2 '$$file.Close()$\r$\n'
        FileWrite $2 'if ($$hash -ne "${NODE_SHA256}") { throw "SHA-256 $$hash" }$\r$\n'
        FileWrite $2 '} catch { [IO.File]::WriteAllText("$$env:TEMP\obsidium-node.log", "$$_"); exit 2 }$\r$\n'
        FileClose $2
        nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\get-node.ps1" "$PLUGINSDIR\node.exe"'
        Pop $0
        ${If} $0 == "0"
        ${AndIf} ${FileExists} "$PLUGINSDIR\node.exe"
          Delete "$INSTDIR\node.exe"
          ClearErrors
          Rename "$PLUGINSDIR\node.exe" "$INSTDIR\node.exe"
          ${If} ${Errors}
            CopyFiles /SILENT "$PLUGINSDIR\node.exe" "$INSTDIR\node.exe"
            Delete "$PLUGINSDIR\node.exe"
          ${EndIf}
          ${If} ${FileExists} "$INSTDIR\node.exe"
            Delete "$INSTDIR\bun.exe"
            StrCpy $1 "1"
          ${EndIf}
        ${EndIf}
      ${EndIf}
      ${If} $1 != "1"
        Delete "$PLUGINSDIR\node.exe"
        StrCpy $OptMotor "bun"
        ${If} ${Silent}
          DetailPrint "$(OBS_NODE_FAIL)"
        ${Else}
          MessageBox MB_ICONEXCLAMATION|MB_OK "$(OBS_NODE_FAIL)" /SD IDOK
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${Else}
    Delete "$INSTDIR\node.exe"
    Delete "$INSTDIR\node-del-equipo.txt"
  ${EndIf}

  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Motor" "$OptMotor"
  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Copilot" "$OptCopilot"
  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Mermaid" "$OptMermaid"
  ${If} $OptImportar != ""
    WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Importar" "$OptImportar|$OptImpAjustes|$OptImpExtensiones"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; Son carpetas nuestras: se quitan enteras para no dejar restos ni mezclar versiones al actualizar.
  RMDir /r "$INSTDIR\out-workbench"
  RMDir /r "$INSTDIR\out-exthost"
  RMDir /r "$INSTDIR\licencias"
  ; Al actualizar se desinstala la version anterior: el menu, el comando y las opciones se quedan.
  ${If} $UpdateMode <> 1
    Delete "$INSTDIR\node.exe"
    Delete "$INSTDIR\node-del-equipo.txt"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "Software\Classes\Directory\shell\Obsidium"
    DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\Obsidium"
    DeleteRegKey HKCU "Software\Classes\*\shell\Obsidium"
    DeleteRegKey HKCU "${OBSIDIUM_INST_KEY}"
    DeleteRegKey /ifempty HKCU "Software\Obsidium"
    Delete "${OBSIDIUM_CMD}"
  ${EndIf}
!macroend
