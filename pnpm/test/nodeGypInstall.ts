import { execFile } from 'child_process'
import crypto from 'crypto'
import fs from 'fs'
import http from 'http'
import { type AddressInfo } from 'net'
import path from 'path'
import zlib from 'zlib'
import { afterEach, expect, test } from '@jest/globals'
import * as tar from 'tar'
import tempy from 'tempy'

const NODE_GYP_BIN = require.resolve('node-gyp/bin/node-gyp')

const NODE_VERSION = '22.13.0'
const HEADERS_TARBALL_NAME = `node-v${NODE_VERSION}-headers.tar.gz`
const HEADER_FILE = path.join('include', 'node', 'node.h')
const HEADER_CONTENT = '#define FAKE_NODE_HEADER 1\n'
// On Windows node-gyp also downloads node.lib for the target architecture.
const NODE_LIB = Buffer.from('fake node.lib')
const NODE_LIB_PATHS = ['win-x86/node.lib', 'win-x64/node.lib', 'win-arm64/node.lib']

let distServer: http.Server | undefined

afterEach(async () => {
  const server = distServer
  distServer = undefined
  if (server == null) return
  server.closeAllConnections()
  await new Promise<void>((resolve) => {
    server.close(() => {
      resolve()
    })
  })
})

test('node-gyp installs the headers of a tarball that matches its checksum', async () => {
  const headersTarball = await createHeadersTarball()
  expect(zlib.gunzipSync(headersTarball).includes(`node-v${NODE_VERSION}/include/node/node.h`)).toBe(true)
  const distUrl = await serveDist({ headersTarball, shasums: shasumsOf(headersTarball) })
  const dirs = createInstallDirs()

  const result = await runNodeGypInstall(distUrl, dirs)

  expect(result.stderr).not.toMatch(/gyp ERR!/)
  expect(result).toMatchObject({ exitCode: 0 })
  expect(fs.readFileSync(path.join(dirs.devDir, NODE_VERSION, HEADER_FILE), 'utf8')).toBe(HEADER_CONTENT)
  expect(fs.readdirSync(dirs.tmpDir)).toStrictEqual([])
})

test('node-gyp rejects a tarball that does not match its checksum', async () => {
  const headersTarball = await createHeadersTarball()
  const distUrl = await serveDist({ headersTarball, shasums: `${'0'.repeat(64)}  ${HEADERS_TARBALL_NAME}\n` })
  const dirs = createInstallDirs()

  const result = await runNodeGypInstall(distUrl, dirs)

  expect(result.exitCode).toBe(1)
  expect(result.stderr).toMatch(/local checksum \S+ not match remote/)
  expect(fs.existsSync(path.join(dirs.devDir, NODE_VERSION))).toBe(false)
  expect(fs.readdirSync(dirs.tmpDir)).toStrictEqual([])
})

test('node-gyp cleans up when the checksums fail to download during the tarball transfer', async () => {
  const headersTarball = await createHeadersTarball()
  const distUrl = await serveDist({ headersTarball, stallTarball: true })
  const dirs = createInstallDirs()

  const result = await runNodeGypInstall(distUrl, dirs)

  expect(result.exitCode).toBe(1)
  expect(result.stderr).toMatch(/status code downloading checksum/)
  expect(fs.existsSync(path.join(dirs.devDir, NODE_VERSION))).toBe(false)
  expect(fs.readdirSync(dirs.tmpDir)).toStrictEqual([])
})

async function createHeadersTarball (): Promise<Buffer> {
  const dir = tempy.directory()
  const rootName = `node-v${NODE_VERSION}`
  const headerPath = path.join(dir, rootName, HEADER_FILE)
  fs.mkdirSync(path.dirname(headerPath), { recursive: true })
  fs.writeFileSync(headerPath, HEADER_CONTENT)
  const tarballPath = path.join(dir, HEADERS_TARBALL_NAME)
  await tar.create({ file: tarballPath, gzip: true, cwd: dir }, [rootName])
  return fs.readFileSync(tarballPath)
}

function shasumsOf (headersTarball: Buffer): string {
  const nodeLibSum = sha256(NODE_LIB)
  return [
    `${sha256(headersTarball)}  ${HEADERS_TARBALL_NAME}`,
    ...NODE_LIB_PATHS.map((libPath) => `${nodeLibSum}  ${libPath}`),
  ].join('\n') + '\n'
}

function sha256 (content: Buffer): string {
  return crypto.createHash('sha256').update(content).digest('hex')
}

interface DistOptions {
  headersTarball: Buffer
  /** The content of SHASUMS256.txt. The file is missing when not set. */
  shasums?: string
  /** Send only the first half of the tarball and keep the response open. */
  stallTarball?: boolean
}

async function serveDist (opts: DistOptions): Promise<string> {
  const server = http.createServer((req, res) => {
    const url = req.url ?? ''
    if (url.endsWith(`/${HEADERS_TARBALL_NAME}`)) {
      sendTarball(res, opts)
    } else if (url.endsWith('/SHASUMS256.txt') && opts.shasums != null) {
      res.end(opts.shasums)
    } else if (url.endsWith('/node.lib')) {
      res.end(NODE_LIB)
    } else {
      res.statusCode = 404
      res.end()
    }
  })
  distServer = server
  await new Promise<void>((resolve) => {
    server.listen(0, '127.0.0.1', resolve)
  })
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}`
}

function sendTarball (res: http.ServerResponse, opts: DistOptions): void {
  res.writeHead(200, { 'content-length': opts.headersTarball.length })
  if (opts.stallTarball) {
    res.write(opts.headersTarball.subarray(0, Math.floor(opts.headersTarball.length / 2)))
  } else {
    res.end(opts.headersTarball)
  }
}

interface InstallDirs {
  devDir: string
  tmpDir: string
}

function createInstallDirs (): InstallDirs {
  const root = tempy.directory()
  const dirs = { devDir: path.join(root, 'dev'), tmpDir: path.join(root, 'tmp') }
  fs.mkdirSync(dirs.tmpDir)
  return dirs
}

interface InstallResult {
  exitCode: number | string | null | undefined
  stderr: string
}

async function runNodeGypInstall (distUrl: string, dirs: InstallDirs): Promise<InstallResult> {
  const args = [NODE_GYP_BIN, 'install', `--target=${NODE_VERSION}`, `--dist-url=${distUrl}`, `--devdir=${dirs.devDir}`]
  const env = {
    ...process.env,
    NO_PROXY: '127.0.0.1',
    TMPDIR: dirs.tmpDir,
    TEMP: dirs.tmpDir,
    TMP: dirs.tmpDir,
  }
  return new Promise((resolve) => {
    execFile(process.execPath, args, { env }, (error, _stdout, stderr) => {
      resolve({ exitCode: error == null ? 0 : error.code, stderr })
    })
  })
}
