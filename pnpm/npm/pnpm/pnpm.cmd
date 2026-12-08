@REM What a Windows bin shim reaches while ./pnpm is still the placeholder: the
@REM shim runs the extensionless ./pnpm, which cmd.exe resolves to this file.
@REM Once install.js has put pnpm.exe beside it, cmd.exe resolves to that first.
@REM
@REM The last line ends the batch context before Node.js starts, as pnpm's own
@REM shim does, so Ctrl+C does not end in "Terminate batch job (Y/N)?".
@SETLOCAL
@WHERE node >NUL 2>NUL || (
  ECHO pnpm's native binary was not installed, and there is no Node.js to run pnpm without it. 1>&2
  ECHO Reinstall pnpm with build scripts enabled: allow-list pnpm's build under pnpm or Bun, or drop --ignore-scripts. 1>&2
  EXIT /b 1
)
@SET "_PNPM_RESTORE_TITLE="
@SETLOCAL EnableDelayedExpansion
@SET "_PNPM_CMDLINE=!CMDCMDLINE:/c=!"
@IF "!_PNPM_CMDLINE!"=="!CMDCMDLINE!" (ENDLOCAL & SET "_PNPM_RESTORE_TITLE=1") ELSE ENDLOCAL
@GOTO #_undefined_# 2>NUL || (IF "%_PNPM_RESTORE_TITLE%"=="1" TITLE %COMSPEC%) & node "%~dp0bin\pnpm.mjs" %*
