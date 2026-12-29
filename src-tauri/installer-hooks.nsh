Var DeleteProgravityData

!macro NSIS_HOOK_PREUNINSTALL
  ; Use the link-safe remover for the old AppData folders too.
  StrCpy $DeleteProgravityData $DeleteAppDataCheckboxState
  StrCpy $DeleteAppDataCheckboxState 0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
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
        Call un.RemoveProgravityData
      ${EndIf}
      ${If} $APPDATA != ""
        Push "$APPDATA\${BUNDLEID}"
        Call un.RemoveProgravityData
        Push "$APPDATA\com.geminionsteroids.app"
        Call un.RemoveProgravityData
      ${EndIf}
      ${If} $LOCALAPPDATA != ""
        Push "$LOCALAPPDATA\${BUNDLEID}"
        Call un.RemoveProgravityData
        Push "$LOCALAPPDATA\com.geminionsteroids.app"
        Call un.RemoveProgravityData
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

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
    SetFileAttributes "$0" NORMAL
    Delete "$0"
    ${If} ${FileExists} "$0"
      Sleep 150
      Delete "$0"
    ${EndIf}
    ${If} ${FileExists} "$0"
      Sleep 300
      Delete "$0"
    ${EndIf}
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
  ${If} $1 == 0
    Sleep 150
    System::Call 'kernel32::RemoveDirectoryW(w r0) i .r1'
  ${EndIf}
  ${If} $1 == 0
    Sleep 300
    System::Call 'kernel32::RemoveDirectoryW(w r0) i .r1'
  ${EndIf}
done:
  Pop $3
  Pop $2
  Pop $1
  Pop $0
FunctionEnd
