import { constants, copyFileSync, lstatSync, mkdirSync, readdirSync, rmSync } from 'node:fs'
import path from 'node:path'
import { pathToFileURL } from 'node:url'

const requiredDirectories = ['docs', 'pnpr-docs', 'versioned_docs/version-11.x']
const requiredFiles = ['sidebars.json', 'sidebars-pnpr.json', 'versioned_sidebars/version-11.x-sidebars.json', 'docs-sync.json']
// The 13.x copies exist only once the website lists 13.x. An artifact without
// them leaves the published copies in place.
const optionalPaths = ['versioned_docs/version-13.x', 'versioned_sidebars/version-13.x-sidebars.json']
const directories = [...requiredDirectories, 'versioned_docs/version-13.x', 'static/docs-assets']
const files = [...requiredFiles, 'versioned_sidebars/version-13.x-sidebars.json']
// Release pages are added next to the hand-written ones, so this directory is never cleared.
const releasePages = /^blog\/releases\/[^/]+\.md$/

export function copyDocsArtifact (source, destination) {
  const entries = []
  function visit (relative = '') {
    const full = path.join(source, relative)
    const stat = lstatSync(full)
    if (stat.isDirectory()) {
      for (const name of readdirSync(full)) visit(path.join(relative, name))
    } else {
      const parts = relative.split(path.sep)
      const normalized = parts.join('/')
      if (!stat.isFile() || parts.some(part => part.startsWith('.')) ||
          !(files.includes(normalized) || releasePages.test(normalized) || directories.some(dir => normalized.startsWith(`${dir}/`)))) {
        throw new Error(`Unexpected documentation artifact: ${relative}`)
      }
      entries.push(relative)
    }
  }
  visit()
  for (const file of requiredFiles) {
    if (!entries.includes(file.split('/').join(path.sep))) throw new Error(`Missing documentation artifact: ${file}`)
  }
  for (const dir of requiredDirectories) {
    if (!entries.some(file => file.startsWith(`${dir.split('/').join(path.sep)}${path.sep}`))) throw new Error(`Missing documentation artifact: ${dir}`)
  }
  for (const relative of [...directories, ...files, ...entries]) assertNoSymlinkedParent(destination, relative)
  for (const entry of [...directories, ...files]) {
    const native = entry.split('/').join(path.sep)
    const shipped = entries.some(file => file === native || file.startsWith(`${native}${path.sep}`))
    if (shipped || !optionalPaths.includes(entry)) rmSync(path.join(destination, entry), { recursive: true, force: true })
  }
  for (const relative of entries) {
    const target = path.join(destination, relative)
    mkdirSync(path.dirname(target), { recursive: true })
    rmSync(target, { force: true })
    copyFileSync(path.join(source, relative), target, constants.COPYFILE_EXCL)
  }
}

function assertNoSymlinkedParent (destination, relative) {
  const parents = path.normalize(relative).split(path.sep).slice(0, -1)
  let current = destination
  for (const part of parents) {
    current = path.join(current, part)
    let stat
    try {
      stat = lstatSync(current)
    } catch (err) {
      if (err.code === 'ENOENT') return
      throw err
    }
    if (stat.isSymbolicLink()) throw new Error(`Refusing to write through a symlink in the website checkout: ${current}`)
    if (!stat.isDirectory()) return
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [source, destination] = process.argv.slice(2)
  if (!source || !destination) throw new Error('Usage: copy-docs-artifact.mjs SOURCE DESTINATION')
  copyDocsArtifact(source, destination)
}
