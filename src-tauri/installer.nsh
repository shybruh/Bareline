; The mic effect lives in Windows, not in the app's folder, so take it off too.
; Not during an update, and only if it was turned on.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    SetRegView 64
    ReadRegStr $R9 HKLM "SOFTWARE\Bareline\Mic" "Endpoint"
    ${If} $R9 != ""
      ExecShellWait "runas" "$INSTDIR\bareline.exe" "--mic-off"
    ${EndIf}
  ${EndIf}
!macroend
