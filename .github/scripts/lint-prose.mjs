#!/usr/bin/env node
// Runs Vale over the tracked prose: Markdown, and the comments in Rust and
// TypeScript sources. Extra arguments are passed to Vale, so
// `--minAlertLevel=warning` also shows the rules that do not fail the run.
//
// Released changesets stay in .changeset/ and are not rewritten, so only the
// changesets added since PROSE_BASE (default: origin/main) are linted.
import { spawnSync } from 'node:child_process'
import console from 'node:console'
import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'
import { pathToFileURL } from 'node:url'

const PATTERNS = ['*.md', '*.rs', '*.ts']
const EXCLUDED = /(^|\/)(node_modules|vendor|fixtures|__fixtures__|\.fixtures|test-fixtures)\/|(^|\/)(CHANGELOG|LICENSE)\.md$|^\.changeset\//
// Stays under the Windows command-line limit.
const FILES_PER_RUN = 200

const TOOLS_DIR = path.resolve(import.meta.dirname, '../../.config/tools')

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  main()
}

function main () {
  const base = process.env.PROSE_BASE ?? 'origin/main'
  const files = [
    ...git(['ls-files', '-z', '--', ...PATTERNS]).filter((file) => !EXCLUDED.test(file)),
    ...listAddedChangesets(base),
  ]
  const valeArgs = ['--minAlertLevel=error', ...process.argv.slice(2)]
  const vale = findVale(TOOLS_DIR)
  syncGrammars(vale)
  let failed = false
  for (let start = 0; start < files.length; start += FILES_PER_RUN) {
    const status = runVale(vale, [...valeArgs, ...files.slice(start, start + FILES_PER_RUN)])
    failed ||= status !== 0
  }
  process.exit(failed ? 1 : 0)
}

/**
 * The vale executable installed in `toolsDir`, or else `vale` to find on PATH.
 * Returns the executable itself: on Windows, node_modules/.bin holds only a
 * .cmd shim, which spawnSync cannot start without a shell.
 */
export function findVale (toolsDir) {
  const packageDir = path.join(toolsDir, 'node_modules/vale')
  let manifest
  try {
    manifest = JSON.parse(fs.readFileSync(path.join(packageDir, 'package.json'), 'utf8'))
  } catch (error) {
    if (error.code === 'ENOENT') return 'vale'
    throw error
  }
  return path.join(packageDir, manifest.bin.vale)
}

/**
 * Installs the grammars Vale reads Rust and TypeScript comments with. Without
 * them Vale splits comments by their delimiters and reports code as prose.
 */
function syncGrammars (vale) {
  if (runVale(vale, ['sync', '--if-needed']) !== 0) {
    console.error('Could not install the Vale grammars with "vale sync".')
    process.exit(1)
  }
}

/** Runs Vale and returns its exit status. Exits when Vale cannot be started. */
function runVale (vale, args) {
  const result = spawnSync(vale, args, { stdio: 'inherit' })
  if (result.error != null) {
    console.error(`Could not run vale: ${result.error.message}. Install it with "pnpm install:tools".`)
    process.exit(1)
  }
  return result.status
}

function listAddedChangesets (rev) {
  const added = git(['diff', '-z', '--name-only', '--diff-filter=A', rev, '--', '.changeset/*.md'])
  const untracked = git(['ls-files', '-z', '--others', '--exclude-standard', '--', '.changeset/*.md'])
  return [...added, ...untracked].filter((file) => !file.startsWith('.changeset/changelogs/'))
}

function git (args) {
  const result = spawnSync('git', args, { encoding: 'utf8' })
  if (result.status !== 0) {
    throw new Error(`git ${args.join(' ')} failed: ${result.stderr}`)
  }
  return result.stdout.split('\0').filter(Boolean)
}
