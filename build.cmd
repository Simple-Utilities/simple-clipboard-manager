@echo off
rem Builds the two programs, then the setup file that contains them.
cd /d "%~dp0"
rem Keeps the path of your user folder out of the programs.
if not defined CARGO_HOME set "CARGO_HOME=%USERPROFILE%\.cargo"
set "CARGO_ENCODED_RUSTFLAGS=--remap-path-prefix=%CARGO_HOME%=cargo"
cargo build --release -p simple-clipboard-manager -p simple-clipboard-manager-helper || exit /b 1
cargo build --release -p simple-clipboard-manager-setup || exit /b 1
echo.
echo Setup file: %~dp0target\release\simple-clipboard-manager-setup.exe
