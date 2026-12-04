@echo off
rem Compile dans l'environnement développeur de Visual Studio (meshopt est en C++ et cc-rs ne détecte pas toujours les Visual Studio récents).
setlocal
set "VCVARS="
for %%V in (18 2022 2019) do for %%E in (Community Professional Enterprise BuildTools) do (
  if not defined VCVARS if exist "%ProgramFiles%\Microsoft Visual Studio\%%V\%%E\VC\Auxiliary\Build\vcvars64.bat" set "VCVARS=%ProgramFiles%\Microsoft Visual Studio\%%V\%%E\VC\Auxiliary\Build\vcvars64.bat"
  if not defined VCVARS if exist "%ProgramFiles(x86)%\Microsoft Visual Studio\%%V\%%E\VC\Auxiliary\Build\vcvars64.bat" set "VCVARS=%ProgramFiles(x86)%\Microsoft Visual Studio\%%V\%%E\VC\Auxiliary\Build\vcvars64.bat"
)
if defined VCVARS call "%VCVARS%" >nul 2>&1
cargo build --release %*
