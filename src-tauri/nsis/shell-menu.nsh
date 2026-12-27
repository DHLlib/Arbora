; Arbora's per-user NSIS installer. Keep the FileMind keys for compatibility.
; The test harness substitutes an isolated prefix outside Explorer's Classes.
!ifndef FM_CLASSES
  !define FM_CLASSES "Software\Classes"
!endif
!define FM_FOLDER "${FM_CLASSES}\Directory\shell\FileMind.OpenFolder"
!define FM_BACKGROUND "${FM_CLASSES}\Directory\Background\shell\FileMind.OpenFolder"
!define FM_OWNER "com.filemind.desktop.open-folder"
!define FM_LABEL "用 Arbora 打开"
!define FM_LEGACY_LABEL "用 FileMind 打开"
!ifndef FM_LEGACY_SETUP
  !define FM_LEGACY_SETUP "Software\Microsoft\Windows\CurrentVersion\Uninstall\FileMind"
!endif
!define MUI_CUSTOMFUNCTION_GUIINIT FileMindRememberMenu
${StrRep}
${UnStrRep}

Var FmWantMenu
Var FmPreviousExe
Var FmExe
Var FmOwner
Var FmCommand
Var FmLabel
Var FmIcon
Var FmAllowed

; Check ownership as well as the executable. A portable copy or another
; application may have taken over either verb since the last installation.
!macro FmRead KEY
  ReadRegStr $FmOwner HKCU "${KEY}" "FileMindOwner"
  ReadRegStr $FmCommand HKCU "${KEY}\command" ""
  ReadRegStr $FmLabel HKCU "${KEY}" ""
!macroend

!macro FmRememberVerb KEY ARG
  !insertmacro FmRead "${KEY}"
  ${If} $FmOwner == "${FM_OWNER}"
  ${AndIf} $FmCommand == '"$FmPreviousExe" --open-folder "${ARG}"'
    StrCpy $FmWantMenu "yes"
  ${EndIf}
!macroend

; Tauri inserts this hook after defining UNINSTKEY and MAINBINARYNAME.
; Capture before the maintenance page can remove the old version. All state
; is local to this installer invocation, including the explicit "off" case.
!macro NSIS_HOOK_PREFINISHPAGE
  Function FileMindRememberMenu
    StrCpy $FmWantMenu "yes"
    ReadRegStr $FmPreviousExe HKCU "${UNINSTKEY}" "InstallLocation"
    ; Tauri derives the uninstall key from the display name. Read the
    ; previous name only on the first Arbora install. Never change its key.
    ${If} $FmPreviousExe == ""
      ReadRegStr $FmPreviousExe HKCU "${FM_LEGACY_SETUP}" "InstallLocation"
    ${EndIf}
    ${If} $FmPreviousExe != ""
      StrCpy $FmWantMenu "no"
      ; Tauri quotes its InstallLocation value.
      ${StrRep} $FmPreviousExe $FmPreviousExe '"' ""
      ${StrRep} $FmPreviousExe "$FmPreviousExe\${MAINBINARYNAME}.exe" "%" "%%"
      !insertmacro FmRememberVerb "${FM_FOLDER}" "%1"
      !insertmacro FmRememberVerb "${FM_BACKGROUND}" "%V"
    ${EndIf}
    ClearErrors
  FunctionEnd
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; Silent installs do not create an installer GUI.
  ${If} $FmWantMenu == ""
    Call FileMindRememberMenu
  ${EndIf}
!macroend

; Only absent keys or intact entries from this installation may be written.
; Empty, malformed and inaccessible keys are not equivalent to absent keys.
!macro FmCheckVerb KEY ARG
  System::Call 'advapi32::RegOpenKeyExW(p 0x80000001, w "${KEY}", i 0, i 0x20119, *p.r1) i.r0'
  ${If} $0 == 0
    System::Call 'advapi32::RegCloseKey(p r1)'
    !insertmacro FmRead "${KEY}"
    ${If} $FmOwner != "${FM_OWNER}"
      StrCpy $FmAllowed "no"
    ${ElseIf} $FmLabel != "${FM_LABEL}"
    ${AndIf} $FmLabel != "${FM_LEGACY_LABEL}"
      StrCpy $FmAllowed "no"
    ${ElseIf} $FmCommand != '"$FmPreviousExe" --open-folder "${ARG}"'
    ${AndIf} $FmCommand != '"$FmExe" --open-folder "${ARG}"'
      StrCpy $FmAllowed "no"
    ${EndIf}
  ${ElseIf} $0 != 2
  ${AndIf} $0 != 3
    StrCpy $FmAllowed "no"
  ${EndIf}
!macroend

!macro FmWriteVerb KEY ARG
  WriteRegStr HKCU "${KEY}" "FileMindOwner" "${FM_OWNER}"
  WriteRegStr HKCU "${KEY}" "" "${FM_LABEL}"
  ; Icon is a literal resource location. Only commands escape '%' placeholders.
  WriteRegStr HKCU "${KEY}" "Icon" '"$INSTDIR\${MAINBINARYNAME}.exe",0'
  WriteRegStr HKCU "${KEY}\command" "" '"$FmExe" --open-folder "${ARG}"'
!macroend

!macro FmNotify
  !ifndef FM_TEST
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0x2000, p 0, p 0)'
  !endif
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${If} $FmWantMenu == "yes"
    Push $0
    Push $1
    ${StrRep} $FmExe "$INSTDIR\${MAINBINARYNAME}.exe" "%" "%%"
    StrCpy $FmAllowed "yes"
    !insertmacro FmCheckVerb "${FM_FOLDER}" "%1"
    !insertmacro FmCheckVerb "${FM_BACKGROUND}" "%V"
    ${If} $FmAllowed == "yes"
      ClearErrors
      !insertmacro FmWriteVerb "${FM_FOLDER}" "%1"
      !insertmacro FmWriteVerb "${FM_BACKGROUND}" "%V"
      ${If} ${Errors}
        DetailPrint "Arbora could not complete Explorer menu setup. Check Settings."
      ${EndIf}
      !insertmacro FmNotify
    ${Else}
      DetailPrint "Arbora preserved existing Explorer menu entries."
    ${EndIf}
    Pop $1
    Pop $0
    ClearErrors
  ${EndIf}
!macroend

!macro FmRemoveVerb KEY ARG
  !insertmacro FmRead "${KEY}"
  ${If} $FmOwner == "${FM_OWNER}"
  ${AndIf} $FmCommand == '"$FmExe" --open-folder "${ARG}"'
    DeleteRegValue HKCU "${KEY}\command" ""
    DeleteRegKey /ifempty HKCU "${KEY}\command"
    ${If} $FmLabel == "${FM_LABEL}"
      DeleteRegValue HKCU "${KEY}" ""
    ${EndIf}
    ReadRegStr $FmIcon HKCU "${KEY}" "Icon"
    ${If} $FmIcon == '"$INSTDIR\${MAINBINARYNAME}.exe",0'
      DeleteRegValue HKCU "${KEY}" "Icon"
    ${EndIf}
    DeleteRegValue HKCU "${KEY}" "FileMindOwner"
    DeleteRegKey /ifempty HKCU "${KEY}"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; A cancelled uninstall must leave both menus intact.
  ${If} $UpdateMode != 1
    ${UnStrRep} $FmExe "$INSTDIR\${MAINBINARYNAME}.exe" "%" "%%"
    !insertmacro FmRemoveVerb "${FM_FOLDER}" "%1"
    !insertmacro FmRemoveVerb "${FM_BACKGROUND}" "%V"
    !insertmacro FmNotify
    ClearErrors
  ${EndIf}
!macroend
