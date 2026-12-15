@REM What a Windows bin shim reaches while ./pnpr is still the placeholder: the
@REM shim runs the extensionless ./pnpr, which cmd.exe resolves to this file.
@REM Once ../install.js has put pnpr.exe beside it, cmd.exe resolves to that first.
@REM
@REM The last line ends the batch context before Node.js starts, as pnpm.cmd
@REM does, so Ctrl+C does not end in "Terminate batch job (Y/N)?".
@SETLOCAL
@WHERE node >NUL 2>NUL || (
  ECHO pnpr's native binary was not installed, and Node.js is not on PATH. 1>&2
  EXIT /b 1
)
@SET "_PNPR_RESTORE_TITLE="
@SETLOCAL EnableDelayedExpansion
@SET "_PNPR_CMDLINE=!CMDCMDLINE:/c=!"
@IF "!_PNPR_CMDLINE!"=="!CMDCMDLINE!" (ENDLOCAL & SET "_PNPR_RESTORE_TITLE=1") ELSE ENDLOCAL
@GOTO #_undefined_# 2>NUL || (IF "%_PNPR_RESTORE_TITLE%"=="1" TITLE %COMSPEC%) & node "%~dp0pnpr.mjs" %*
