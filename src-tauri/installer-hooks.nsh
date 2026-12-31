Var DeleteProgravityData
Var Stage
Var Updating

; Extract first so a cancelled or incomplete install never takes the working CLI away.
!macro NSIS_HOOK_PREINSTALL
  AllowSkipFiles off
  ; A CLI about to launch the tray waits. Windows removes the marker on exit, even on abort.
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\.progravity-updating", i 0x10000, i 0, p 0, i 1, i 0x04000000, p 0) p .r1'
  StrCpy $Updating $1
  StrCmp $Updating -1 failStage
  ClearErrors
  GetTempFileName $Stage "$INSTDIR"
  IfErrors failStage
  Delete "$Stage"
  CreateDirectory "$Stage\licenses"
  CreateDirectory "$Stage\bin"
  SetOutPath "$Stage"
  IfErrors failStage ready
failStage:
  SetErrorLevel 1
  Abort
ready:
!macroend

!macro InstallPart path
  System::Call 'kernel32::MoveFileExW(w "$Stage\${path}", w "$INSTDIR\${path}", i 1) i .r1'
  StrCmp $1 0 installFailed
!macroend

!macro NSIS_HOOK_POSTINSTALL
  SetOutPath "$INSTDIR"
  Delete "$INSTDIR\progravity-cli.old-ns?????.tmp.exe"
  IfFileExists "$Stage\progravity-cli.exe" 0 installFailed
  ; Windows allows renaming a mapped executable, even with several clients.
  ${GetFileName} "$Stage" $0
  StrCpy $0 "$INSTDIR\progravity-cli.old-$0.exe"
  IfFileExists "$INSTDIR\progravity-cli.exe" 0 putCli
  ClearErrors
  Rename "$INSTDIR\progravity-cli.exe" "$0"
  IfErrors installFailed
putCli:
  ClearErrors
  Rename "$Stage\progravity-cli.exe" "$INSTDIR\progravity-cli.exe"
  IfErrors 0 putApp
  Rename "$0" "$INSTDIR\progravity-cli.exe"
  Goto installFailed
putApp:
  Delete "$0"
  !insertmacro InstallPart "progravity.exe"
  !insertmacro InstallPart "bin\cloudflared.exe"
  !insertmacro InstallPart "licenses\LICENSE.txt"
  !insertmacro InstallPart "licenses\THIRD-PARTY-NOTICES.txt"
  !insertmacro InstallPart "licenses\gemma4-NOTICE.txt"
  !insertmacro InstallPart "licenses\gemma4-LICENSE.txt"
  RMDir "$Stage\licenses"
  RMDir "$Stage\bin"
  RMDir "$Stage"
  Goto installed
installFailed:
  Delete "$Stage\progravity.exe"
  Delete "$Stage\progravity-cli.exe"
  Delete "$Stage\bin\cloudflared.exe"
  Delete "$Stage\licenses\*.txt"
  RMDir "$Stage\licenses"
  RMDir "$Stage\bin"
  RMDir "$Stage"
  MessageBox MB_ICONSTOP "Could not update Progravity in $INSTDIR. Close other apps using it and try again." /SD IDOK
  SetErrorLevel 1
  Abort
