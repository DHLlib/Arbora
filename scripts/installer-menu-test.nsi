; Compile the shipping hooks against a disposable registry tree. No shell verbs,
; application binaries, shortcuts or real uninstall entries are installed.
Unicode true
RequestExecutionLevel user
SilentInstall silent
SilentUninstall silent
OutFile "menu-fixture.exe"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"
!include "StrFunc.nsh"
!define FM_TEST
!define FM_CLASSES "Software\FileMindMenuTest-${TEST_ID}\Classes"
!define FM_LEGACY_SETUP "Software\FileMindMenuTest-${TEST_ID}\LegacySetup"
!include "${HOOKS}"
!define UNINSTKEY "Software\FileMindMenuTest-${TEST_ID}\Setup"
!define MAINBINARYNAME "filemind"
Var UpdateMode
!insertmacro NSIS_HOOK_PREFINISHPAGE

Function .onInit
  SetRegView 64
  ; Simulate the GUI maintenance page uninstalling an earlier build.
  ${GetParameters} $0
  ${If} $0 == "/replace"
    Call FileMindRememberMenu
    DeleteRegKey HKCU "${UNINSTKEY}"
    DeleteRegKey HKCU "${FM_FOLDER}"
    DeleteRegKey HKCU "${FM_BACKGROUND}"
    WriteRegStr HKCU "${UNINSTKEY}" "Replaced" "yes"
  ${EndIf}
FunctionEnd

Section
  !insertmacro NSIS_HOOK_PREINSTALL
  SetOutPath "$INSTDIR"
  ; All runs in this isolated test use the same uninstaller. Avoid
  ; overwriting its executable immediately after Windows ran it in place.
  ${IfNot} ${FileExists} "$INSTDIR\remove-fixture.exe"
    ClearErrors
    WriteUninstaller "$INSTDIR\remove-fixture.exe"
    ${If} ${Errors}
      SetErrorLevel 2
      Abort
    ${EndIf}
  ${EndIf}
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" '"$INSTDIR"'
  !insertmacro NSIS_HOOK_POSTINSTALL
SectionEnd

Section "Uninstall"
  SetRegView 64
  StrCpy $UpdateMode 0
  DeleteRegKey HKCU "${UNINSTKEY}"
  !insertmacro NSIS_HOOK_POSTUNINSTALL
SectionEnd
