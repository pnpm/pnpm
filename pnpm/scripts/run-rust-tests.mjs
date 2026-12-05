import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'
import { fileURLToPath, pathToFileURL } from 'node:url'

const TOOLS_BIN_DIR = path.resolve(import.meta.dirname, '../../.config/tools/node_modules/.bin')

// The proxy variables pnpm reads, compared in lower case.
const PROXY_VARIABLES = new Set(['http_proxy', 'https_proxy', 'proxy', 'no_proxy'])

// The flags of `cargo nextest run` that `cargo fetch` takes too.
const FETCH_FLAGS = new Set(['--locked', '--frozen', '--offline'])

/**
 * Run `cargo nextest run` with `args` in an environment that reads no npm or
 * pnpm configuration of the user's and writes nothing to the user's pnpm
 * cache: each run gets its own config and cache directories, removed after
 * it. The tools `pnpm install:tools` installs, cargo-nextest among them, come
 * first on `PATH`. Returns the exit code.
 *
 * pnpm reads the proxy variables as configuration, so the tests run without
 * them, but cargo downloads through them. So `cargo fetch` first downloads
 * every crate the tests build, with the proxy variables kept.
 */
export function runRustTests (args, { spawn = spawnSync, env: parentEnv = process.env } = {}) {
  const configDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-test-config-'))
  const cacheDir = fs.mkdtempSync(path.join(os.tmpdir(), 'pnpm-test-cache-'))
  try {
    const env = Object.fromEntries(Object.entries(parentEnv).filter(([name]) => {
      const lowerName = name.toLowerCase()
      return !lowerName.startsWith('npm_config_') && !lowerName.startsWith('pnpm_config_') && !PROXY_VARIABLES.has(lowerName)
    }))
    const npmrcPath = path.join(configDir, 'npmrc')
    fs.writeFileSync(npmrcPath, '')
    Object.assign(env, {
      PNPM_CONFIG_CI: 'false',
      // Suites that spawn pnpm without the shared command harness would
      // otherwise run the daily update check against the un-isolated state
      // directory: since the command no longer waits for the check, nothing
      // records it, and every such pnpm asks its mock registry for pnpm's
      // `latest`. The tests that cover the notifier turn it back on.
      PNPM_CONFIG_UPDATE_NOTIFIER: 'false',
      PNPM_CONFIG_NPMRC_AUTH_FILE: npmrcPath,
      PNPM_TEST_NPMRC_AUTH_FILE: npmrcPath,
      XDG_CACHE_HOME: cacheDir,
      XDG_CONFIG_HOME: configDir,
    })
    prependToPath(env, TOOLS_BIN_DIR)

    const proxies = Object.entries(parentEnv).filter(([name]) => PROXY_VARIABLES.has(name.toLowerCase()))
    const fetched = spawn('cargo', ['fetch', ...args.filter((arg) => FETCH_FLAGS.has(arg))], {
      env: { ...env, ...Object.fromEntries(proxies) },
      stdio: 'inherit',
    })
    if (fetched.error != null) throw fetched.error
    if (fetched.status !== 0) return fetched.status ?? 1

    const result = spawn('cargo', ['nextest', 'run', ...args], {
      env,
      stdio: 'inherit',
    })
    if (result.error != null) throw result.error
    return result.status ?? 1
  } finally {
    fs.rmSync(configDir, { recursive: true, force: true })
    fs.rmSync(cacheDir, { recursive: true, force: true })
  }
}

function prependToPath (env, dir) {
  // Windows spells the variable `Path`, and a second spelling would leave
  // which one the child reads up to the platform.
  const key = Object.keys(env).find((name) => name.toUpperCase() === 'PATH') ?? 'PATH'
  env[key] = env[key] ? `${dir}${path.delimiter}${env[key]}` : dir
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try {
    process.exitCode = runRustTests(process.argv.slice(2))
  } catch (error) {
    process.stderr.write(`${path.basename(fileURLToPath(import.meta.url))}: ${error.message}\n`)
    process.exitCode = 1
  }
}
