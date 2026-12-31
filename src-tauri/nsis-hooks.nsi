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
