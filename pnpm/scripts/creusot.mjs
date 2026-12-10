// Run `cargo creusot` on every workspace member that takes `creusot-std`
// under `[target.'cfg(creusot)'.dependencies]`, one member at a time.
// Arguments go to each run, so `--no-cache` and `--replay` work as they do
// on `cargo creusot` itself.
//
// A run fails unless it proved every Coma file it generated for the member,
// since `cargo creusot` exits 0 when why3find cannot read the files.
//
// A run also fails when rustc warns about a crate it builds, the one lint
// check the code under `cfg(creusot)` gets. It reads cargo's per-crate warning
// summary, which cargo repeats for a crate it does not rebuild. `-D warnings`
// would change `RUSTFLAGS` and rebuild `target/creusot` after every plain
// `cargo creusot` run.
//
// `cargo creusot` builds with the nightly its release pins, which only
// rustup's `cargo` selects, so rustup's proxies go first on `PATH` as in
// `cargo-dylint.mjs`. See `pnpm/VERIFICATION.md`.
import { execFileSync, spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'
import { fileURLToPath, pathToFileURL } from 'node:url'

const exe = process.platform === 'win32' ? '.exe' : ''

// Flags with which a run proves nothing by design.
const NO_PROOF_FLAGS = ['--dry-run-why3find', '--ide-always', '--help', '-h']

// The verified members, each after every verified member it reaches through
// normal dependencies, and otherwise in name order. `cargo creusot -p` writes
// the Coma of the member it runs on and of no dependency, so a run on a member
// that an earlier run built as a dependency finds it fresh and writes none.
export function verifiedPackages (metadata) {
  const pending = new Set(metadata.packages
    .filter((pkg) => pkg.dependencies.some((dependency) => dependency.name === 'creusot-std' && dependency.target === 'cfg(creusot)'))
    .map((pkg) => pkg.name)
    .sort())
  const dependencies = new Map(metadata.packages.map((pkg) => [
    pkg.name,
    pkg.dependencies.filter((dependency) => dependency.kind == null).map((dependency) => dependency.name),
  ]))
  const reached = new Map([...pending].map((name) => [name, reachedMembers(name, dependencies)]))
  const order = []
  while (pending.size > 0) {
    const next = [...pending].find((name) => [...reached.get(name)].every((dependency) => !pending.has(dependency)))
    if (next == null) throw new Error(`the verified members ${[...pending].join(', ')} depend on each other`)
    order.push(next)
    pending.delete(next)
  }
  return order
}

function reachedMembers (name, dependencies, reached = new Set()) {
  for (const dependency of dependencies.get(name) ?? []) {
    if (reached.has(dependency)) continue
    reached.add(dependency)
    reachedMembers(dependency, dependencies, reached)
  }
  return reached
}

export function provedFileCount (output) {
  const match = /^Proved \((\d+) files?\)/m.exec(output)
  return match == null ? 0 : Number(match[1])
}

// `--only coma` stops after writing the Coma, and `--only prove` proves it.
function onlyStage (args) {
  let stage
  args.forEach((arg, index) => {
    if (arg === '--only') stage = args[index + 1]
    else if (arg.startsWith('--only=')) stage = arg.slice('--only='.length)
  })
  return stage
}

export function expectsProofs (args) {
  return !args.some((arg) => NO_PROOF_FLAGS.includes(arg)) && onlyStage(args) !== 'coma'
}

// Cargo's summary of one target's compiler warnings. Cargo reports its own
// manifest warnings in the same shape, with `(manifest)` for the target.
const WARNING_SUMMARY = /^warning: `([^`]+)` \(([^)]+)\) generated \d+ warnings?\b/gm
const ANSI_STYLE = /\u001b\[[0-9;]*m/g

export function warnedTargets (output) {
  return [...output.replace(ANSI_STYLE, '').matchAll(WARNING_SUMMARY)]
    .filter(([, , target]) => target !== 'manifest')
    .map(([, name, target]) => `${name} (${target})`)
}

function comaFileCount (directory) {
  if (!fs.existsSync(directory)) return 0
  return fs.readdirSync(directory, { recursive: true }).filter((entry) => String(entry).endsWith('.coma')).length
}

// Runs `command`, passing its output through as it comes and keeping a copy.
function run (command, args, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { stdio: ['inherit', 'pipe', 'pipe'], env })
    const output = { stdout: '', stderr: '' }
    for (const stream of ['stdout', 'stderr']) {
      child[stream].setEncoding('utf8')
      child[stream].on('data', (chunk) => {
        output[stream] += chunk
        process[stream].write(chunk)
      })
    }
    child.on('error', reject)
    child.on('close', (status) => resolve({ status, ...output }))
  })
}

async function main () {
  const pathKey = Object.keys(process.env).find((key) => key.toUpperCase() === 'PATH') ?? 'PATH'
  const searchPath = process.env[pathKey] ?? ''
  const proxies = searchPath
    .split(path.delimiter)
    .find((dir) => path.isAbsolute(dir) && ['rustup', 'cargo'].every((name) => fs.existsSync(path.join(dir, name + exe))))
  if (proxies == null) {
    throw new Error('cargo creusot needs rustup, and no directory on PATH holds both rustup and cargo')
  }
  const env = { ...process.env, [pathKey]: [proxies, searchPath].join(path.delimiter) }
  const cargo = path.join(proxies, 'cargo' + exe)
  const metadata = JSON.parse(execFileSync(cargo, ['metadata', '--format-version', '1', '--no-deps'], {
    encoding: 'utf8',
    env,
    maxBuffer: 256 * 1024 * 1024,
  }))
  const packages = verifiedPackages(metadata)
  if (packages.length === 0) throw new Error('no workspace member takes creusot-std under cfg(creusot)')
  const args = process.argv.slice(2)
  for (const name of packages) {
    process.stderr.write(`cargo creusot -p ${name}\n`)
    const result = await run(cargo, ['creusot', '-p', name, ...args], env)
    if (result.status !== 0) {
      process.exitCode = result.status ?? 1
      return
    }
    const warned = warnedTargets(result.stderr)
    if (warned.length > 0) {
      throw new Error(`rustc warned about ${warned.join(', ')} while cargo creusot built ${name}`)
    }
    if (!expectsProofs(args)) continue
    const generated = comaFileCount(path.join(metadata.workspace_root, 'verif', `${name.replaceAll('-', '_')}_rlib`))
    const proved = provedFileCount(result.stdout)
    if (generated === 0 || proved !== generated) {
      throw new Error(`cargo creusot proved ${proved} of the ${generated} Coma files it generated for ${name}`)
    }
  }
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  main().catch((error) => {
    process.stderr.write(`${path.basename(fileURLToPath(import.meta.url))}: ${error.message}\n`)
    process.exitCode = 1
  })
}
