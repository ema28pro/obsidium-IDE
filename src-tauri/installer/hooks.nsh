; "Abrir con Obsidium" en carpetas y archivos, y el comando `obsidium` en la terminal, solo para este usuario.
; El comando va en WindowsApps, que ya esta en el PATH de cada usuario: asi no hay que modificar el PATH.
!define OBSIDIUM_CMD "$LOCALAPPDATA\Microsoft\WindowsApps\obsidium.cmd"
!define OBSIDIUM_INST_KEY "Software\Obsidium\Instalador"
; Aqui, y no dentro de las macros, vale la carpeta de este archivo.
!define OBSIDIUM_MOTORES "${__FILEDIR__}\motores.ps1"
!define OBSIDIUM_FONDOS "$INSTDIR\out-workbench\out\vs\sessions\services\chatBackground"

!ifndef WS_GROUP
  !define WS_GROUP 0x00020000
!endif

Var OptMotor
Var OptCopilot
Var OptMermaid
Var OptFondos
Var OptImportar
Var OptImpAjustes
Var OptImpExtensiones
Var CtlIncluido
Var CtlNode
Var CtlBun
Var CtlBuscar
Var CtlCopilot
Var CtlMermaid
Var CtlFondos
Var CtlImportar
Var CtlImpAjustes
Var CtlImpExtensiones
Var ImpCount
Var NodeRuta
Var NodeTexto
Var BunRuta
Var BunTexto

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

; `motores.ps1` con el PowerShell de 64 bits: el instalador es de 32. Deja el codigo de salida en $0.
!macro OBSIDIUM_PS ARGS
  nsExec::Exec '"$WINDIR\sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\motores.ps1" ${ARGS}'
  Pop $0
!macroend

; Lee lo que se encontro de un motor y prepara su texto: el que ya hay, el viejo que se actualiza o el que se instala.
!macro OBSIDIUM_LEER_MOTOR ID RUTA TEXTO
  ReadINIStr ${RUTA} "$PLUGINSDIR\motores.ini" "${ID}" "ruta"
  ReadINIStr $0 "$PLUGINSDIR\motores.ini" "${ID}" "version"
  ReadINIStr $1 "$PLUGINSDIR\motores.ini" "${ID}" "vieja"
  ${If} ${RUTA} != ""
    StrCpy ${TEXTO} "$(OBS_USAR_${ID}) ($0)"
  ${ElseIf} $1 != ""
    StrCpy ${TEXTO} "$(OBS_INSTALAR_${ID}). $(OBS_SUSTITUYE) $1"
  ${Else}
    StrCpy ${TEXTO} "$(OBS_INSTALAR_${ID})"
  ${EndIf}
!macroend

