// Run `cargo dylint` with rustup's proxies first on `PATH`.
//
// cargo-dylint runs `rustup` itself and builds its lint library with the
// nightly the library pins, which only rustup's `cargo` selects. pnpm runs
// scripts with the workspace toolchain first on `PATH`, ahead of rustup.
//
// The tools `pnpm install:tools` installs go ahead of the proxies, so the
// pinned cargo-dylint and dylint-link win over older copies in Cargo's bin
// directory. Cargo keeps the `PATH` position of that directory.
//
// Without rustup on `PATH`, `cargo-dylint` runs directly.
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'

const TOOLS_BIN_DIR = path.resolve(import.meta.dirname, '../../.config/tools/node_modules/.bin')

const exe = process.platform === 'win32' ? '.exe' : ''

const pathKey = Object.keys(process.env).find((key) => key.toUpperCase() === 'PATH') ?? 'PATH'
const callerPath = process.env[pathKey] ?? ''
const proxies = callerPath
  .split(path.delimiter)
  .find((dir) => path.isAbsolute(dir) && ['rustup', 'cargo'].every((name) => fs.existsSync(path.join(dir, name + exe))))
const searchPath = [
  ...(fs.existsSync(TOOLS_BIN_DIR) ? [TOOLS_BIN_DIR] : []),
  ...(proxies == null ? [] : [proxies]),
  callerPath,
].join(path.delimiter)
const env = { ...process.env, [pathKey]: searchPath }
const args = ['dylint', ...process.argv.slice(2)]

const result = proxies == null
  ? spawnSync('cargo-dylint', args, { stdio: 'inherit', env })
  : spawnSync(path.join(proxies, 'cargo' + exe), args, { stdio: 'inherit', env })
if (result.error?.code === 'ENOENT') {
  process.stderr.write('cargo-dylint is not on PATH. Run `just init` to install it.\n')
  process.exit(1)
}
if (result.error != null) throw result.error
process.exit(result.status ?? 1)
