; Music Player NSIS installer hooks (Tauri v2 bundle.windows.nsis.installerHooks).
; ASCII only on purpose: avoids any .nsh encoding issue in the NSIS compiler.
;
; Why: updating (in-app updater or running the setup .exe manually) while
; Music Player is still running used to fail with
;   "Error opening file for writing: ...\music-player.exe"
;   Abort / Retry / Ignore
; because the running process locks its own exe. The Tauri updater spawns
; this installer and then exits the app, so there is a race: the installer
; can reach the file-copy step before the old process has fully terminated
; and released the exe. Closing the app here, before any file is copied,
; and waiting briefly for the file lock to clear makes the update succeed
; without the user ever needing Task Manager.
; Only this app's exe image name is targeted. The installer itself is named
; "Music.Player_<version>_x64-setup.exe", so it is never matched.

!macro NSIS_HOOK_PREINSTALL
  DetailPrint "Closing Music Player before installing..."
  ExecWait '"$SYSDIR\taskkill.exe" /F /IM music-player.exe' $0
  Sleep 800
  ; Second pass in case the process was still shutting down (mini-player
  ; window / tray keep the same single process alive), then wait for the
  ; exe file lock to be released before copying files.
  ExecWait '"$SYSDIR\taskkill.exe" /F /IM music-player.exe' $0
  Sleep 500
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DetailPrint "Closing Music Player before uninstalling..."
  ExecWait '"$SYSDIR\taskkill.exe" /F /IM music-player.exe' $0
  Sleep 800
!macroend