installed:
  System::Call 'kernel32::CloseHandle(p $Updating)'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Use the link-safe remover for the old AppData folders too.
  StrCpy $DeleteProgravityData $DeleteAppDataCheckboxState
  StrCpy $DeleteAppDataCheckboxState 0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ; The normal Delete leaves mapped images behind. Move them out of the installation.
    FindFirst $1 $2 "$INSTDIR\progravity-cli.old-ns?????.tmp.exe"
    ${DoWhile} $2 != ""
      Push "$INSTDIR\$2"
      Call un.RetireCli
      FindNext $1 $2
    ${Loop}
    FindClose $1
    IfFileExists "$INSTDIR\progravity-cli.exe" 0 +3
    Push "$INSTDIR\progravity-cli.exe"
    Call un.RetireCli
    RMDir "$INSTDIR"
    ReadRegStr $0 HKCU "Software\Classes\progravity-chat\shell\open\command" ""
    ${If} $0 == "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"--open-chat=%1$\""
      DeleteRegKey HKCU "Software\Classes\progravity-chat"
      DeleteRegKey HKCU "Software\Classes\AppUserModelId\${BUNDLEID}"
    ${EndIf}
    ${If} $DeleteProgravityData = 1
      ; Windows' own toast settings for this app (on or off, banner, sound).
      DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\${BUNDLEID}"
      ; Another copy (a dev build or a second install) may own progravity-chat, but an identity
      ; whose icon is in the data folder deleted below is this data's. The chat link stays.
      ReadRegStr $0 HKCU "Software\Classes\AppUserModelId\${BUNDLEID}" "IconUri"
      ${If} $0 == "$PROFILE\.progravity\notification-icon.png"
        DeleteRegKey HKCU "Software\Classes\AppUserModelId\${BUNDLEID}"
      ${EndIf}
      DeleteRegKey HKCU "${MANUPRODUCTKEY}"
      DeleteRegKey /ifempty HKCU "${MANUKEY}"
      SetShellVarContext current
      ${If} $PROFILE != ""
        Push "$PROFILE\.progravity"
        Call un.RemoveTree
      ${EndIf}
      ${If} $APPDATA != ""
        Push "$APPDATA\${BUNDLEID}"
        Call un.RemoveTree
        Push "$APPDATA\com.geminionsteroids.app"
        Call un.RemoveTree
      ${EndIf}
      ${If} $LOCALAPPDATA != ""
        Push "$LOCALAPPDATA\${BUNDLEID}"
        Call un.RemoveTree
        Push "$LOCALAPPDATA\com.geminionsteroids.app"
        Call un.RemoveTree
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

Function un.RetireCli
  Pop $0
  ClearErrors
  Delete "$0"
  IfErrors 0 retired
  GetTempFileName $3
  IfErrors failed
  Delete "$3"
  ClearErrors
  Rename "$0" "$3"
  IfErrors failed
  Delete /REBOOTOK "$3"
  Return
failed:
  MessageBox MB_ICONEXCLAMATION "Close other apps and remove $0." /SD IDOK
  SetErrorLevel 1
retired:
FunctionEnd

; Retry a whole tree, including a WebView profile still closing.
Function un.RemoveTree
  Pop $0
  StrCpy $4 40
  StrCpy $0 "\\?\$0"
  ${Do}
    Push "$0"
    Call un.RemoveProgravityData
    System::Call 'kernel32::GetFileAttributesW(w r0) i .r1 ?e'
    Pop $2
    ${If} $1 = -1
      ${If} $2 = 2
      ${OrIf} $2 = 3
        Return
      ${EndIf}
    ${EndIf}
    Sleep 250
    IntOp $4 $4 - 1
  ${LoopUntil} $4 = 0
  StrCpy $0 $0 "" 4
  MessageBox MB_ICONEXCLAMATION "Some Progravity data remains. Close other programs and remove $0." /SD IDOK
  SetErrorLevel 1
FunctionEnd

; NSIS RMDir /r follows directory junctions. Remove directory links without enumerating them.
Function un.RemoveProgravityData
  Exch $0
  Push $1
  Push $2
  Push $3
  System::Call 'kernel32::GetFileAttributesW(w r0) i .r1'
  ${If} $1 == -1
    Goto done
  ${EndIf}
  IntOp $2 $1 & 0x10
  ${If} $2 == 0
    IntOp $2 $1 & 0x400
    ${If} $2 == 0
      System::Call 'kernel32::SetFileAttributesW(w r0, i 0x80)'
    ${EndIf}
    System::Call 'kernel32::DeleteFileW(w r0)'
    Goto done
  ${EndIf}
  IntOp $2 $1 & 0x400
  ${If} $2 == 0
    ClearErrors
    FindFirst $2 $3 "$0\*"
    ${IfNot} ${Errors}
      ${Do}
        ${If} $3 != "."
        ${AndIf} $3 != ".."
          Push "$0\$3"
          Call un.RemoveProgravityData
        ${EndIf}
        ClearErrors
        FindNext $2 $3
      ${LoopUntil} ${Errors}
      FindClose $2
    ${EndIf}
  ${EndIf}
  System::Call 'kernel32::RemoveDirectoryW(w r0) i .r1'
done:
  Pop $3
  Pop $2
  Pop $1
  Pop $0
FunctionEnd
