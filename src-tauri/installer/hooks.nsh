; "Abrir con Obsidium" en las carpetas y el comando `obsidium` en la terminal, solo para este usuario.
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
Var CtlBun
Var CtlNode
Var CtlCopilot
Var CtlMermaid

!macro OBSIDIUM_MENU KEY ARG
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium" "" "Abrir con Obsidium"
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium" "Icon" "$INSTDIR\obsidium.exe"
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium\command" "" '"$INSTDIR\obsidium.exe" "${ARG}"'
!macroend

!macro NSIS_HOOK_OPTIONSPAGE
  Page custom PageOpciones PageLeaveOpciones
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

  Function InitOpciones
    StrCpy $OptMotor "bun"
    StrCpy $OptCopilot "1"
    StrCpy $OptMermaid "1"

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

    ${NSD_CreateRadioButton} 10u 32u 280u 12u "$(OBS_MOTOR_NODE)"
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
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro OBSIDIUM_MENU "Directory" "%V"
  !insertmacro OBSIDIUM_MENU "Directory\Background" "%V"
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
  ${Else}
    Delete "$INSTDIR\node.exe"
  ${EndIf}

  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Motor" "$OptMotor"
  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Copilot" "$OptCopilot"
  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Mermaid" "$OptMermaid"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; Son carpetas nuestras: se quitan enteras para no dejar restos ni mezclar versiones al actualizar.
  RMDir /r "$INSTDIR\out-workbench"
  RMDir /r "$INSTDIR\out-exthost"
  RMDir /r "$INSTDIR\licencias"
  ; Al actualizar se desinstala la version anterior: el menu, el comando y las opciones se quedan.
  ${If} $UpdateMode <> 1
    Delete "$INSTDIR\node.exe"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "Software\Classes\Directory\shell\Obsidium"
    DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\Obsidium"
    DeleteRegKey HKCU "${OBSIDIUM_INST_KEY}"
    DeleteRegKey /ifempty HKCU "Software\Obsidium"
    Delete "${OBSIDIUM_CMD}"
  ${EndIf}
!macroend
