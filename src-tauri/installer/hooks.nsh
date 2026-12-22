; "Abrir con Obsidium" en las carpetas y el comando `obsidium` en la terminal, solo para este usuario.
; El comando va en WindowsApps, que ya esta en el PATH de cada usuario: asi no hay que modificar el PATH.
!define OBSIDIUM_CMD "$LOCALAPPDATA\Microsoft\WindowsApps\obsidium.cmd"

!macro OBSIDIUM_MENU KEY ARG
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium" "" "Abrir con Obsidium"
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium" "Icon" "$INSTDIR\obsidium.exe"
  WriteRegStr HKCU "Software\Classes\${KEY}\shell\Obsidium\command" "" '"$INSTDIR\obsidium.exe" "${ARG}"'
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
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; Al actualizar se desinstala la version anterior: el menu y el comando se quedan.
  ${If} $UpdateMode <> 1
    DeleteRegKey HKCU "Software\Classes\Directory\shell\Obsidium"
    DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\Obsidium"
    Delete "${OBSIDIUM_CMD}"
  ${EndIf}
!macroend