; Una opcion de si o no: lo elegido la ultima vez y, por encima, el argumento.
!macro OBSIDIUM_OPCION NOMBRE ARG VAR
  ReadRegStr $0 HKCU "${OBSIDIUM_INST_KEY}" "${NOMBRE}"
  ${If} $0 == "0"
  ${OrIf} $0 == "1"
    StrCpy ${VAR} $0
  ${EndIf}
  ${GetOptions} $InstallerArgs "/${ARG}=" $0
  ${IfNot} ${Errors}
    ${If} $0 == "0"
    ${OrIf} $0 == "1"
      StrCpy ${VAR} $0
    ${EndIf}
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
  LangString OBS_INCLUIDO ${LANG_SPANISH} "Node.js, incluido en este instalador"
  LangString OBS_INCLUIDO ${LANG_ENGLISH} "Node.js, included in this installer"
  LangString OBS_USAR_node ${LANG_SPANISH} "Node.js, el que ya tienes"
  LangString OBS_USAR_node ${LANG_ENGLISH} "Node.js, the one you already have"
  LangString OBS_USAR_bun ${LANG_SPANISH} "Bun, el que ya tienes"
  LangString OBS_USAR_bun ${LANG_ENGLISH} "Bun, the one you already have"
  LangString OBS_INSTALAR_node ${LANG_SPANISH} "Node.js, se instala en Windows (32 MB, pide permiso)"
  LangString OBS_INSTALAR_node ${LANG_ENGLISH} "Node.js, installed on Windows (32 MB, asks for permission)"
  LangString OBS_INSTALAR_bun ${LANG_SPANISH} "Bun, se instala para tu usuario (78 MB)"
  LangString OBS_INSTALAR_bun ${LANG_ENGLISH} "Bun, installed for your user (78 MB)"
  LangString OBS_SUSTITUYE ${LANG_SPANISH} "Sustituye a tu"
  LangString OBS_SUSTITUYE ${LANG_ENGLISH} "Replaces your"
  LangString OBS_BUSCAR ${LANG_SPANISH} "No encuentra tu instalacion? Indica donde esta"
  LangString OBS_BUSCAR ${LANG_ENGLISH} "Can't find your installation? Show us where it is"
  LangString OBS_BUSCAR_FALLO ${LANG_SPANISH} "Ese archivo no sirve. Tiene que ser node.exe (22.12 o mas nuevo) o bun.exe (1.5 o mas nuevo), de 64 bits."
  LangString OBS_BUSCAR_FALLO ${LANG_ENGLISH} "That file will not work. It must be node.exe (22.12 or newer) or bun.exe (1.5 or newer), 64-bit."
  LangString OBS_EXTRA_LABEL ${LANG_SPANISH} "Componentes opcionales:"
  LangString OBS_EXTRA_LABEL ${LANG_ENGLISH} "Optional components:"
  LangString OBS_COPILOT ${LANG_SPANISH} "Chat de Copilot (40 MB)"
  LangString OBS_COPILOT ${LANG_ENGLISH} "Copilot Chat (40 MB)"
  LangString OBS_MERMAID ${LANG_SPANISH} "Diagramas Mermaid (19 MB)"
  LangString OBS_MERMAID ${LANG_ENGLISH} "Mermaid Diagrams (19 MB)"
  !ifdef OBSIDIUM_SIN_INTERNET
    LangString OBS_FONDOS ${LANG_SPANISH} "Fondos animados del chat (19 MB)"
    LangString OBS_FONDOS ${LANG_ENGLISH} "Animated chat backgrounds (19 MB)"
  !else
    LangString OBS_FONDOS ${LANG_SPANISH} "Fondos animados del chat (se descargan, 19 MB)"
    LangString OBS_FONDOS ${LANG_ENGLISH} "Animated chat backgrounds (downloaded, 19 MB)"
  !endif
  LangString OBS_INSTALANDO ${LANG_SPANISH} "Instalando el motor de extensiones:"
  LangString OBS_INSTALANDO ${LANG_ENGLISH} "Installing the extension runtime:"
  LangString OBS_MOTOR_FALLO ${LANG_SPANISH} "Obsidium ya esta instalado, pero no se pudo instalar el motor de extensiones. Las extensiones funcionaran cuando tengas Node.js (nodejs.org) o Bun (bun.sh)."
  LangString OBS_MOTOR_FALLO ${LANG_ENGLISH} "Obsidium is installed, but the extension runtime could not be installed. Extensions will work once you have Node.js (nodejs.org) or Bun (bun.sh)."
  LangString OBS_FONDOS_BAJAR ${LANG_SPANISH} "Descargando los fondos del chat..."
  LangString OBS_FONDOS_BAJAR ${LANG_ENGLISH} "Downloading the chat backgrounds..."
  LangString OBS_FONDOS_FALLO ${LANG_SPANISH} "No se pudieron descargar los fondos animados del chat. Lo demas esta instalado."
  LangString OBS_FONDOS_FALLO ${LANG_ENGLISH} "The animated chat backgrounds could not be downloaded. Everything else is installed."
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
    StrCpy $OptCopilot "1"
    StrCpy $OptMermaid "1"
    StrCpy $OptFondos "0"
    StrCpy $OptImportar ""
    StrCpy $OptImpAjustes "1"
    StrCpy $OptImpExtensiones "1"
    StrCpy $ImpCount 0
    !insertmacro OBS_EDITOR_TABLE OBS_DETECT_EDITOR

    InitPluginsDir
    File "/oname=$PLUGINSDIR\motores.ps1" "${OBSIDIUM_MOTORES}"
    ; El que se uso la ultima vez, o el que se indica con /MOTOR_RUTA=, va antes que los demas.
    ; El nombre no puede empezar por /R, /P, /NS ni /UPDATE: son opciones del instalador y las tomaria por ellas.
    ReadRegStr $2 HKCU "${OBSIDIUM_INST_KEY}" "Ruta"
    ReadRegStr $OptMotor HKCU "${OBSIDIUM_INST_KEY}" "Motor"
    ${GetOptions} $InstallerArgs "/MOTOR_RUTA=" $0
    ${IfNot} ${Errors}
      StrCpy $2 $0
    ${EndIf}
    Call BuscarMotores
    ${GetOptions} $InstallerArgs "/MOTOR=" $0
    ${IfNot} ${Errors}
      StrCpy $OptMotor $0
    ${EndIf}
    !ifdef OBSIDIUM_SIN_INTERNET
      ; Aqui no se descarga nada: uno del equipo solo vale si ya esta.
      Call RutaElegida
      ${If} $1 == ""
        StrCpy $OptMotor "incluido"
      ${EndIf}
    !else
      ${If} $OptMotor != "node"
      ${AndIf} $OptMotor != "bun"
        StrCpy $OptMotor "node"
        ${If} $NodeRuta == ""
        ${AndIf} $BunRuta != ""
          StrCpy $OptMotor "bun"
        ${EndIf}
      ${EndIf}
    !endif

    !insertmacro OBSIDIUM_OPCION "Copilot" "COPILOT" $OptCopilot
    !insertmacro OBSIDIUM_OPCION "Mermaid" "MERMAID" $OptMermaid
    !insertmacro OBSIDIUM_OPCION "Fondos" "FONDOS" $OptFondos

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

  ; Busca de nuevo, primero en $2 si no esta vacio; si sirve, queda elegido.
  Function BuscarMotores
    !insertmacro OBSIDIUM_PS 'buscar "$PLUGINSDIR\motores.ini" "$2"'
    Call LeerMotores
    ${If} $2 != ""
      ${If} $2 == $NodeRuta
        StrCpy $OptMotor "node"
      ${ElseIf} $2 == $BunRuta
        StrCpy $OptMotor "bun"
      ${EndIf}
    ${EndIf}
  FunctionEnd

  Function OnBuscarClick
    Pop $0
    nsDialogs::SelectFileDialog open "" "Node.js, Bun|node.exe;bun.exe"
    Pop $2
    ${If} $2 == ""
      Return
    ${EndIf}
    Call BuscarMotores
    ${If} $2 != $NodeRuta
    ${AndIf} $2 != $BunRuta
      MessageBox MB_ICONEXCLAMATION|MB_OK "$(OBS_BUSCAR_FALLO)"
      Return
    ${EndIf}
    Call MarcarMotor
  FunctionEnd

  Function MarcarMotor
    ${NSD_SetText} $CtlNode "$NodeTexto"
    ${NSD_SetText} $CtlBun "$BunTexto"
    !ifdef OBSIDIUM_SIN_INTERNET
      ; Sin internet solo se puede elegir uno que ya este.
      ${NSD_Uncheck} $CtlIncluido
      EnableWindow $CtlNode 1
      ${If} $NodeRuta == ""
        ${NSD_SetText} $CtlNode "$(OBS_USAR_node)"
        EnableWindow $CtlNode 0
      ${EndIf}
      EnableWindow $CtlBun 1
      ${If} $BunRuta == ""
        ${NSD_SetText} $CtlBun "$(OBS_USAR_bun)"
        EnableWindow $CtlBun 0
      ${EndIf}
    !endif
    ${NSD_Uncheck} $CtlNode
    ${NSD_Uncheck} $CtlBun
    ${If} $OptMotor == "node"
      ${NSD_Check} $CtlNode
    ${ElseIf} $OptMotor == "bun"
      ${NSD_Check} $CtlBun
    ${Else}
      ${NSD_Check} $CtlIncluido
    ${EndIf}
  FunctionEnd

  Function LeerMotores
    !insertmacro OBSIDIUM_LEER_MOTOR node $NodeRuta $NodeTexto
    !insertmacro OBSIDIUM_LEER_MOTOR bun $BunRuta $BunTexto
  FunctionEnd

  ; Deja en $1 la ruta del motor elegido; vacia si hay que instalarlo o es el incluido.
  Function RutaElegida
    StrCpy $1 ""
    ${If} $OptMotor == "node"
      StrCpy $1 $NodeRuta
    ${ElseIf} $OptMotor == "bun"
      StrCpy $1 $BunRuta
    ${EndIf}
  FunctionEnd

  ; Los fondos son del chat: sin el no tienen donde verse.
  Function SyncFondos
    ${NSD_GetState} $CtlCopilot $0
    ${If} $0 == ${BST_CHECKED}
      EnableWindow $CtlFondos 1
    ${Else}
      EnableWindow $CtlFondos 0
    ${EndIf}
  FunctionEnd

  Function OnCopilotClick
    Pop $0
    Call SyncFondos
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

    !ifdef OBSIDIUM_SIN_INTERNET
      ${NSD_CreateRadioButton} 10u 14u 280u 12u "$(OBS_INCLUIDO)"
      Pop $CtlIncluido
      ${NSD_AddStyle} $CtlIncluido ${WS_GROUP}
      ${NSD_CreateRadioButton} 10u 28u 280u 12u ""
      Pop $CtlNode
      ${NSD_CreateRadioButton} 10u 42u 280u 12u ""
      Pop $CtlBun
    !else
      ${NSD_CreateRadioButton} 10u 14u 280u 12u ""
      Pop $CtlNode
      ${NSD_AddStyle} $CtlNode ${WS_GROUP}
      ${NSD_CreateRadioButton} 10u 28u 280u 12u ""
      Pop $CtlBun
    !endif
    Call MarcarMotor

    ${NSD_CreateLink} 10u 57u 280u 10u "$(OBS_BUSCAR)"
    Pop $CtlBuscar
    ${NSD_OnClick} $CtlBuscar OnBuscarClick

    ${NSD_CreateLabel} 0u 74u 100% 12u "$(OBS_EXTRA_LABEL)"
    Pop $0

    ${NSD_CreateCheckbox} 10u 87u 280u 12u "$(OBS_COPILOT)"
    Pop $CtlCopilot
    ${NSD_AddStyle} $CtlCopilot ${WS_GROUP}
    ${If} $OptCopilot == "1"
      ${NSD_Check} $CtlCopilot
    ${EndIf}
    ${NSD_OnClick} $CtlCopilot OnCopilotClick

    ${NSD_CreateCheckbox} 20u 100u 270u 12u "$(OBS_FONDOS)"
    Pop $CtlFondos
    ${If} $OptFondos == "1"
      ${NSD_Check} $CtlFondos
    ${EndIf}
    Call SyncFondos

    ${NSD_CreateCheckbox} 10u 113u 280u 12u "$(OBS_MERMAID)"
    Pop $CtlMermaid
    ${If} $OptMermaid == "1"
      ${NSD_Check} $CtlMermaid
    ${EndIf}

    nsDialogs::Show
  FunctionEnd

  Function PageLeaveOpciones
    StrCpy $OptMotor "incluido"
    ${NSD_GetState} $CtlNode $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $OptMotor "node"
    ${EndIf}
    ${NSD_GetState} $CtlBun $0
    ${If} $0 == ${BST_CHECKED}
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

    ${NSD_GetState} $CtlFondos $0
    ${If} $0 == ${BST_CHECKED}
      StrCpy $OptFondos "1"
    ${Else}
      StrCpy $OptFondos "0"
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

  !ifdef OBSIDIUM_SIN_INTERNET
    ${If} $OptFondos != "1"
    ${OrIf} $OptCopilot != "1"
      RMDir /r "${OBSIDIUM_FONDOS}"
    ${EndIf}
  !else
    ${If} $OptFondos == "1"
    ${AndIf} $OptCopilot == "1"
      DetailPrint "$(OBS_FONDOS_BAJAR)"
      !insertmacro OBSIDIUM_PS 'fondos "${OBSIDIUM_FONDOS}\browser\media"'
      ${If} $0 != "0"
        RMDir /r "${OBSIDIUM_FONDOS}"
        MessageBox MB_ICONEXCLAMATION|MB_OK "$(OBS_FONDOS_FALLO)" /SD IDOK
      ${EndIf}
    ${EndIf}
    ; Versiones anteriores traian el motor aqui.
    Delete "$INSTDIR\node.exe"
    Call RutaElegida
    ${If} $1 == ""
      DetailPrint "$(OBS_INSTALANDO) $OptMotor"
      !insertmacro OBSIDIUM_PS 'instalar "$PLUGINSDIR\motores.ini" $OptMotor'
      Call LeerMotores
    ${EndIf}
  !endif
  Delete "$INSTDIR\bun.exe"
  Delete "$INSTDIR\node-del-equipo.txt"

  ; `motor.txt` dice a Obsidium cual usar. Sin el, el que haya al lado o el que encuentre en el equipo.
  Delete "$INSTDIR\motor.txt"
  Call RutaElegida
  ${If} $1 != ""
    ClearErrors
    FileOpen $0 "$INSTDIR\motor.txt" w
    ${IfNot} ${Errors}
      FileWriteUTF16LE /BOM $0 "$1"
      FileClose $0
      Delete "$INSTDIR\node.exe"
    ${EndIf}
  ${ElseIf} $OptMotor != "incluido"
    MessageBox MB_ICONEXCLAMATION|MB_OK "$(OBS_MOTOR_FALLO)" /SD IDOK
  ${EndIf}

  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Motor" "$OptMotor"
  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Ruta" "$1"
  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Copilot" "$OptCopilot"
  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Mermaid" "$OptMermaid"
  WriteRegStr HKCU "${OBSIDIUM_INST_KEY}" "Fondos" "$OptFondos"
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
    Delete "$INSTDIR\motor.txt"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "Software\Classes\Directory\shell\Obsidium"
    DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\Obsidium"
    DeleteRegKey HKCU "Software\Classes\*\shell\Obsidium"
    DeleteRegKey HKCU "${OBSIDIUM_INST_KEY}"
    DeleteRegKey /ifempty HKCU "Software\Obsidium"
    Delete "${OBSIDIUM_CMD}"
  ${EndIf}
!macroend
