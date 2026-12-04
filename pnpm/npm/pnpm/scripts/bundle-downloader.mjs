import { execFileSync } from 'node:child_process'
import console from 'node:console'
import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'
import { fileURLToPath } from 'node:url'

const PNPM_ROOT = path.resolve(fileURLToPath(import.meta.url), '../..')
const REPO_ROOT = path.resolve(PNPM_ROOT, '../../..')
const DEPLOY_DIR = path.join(PNPM_ROOT, 'temp-deploy')
const DIST_DIR = path.join(PNPM_ROOT, 'dist')

function deployDownloader () {
  fs.rmSync(DEPLOY_DIR, { recursive: true, force: true })

  // get-pnpm is a workspace package, and the deploy injects its packed files,
  // which are its build output.
  execFileSync('pnpm', ['--filter=get-pnpm', 'run', 'build'], { cwd: REPO_ROOT, stdio: 'inherit' })

  // Reuses the workspace lockfile, patches, and overrides — overrides in
  // particular may be pinning a subdependency away from a CVE.
  execFileSync('pnpm', [
    '--config.inject-workspace-packages=true',
    '--config.node-linker=hoisted',
    '--ignore-scripts',
    '--filter=pnpm',
    '--prod',
    'deploy',
    DEPLOY_DIR,
  ], {
    cwd: REPO_ROOT,
    stdio: 'inherit',
    // The hoisted node linker turns preferSymlinkedExecutables on, which makes
    // node_modules/.bin a directory of symlinks — and a symlink cannot travel
    // inside an npm tarball, so every bin would silently disappear from the
    // published dist/node_modules/.bin. Shell shims survive packing. Passed
    // through the environment rather than as `--config.` because the release-
    // pinned pnpm ignores that flag for this setting.
    env: { ...process.env, pnpm_config_prefer_symlinked_executables: 'false' },
  })

  const nmPrune = path.join(PNPM_ROOT, 'node_modules', '.bin', 'nm-prune')
  execFileSync(nmPrune, ['--force'], { cwd: DEPLOY_DIR, stdio: 'inherit' })
  for (const stateFile of ['node_modules/.pnpm', 'node_modules/.modules.yaml']) {
    fs.rmSync(path.join(DEPLOY_DIR, stateFile), { recursive: true, force: true })
  }
  removeSourceMaps(path.join(DEPLOY_DIR, 'node_modules'))

  fs.rmSync(DIST_DIR, { recursive: true, force: true })
  fs.cpSync(path.join(PNPM_ROOT, 'node-gyp-bin'), path.join(DIST_DIR, 'node-gyp-bin'), { recursive: true })
  fs.renameSync(path.join(DEPLOY_DIR, 'node_modules'), path.join(DIST_DIR, 'node_modules'))
  fs.rmSync(DEPLOY_DIR, { recursive: true, force: true })
}

function removeSourceMaps (dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const fullPath = path.join(dir, entry.name)
    if (entry.isDirectory()) {
      removeSourceMaps(fullPath)
    } else if (entry.name.endsWith('.map')) {
      fs.rmSync(fullPath)
    }
  }
}

function verifyPayload () {
  const entry = path.join(DIST_DIR, 'node_modules', 'get-pnpm', 'lib', 'index.js')
  if (!fs.statSync(entry, { throwIfNoEntry: false })?.isFile()) {
    throw new Error(`Missing bundled downloader: ${entry}`)
  }
  // A symlink never reaches a consumer: `pnpm pack` drops it from the tarball
  // without a warning, so it would leave the same hole as a missing file.
  const symlinks = findSymlinks(DIST_DIR)
  if (symlinks.length > 0) {
    throw new Error(
      `The dist/ payload contains symlinks, which npm tarballs cannot carry:\n${symlinks.map((file) => `  ${file}`).join('\n')}`
    )
  }
}

function findSymlinks (dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const fullPath = path.join(dir, entry.name)
    if (entry.isSymbolicLink()) return [fullPath]
    return entry.isDirectory() ? findSymlinks(fullPath) : []
  })
}

deployDownloader()
verifyPayload()
console.log(`Bundled get-pnpm into ${DIST_DIR}`)
