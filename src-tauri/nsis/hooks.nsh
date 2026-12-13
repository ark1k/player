; Music Player NSIS installer hooks (Tauri v2 bundle.windows.nsis.installerHooks).
; ASCII only on purpose: avoids any .nsh encoding issue in the NSIS compiler.
;
; Why: updating (in-app updater or running the setup .exe manually) while
; Music Player is still running used to fail with
;   "Error opening file for writing: ...\music-player.exe"
;   Abort / Retry / Ignore
; because the running process locks its own exe. The Tauri updater spawns
; this installer and then exits the app (std::process::exit in
; tauri-plugin-updater), so there is a race: the installer can reach the
; file-copy step before the old process has fully terminated and released
; the exe. A second race: the user sees the app close, reopens it by hand
; while the installer is still copying, and the fresh instance re-locks
; the exe after any one-shot kill has already run.
;
; v1.0.17 hardening, all before any file is copied:
;   1. Kill loop: taskkill /F /T, then verify with tasklist|findstr that
;      no music-player.exe process remains; repeat up to ~10s. A single
;      taskkill + fixed sleep was not enough.
;   2. Rename the old exe out of the way (music-player.exe.old). Once the
;      rename succeeds the target path is free, and even if the user
;      clicks the shortcut mid-install there is no exe to relaunch and
;      re-lock until the new one has been written. If the rename keeps
;      failing the file is still locked: keep killing/retrying, then ask
;      Retry/Cancel instead of letting the copy step fail halfway and
;      leave a partial install. POSTINSTALL deletes the .old copy.
;   3. Uninstall gets the same kill loop plus a writability probe
;      (FileOpen append) with retries before deleting anything.
; Only this app's exe image name is targeted. The installer itself is
; named "Music.Player_<version>_x64-setup.exe", so it is never matched.
; Core NSIS instructions only (no LogicLib / nsExec dependency): labels
; are prefixed per call site so the expansions never collide.

; Kill music-player.exe and wait until tasklist confirms it is gone.
; $R9 = attempts left. Clobbers $R8/$R9 (callers Push/Pop them).
!macro MP_KILL_AND_WAIT PREFIX
  StrCpy $R9 20
${PREFIX}_kill_loop:
  ExecWait '"$SYSDIR\taskkill.exe" /F /T /IM music-player.exe' $R8
  Sleep 500
  ; findstr exit code 0 = image still listed, 1 = gone.
  ExecWait '"$SYSDIR\cmd.exe" /C tasklist /FI "IMAGENAME eq music-player.exe" /NH | findstr /I /C:"music-player.exe" >nul' $R8
  StrCmp $R8 "0" 0 ${PREFIX}_kill_done
  IntOp $R9 $R9 - 1
  IntCmp $R9 0 ${PREFIX}_kill_done ${PREFIX}_kill_done ${PREFIX}_kill_loop
${PREFIX}_kill_done:
!macroend

!macro NSIS_HOOK_PREINSTALL
  Push $R8
  Push $R9
  DetailPrint "Closing Music Player before installing..."
  !insertmacro MP_KILL_AND_WAIT mp_pre
  ; Fresh install: nothing to rename, nothing can be locked.
  IfFileExists "$INSTDIR\music-player.exe" 0 mp_pre_done
  ; Clear a leftover .old from an interrupted earlier update first;
  ; if it is locked the Rename below fails and we go through retries.
  Delete "$INSTDIR\music-player.exe.old"
  StrCpy $R9 20
mp_pre_rename_loop:
  ClearErrors
  Rename "$INSTDIR\music-player.exe" "$INSTDIR\music-player.exe.old"
  IfErrors 0 mp_pre_done
  ; Still locked (process exiting slowly, or the user just relaunched
  ; the app): kill again and retry the rename, ~10s in total.
  DetailPrint "Waiting for Music Player to close..."
  ExecWait '"$SYSDIR\taskkill.exe" /F /T /IM music-player.exe' $R8
  Sleep 500
  Delete "$INSTDIR\music-player.exe.old"
  IntOp $R9 $R9 - 1
  IntCmp $R9 0 0 0 mp_pre_rename_loop
  ; Still locked after all retries. Ask instead of failing mid-copy
  ; with a half-written install; /SD keeps silent installs from hanging.
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION|MB_DEFBUTTON1 "Music Player is still running and its program file is locked.$\r$\n$\r$\nPlease close Music Player completely (including the system tray icon), then click Retry. Click Cancel to stop the installation; nothing has been changed yet." /SD IDCANCEL IDRETRY mp_pre_retry IDCANCEL mp_pre_abort
mp_pre_retry:
  !insertmacro MP_KILL_AND_WAIT mp_pre2
  StrCpy $R9 20
  Goto mp_pre_rename_loop
mp_pre_abort:
  Pop $R9
  Pop $R8
  Abort "Installation cancelled: Music Player is still running."
mp_pre_done:
  Pop $R9
  Pop $R8
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; The new exe is in place; drop the renamed old one. /REBOOTOK as a
  ; fallback so a stray lock never leaves it behind permanently.
  Delete "$INSTDIR\music-player.exe.old"
  IfFileExists "$INSTDIR\music-player.exe.old" 0 +2
  Delete /REBOOTOK "$INSTDIR\music-player.exe.old"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $R8
  Push $R9
  DetailPrint "Closing Music Player before uninstalling..."
  !insertmacro MP_KILL_AND_WAIT mp_un
  IfFileExists "$INSTDIR\music-player.exe" 0 mp_un_done
  StrCpy $R9 20
mp_un_probe_loop:
  ; Writability probe: opening a running exe for append fails, so a
  ; successful open+close proves the lock is gone. No bytes are
  ; written, the file is left untouched.
  ClearErrors
  FileOpen $R8 "$INSTDIR\music-player.exe" a
  IfErrors mp_un_locked
  FileClose $R8
  Goto mp_un_done
mp_un_locked:
  DetailPrint "Waiting for Music Player to close..."
  ExecWait '"$SYSDIR\taskkill.exe" /F /T /IM music-player.exe' $R8
  Sleep 500
  IntOp $R9 $R9 - 1
  IntCmp $R9 0 0 0 mp_un_probe_loop
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION|MB_DEFBUTTON1 "Music Player is still running and its program file is locked.$\r$\n$\r$\nPlease close Music Player completely (including the system tray icon), then click Retry. Click Cancel to stop uninstalling; nothing has been removed yet." /SD IDCANCEL IDRETRY mp_un_retry IDCANCEL mp_un_abort
mp_un_retry:
  !insertmacro MP_KILL_AND_WAIT mp_un2
  StrCpy $R9 20
  Goto mp_un_probe_loop
mp_un_abort:
  Pop $R9
  Pop $R8
  Abort "Uninstall cancelled: Music Player is still running."
mp_un_done:
  Pop $R9
  Pop $R8
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  Delete "$INSTDIR\music-player.exe.old"
!macroend
