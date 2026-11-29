; Kotoba Windows NSIS installer hooks (Tauri v2)
; Ensures Built-in Local AI processes are stopped on uninstall and removes
; Kotoba's user data + ~11 GB Local AI directory (%LOCALAPPDATA%\kotoba)
; when the user checks "Delete the application data" in the uninstaller.
; Silent in-app updates (/S) never set $DeleteAppDataCheckboxState, so user
; chats and downloaded Local AI weights are always preserved across updates.

!macro NSIS_HOOK_PREUNINSTALL
  ; Stop any running Built-in Local AI server process so files are not locked.
  nsExec::ExecToStack 'taskkill /IM strata-serve.exe /F'
  Pop $0
  Pop $1
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState == 1
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\kotoba"
    RMDir /r "$LOCALAPPDATA\com.kotoba.app"
    RMDir /r "$APPDATA\com.kotoba.app"
  ${EndIf}
!macroend
