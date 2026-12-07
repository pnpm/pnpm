@REM What a Windows bin shim reaches while ./pnpm is still the placeholder: the
@REM shim runs the extensionless ./pnpm, which cmd.exe resolves to this file.
@REM Once install.js has put pnpm.exe beside it, cmd.exe resolves to that first.
@WHERE node >NUL 2>NUL || (
  ECHO pnpm's native binary was not installed, and there is no Node.js to run pnpm without it. 1>&2
  ECHO Reinstall pnpm with build scripts enabled: allow-list pnpm's build under pnpm or Bun, or drop --ignore-scripts. 1>&2
  EXIT /b 1
)
@node "%~dp0bin\pnpm.mjs" %*
