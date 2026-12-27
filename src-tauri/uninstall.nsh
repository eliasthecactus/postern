; Gives the links of a Secret Server's website back when Postern leaves, see src/links.rs. Not when it only makes room
; for a newer version of itself.
!macro NSIS_HOOK_POSTUNINSTALL
  Push $0
  ReadRegStr $0 HKCU "Software\Classes\sslauncher\shell\open\command" ""
  ${If} $UpdateMode <> 1
  ${AndIf} $0 == '"$INSTDIR\${MAINBINARYNAME}.exe" "%1"'
    ReadRegStr $0 HKCU "Software\Classes\sslauncher" "Before Postern"
    ${If} $0 == ""
      DeleteRegKey HKCU "Software\Classes\sslauncher"
    ${Else}
      WriteRegStr HKCU "Software\Classes\sslauncher\shell\open\command" "" $0
      DeleteRegValue HKCU "Software\Classes\sslauncher" "Before Postern"
    ${EndIf}
  ${EndIf}
  Pop $0
!macroend
