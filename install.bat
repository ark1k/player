@echo off
title Music Player - One-click Install
echo ==================================================
echo  Music Player Windows version - One-click Install
echo  This will install what is needed, then build .exe
echo  First run takes a while. Do not close this window.
echo ==================================================
echo.

echo [1/5] Checking winget...
winget --version >nul 2>&1
if errorlevel 1 (
  echo winget not found. Please update "App Installer" in Microsoft Store,
  echo or install it from https://aka.ms/getwinget , then run this file again.
  pause
  exit /b 1
)
echo OK, winget works.
echo.

echo [2/5] Installing Node.js LTS (skipped if already installed)...
winget install -e --id OpenJS.NodeJS.LTS --accept-source-agreements --accept-package-agreements
echo.

echo [3/5] Installing Rust (skipped if already installed)...
winget install -e --id Rustlang.Rustup --accept-source-agreements --accept-package-agreements
echo.

echo [4/5] Installing Visual Studio C++ Build Tools (biggest, takes a while)...
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --quiet --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended" --accept-source-agreements --accept-package-agreements
echo.
echo NOTE: If it asks you to restart the computer, restart once,
echo then double-click this install.bat again to continue.
echo.

echo [5/5] Installing project dependencies and building .exe...
call npm install
if errorlevel 1 (
  echo npm install FAILED. Please screenshot the red error above.
  pause
  exit /b 1
)
call npm run tauri build
if errorlevel 1 (
  echo Build FAILED. Please screenshot the red error above.
  pause
  exit /b 1
)

echo.
echo ==================================================
echo  DONE!
echo  Installer is at:
echo  src-tauri\target\release\bundle\nsis\Music Player_1.0.0_x64-setup.exe
echo  Portable exe is at:
echo  src-tauri\target\release\music-player.exe
echo ==================================================
pause
