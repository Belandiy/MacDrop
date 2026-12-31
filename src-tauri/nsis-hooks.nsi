; electron-builder 25 derives this GUID from com.andrey.macdrop.
!define MD_LEGACY_GUID "9ce2a3ff-05ac-556f-8451-30be86a7bed4"
!define MD_LEGACY_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${MD_LEGACY_GUID}"
!define MUI_CUSTOMFUNCTION_GUIINIT MacDropDefaultDirectory
Var LegacyDir

; Called after Tauri's .onInit, before the directory picker. Silent installs
; bypass the GUI, so the pre-install hook reads the registry independently.
Function MacDropDefaultDirectory
  ReadRegStr $LegacyDir HKCU "Software\${MD_LEGACY_GUID}" "InstallLocation"
  ${If} $LegacyDir == "$LOCALAPPDATA\Programs\MacDrop"
  ${AndIf} ${FileExists} "$LegacyDir\Uninstall MacDrop.exe"
  ${AndIf} ${FileExists} "$LegacyDir\resources\app.asar"
    StrCpy $INSTDIR "$LegacyDir"
  ${EndIf}
FunctionEnd

!macro NSIS_HOOK_PREINSTALL
  ReadRegStr $R0 HKLM "${MD_LEGACY_KEY}" "UninstallString"
  ${If} $R0 != ""
    MessageBox MB_ICONSTOP|MB_OK "MacDrop is installed for all users. Uninstall the old MacDrop in Windows Settings first. Keep your app data." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
  ReadRegStr $LegacyDir HKCU "Software\${MD_LEGACY_GUID}" "InstallLocation"
  ReadRegStr $R0 HKCU "${MD_LEGACY_KEY}" "UninstallString"
  ${If} $R0 != ""
  ${OrIf} $LegacyDir != ""
    ; The old uninstaller removes its installation tree. Never invoke it on
    ; a custom folder, a partial install, or an arbitrary registry command.
    ReadRegStr $R1 HKCU "${UNINSTKEY}" "UninstallString"
    ${If} $LegacyDir != "$LOCALAPPDATA\Programs\MacDrop"
    ${OrIf} $R0 != '"$LegacyDir\Uninstall MacDrop.exe" /currentuser'
    ${OrIf} $R1 != ""
    ${OrIfNot} ${FileExists} "$LegacyDir\resources\app.asar"
    ${OrIfNot} ${FileExists} "$LegacyDir\MacDrop.exe"
    ${OrIfNot} ${FileExists} "$LegacyDir\Uninstall MacDrop.exe"
      MessageBox MB_ICONSTOP|MB_OK "A previous MacDrop installation was found. Uninstall the Electron version in Windows Settings first. Keep your app data." /SD IDOK
      SetErrorLevel 1
      Abort
    ${EndIf}
    MessageBox MB_OKCANCEL|MB_ICONQUESTION "Replace the old MacDrop in $LegacyDir? The old program folder will be removed. Settings in AppData will be kept." /SD IDOK IDOK md_replace
    SetErrorLevel 1
    Abort
    md_replace:
    ; Release NSIS's current directory before running electron-builder's
    ; update-mode uninstaller from a private temporary copy.
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    ClearErrors
    CopyFiles /SILENT "$LegacyDir\Uninstall MacDrop.exe" "$PLUGINSDIR"
    IfErrors md_failed
    ExecWait '"$PLUGINSDIR\Uninstall MacDrop.exe" /S /KEEP_APP_DATA /currentuser --updated _?=$LegacyDir' $R0
    IfErrors md_failed
    ReadRegStr $R1 HKCU "${MD_LEGACY_KEY}" "UninstallString"
    ${If} $R0 != 0
    ${OrIf} $R1 != ""
    ${OrIf} ${FileExists} "$LegacyDir\MacDrop.exe"
      md_failed:
      MessageBox MB_ICONSTOP|MB_OK "Close MacDrop in the system tray and retry. The previous installation could not be removed." /SD IDOK
      SetErrorLevel 1
      Abort
    ${EndIf}
    StrCpy $INSTDIR "$LegacyDir"
    SetOutPath "$INSTDIR"
  ${EndIf}
!macroend

; MacDrop NSIS Installer Hooks
; Adds/removes Windows Firewall rules during install/uninstall

!macro NSIS_HOOK_POSTINSTALL
  ; Add firewall rules for MacDrop networking
  nsExec::ExecToLog 'netsh advfirewall firewall add rule name="MacDrop Tauri TCP" dir=in action=allow protocol=TCP localport=52520,52521,8384 description="Allow MacDrop HTTP API (local network file transfer)" profile=private enable=yes'
  nsExec::ExecToLog 'netsh advfirewall firewall add rule name="MacDrop Tauri UDP" dir=in action=allow protocol=UDP localport=8385 description="Allow MacDrop Tauri UDP peer discovery" profile=private enable=yes'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "MacDrop"
  ; Remove firewall rules on uninstall
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="MacDrop Tauri TCP"'
  nsExec::ExecToLog 'netsh advfirewall firewall delete rule name="MacDrop Tauri UDP"'
!macroend
