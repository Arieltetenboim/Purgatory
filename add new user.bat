@echo off
setlocal

cd /d "%~dp0"

echo.
echo === PURGATORY - Add Development User ===
echo Rules: 2-32 chars, lowercase a-z, 0-9, _ and .
echo No leading/trailing dot and no consecutive dots.
echo.

rem PURG_USER, not USERNAME: USERNAME is the built-in Windows account name.
set "PURG_USER="
set /p "PURG_USER=Username: "

rem Validate through the environment so the raw input is never spliced into
rem the PowerShell command text.
powershell -NoProfile -Command ^
  "$u=$env:PURG_USER; if ($u -notmatch '^(?!\.)(?!.*\.\.)[a-z0-9_.]{2,32}(?<!\.)$') { exit 1 }"

if errorlevel 1 (
    echo.
    echo ERROR: Invalid username.
    pause
    exit /b 1
)

echo.
echo Creating user "%PURG_USER%"...
echo.

cargo run -p purgatory-server -- --database-add-user --user "%PURG_USER%"

if errorlevel 1 (
    echo.
    echo ERROR: User creation failed.
    pause
    exit /b 1
)

echo.
echo User "%PURG_USER%" created successfully.
pause