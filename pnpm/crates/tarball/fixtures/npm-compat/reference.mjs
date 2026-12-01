import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const directory = path.dirname(fileURLToPath(import.meta.url))
const temporary = mkdtempSync(path.join(tmpdir(), 'tarball-reference-'))
const snapshot = path.join(directory, 'files.json')

try {
  const version = npm(['--version'], temporary).trim()
  if (version !== '10.9.9') throw new Error(`Expected npm 10.9.9, got ${version}`)
  const files = {}
  for (const archive of readdirSync(directory).filter(name => name.endsWith('.tgz')).sort()) {
    const project = path.join(temporary, archive)
    mkdirSync(project)
    writeFileSync(path.join(project, 'package.json'), '{}')
    npm(['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund',
      '--no-package-lock', path.join(directory, archive)], project)
    files[archive] = hashFiles(path.join(project, 'node_modules', 'archive-sample'))
  }
  const expected = JSON.stringify(files, null, 2) + '\n'
  if (process.argv.includes('--update')) writeFileSync(snapshot, expected)
  else if (readFileSync(snapshot, 'utf8') !== expected) {
    throw new Error('npm extraction differs from files.json. Regenerate with --update and review the diff.')
  }
} finally {
  rmSync(temporary, { recursive: true, force: true })
}

function npm (args, cwd) {
  return execFileSync('npm', args, {
    cwd,
    encoding: 'utf8',
    env: { ...process.env, npm_config_cache: path.join(temporary, 'cache') },
  })
}

function hashFiles (root, parent = '') {
  const files = {}
  for (const name of readdirSync(path.join(root, parent), { withFileTypes: true })
    .sort((left, right) => left.name.localeCompare(right.name))) {
    const relative = path.posix.join(parent, name.name)
    if (name.isDirectory()) Object.assign(files, hashFiles(root, relative))
    else if (name.isFile()) {
      const digest = createHash('sha512').update(readFileSync(path.join(root, relative))).digest('base64')
      files[relative] = `sha512-${digest}`
    } else throw new Error(`Unexpected fixture entry: ${relative}`)
  }
  return files
}
