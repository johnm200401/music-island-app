@echo off
setlocal
cd /d "%~dp0"

echo [1/2] Checking MSVC build environment...
where link.exe >nul 2>&1
if errorlevel 1 (
    set "VCVARS="
    for %%E in (Community Professional Enterprise BuildTools) do (
        if exist "C:\Program Files\Microsoft Visual Studio\2022\%%E\VC\Auxiliary\Build\vcvars64.bat" (
            set "VCVARS=C:\Program Files\Microsoft Visual Studio\2022\%%E\VC\Auxiliary\Build\vcvars64.bat"
            goto :found_vs
        )
    )
    for %%E in (Community Professional Enterprise BuildTools) do (
        if exist "C:\Program Files (x86)\Microsoft Visual Studio\2022\%%E\VC\Auxiliary\Build\vcvars64.bat" (
            set "VCVARS=C:\Program Files (x86)\Microsoft Visual Studio\2022\%%E\VC\Auxiliary\Build\vcvars64.bat"
            goto :found_vs
        )
    )
    echo [ERROR] Visual Studio 2022 vcvars64.bat not found.
    pause
    exit /b 1
)

:found_vs
if defined VCVARS (
    call "%VCVARS%"
    if errorlevel 1 (
        echo [ERROR] Failed to initialize MSVC environment.
        pause
        exit /b 1
    )
)

echo.
echo [2/2] Building Music Island...
rem Keep the Windows user name out of the program (cargo paths in error texts).
set "CARGO_ENCODED_RUSTFLAGS=--remap-path-prefix=%USERPROFILE%\.cargo=cargo"
call npm run tauri build
if errorlevel 1 (
    echo.
    echo [ERROR] Build failed. See messages above.
    pause
    exit /b 1
)

echo.
echo ============================================================
echo Build succeeded!
echo   Installer folder : src-tauri\target\release\bundle\nsis
echo   Standalone exe   : src-tauri\target\release\music-island.exe
echo ============================================================
echo.
explorer "src-tauri\target\release\bundle\nsis"
pause
