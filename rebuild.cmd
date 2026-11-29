@echo off
chcp 65001 >nul
cd /d "%~dp0"
set "CARGO_HOME_EFF=%CARGO_HOME%"
if "%CARGO_HOME_EFF%"=="" set "CARGO_HOME_EFF=%USERPROFILE%\.cargo"
set "REMAP_FLAGS=--remap-path-scope=all --remap-path-prefix=%CARGO_HOME_EFF%=/cargo --remap-path-prefix=%USERPROFILE%=/user --remap-path-prefix=%CD%=/src --remap-path-prefix=target=/target"
if not "%CARGO_TARGET_DIR%"=="" set "REMAP_FLAGS=%REMAP_FLAGS% --remap-path-prefix=%CARGO_TARGET_DIR%=/target"
if not "%RUSTUP_HOME%"=="" set "REMAP_FLAGS=%REMAP_FLAGS% --remap-path-prefix=%RUSTUP_HOME%=/rustup"
set "RUSTFLAGS=-C link-self-contained=yes -C link-arg=-Wl,--gc-sections -C link-arg=-Wl,-O1 %REMAP_FLAGS%"
cargo build --release
if errorlevel 1 (
    echo Ошибка сборки!
    pause
    exit /b 1
)
echo Готово: target\release\ShaurMeaw.exe
pause
