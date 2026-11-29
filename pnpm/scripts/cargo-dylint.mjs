// Run `cargo dylint` with rustup's proxies first on `PATH`.
//
// cargo-dylint runs `rustup` itself and builds its lint library with the
// nightly the library pins, which only rustup's `cargo` selects. pnpm runs
// scripts with the workspace toolchain first on `PATH`, ahead of rustup.
//
// Without rustup on `PATH`, `cargo-dylint` runs directly. The one `just init`
// installs brings its own rustup.
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'

const exe = process.platform === 'win32' ? '.exe' : ''

const pathKey = Object.keys(process.env).find((key) => key.toUpperCase() === 'PATH') ?? 'PATH'
const searchPath = process.env[pathKey] ?? ''
const proxies = searchPath
  .split(path.delimiter)
  .find((dir) => path.isAbsolute(dir) && ['rustup', 'cargo'].every((name) => fs.existsSync(path.join(dir, name + exe))))
const args = ['dylint', ...process.argv.slice(2)]

const result = proxies == null
  ? spawnSync('cargo-dylint', args, { stdio: 'inherit' })
  : spawnSync(path.join(proxies, 'cargo' + exe), args, {
    stdio: 'inherit',
    env: { ...process.env, [pathKey]: [proxies, searchPath].join(path.delimiter) },
  })
if (result.error?.code === 'ENOENT') {
  process.stderr.write('cargo-dylint is not on PATH. Run `just init` to install it.\n')
  process.exit(1)
}
if (result.error != null) throw result.error
process.exit(result.status ?? 1)
