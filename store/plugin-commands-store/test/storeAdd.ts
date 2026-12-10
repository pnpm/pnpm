import fs from 'fs'
import path from 'path'
import { assertStore } from '@pnpm/assert-store'
import { STORE_VERSION } from '@pnpm/constants'
import { store } from '@pnpm/plugin-commands-store'
import { tempDir } from '@pnpm/prepare'
import { REGISTRY_MOCK_PORT } from '@pnpm/registry-mock'

test('pnpm store add @pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0', async () => {
  tempDir()

  const cacheDir = path.resolve('cache')
  const storeDir = path.resolve('store')

  await store.handler({
    cacheDir,
    dir: process.cwd(),
    pnpmHomeDir: '',
    rawConfig: {
      registry: `http://localhost:${REGISTRY_MOCK_PORT}/`,
    },
    registries: { default: `http://localhost:${REGISTRY_MOCK_PORT}/` },
    storeDir,
    userConfig: {},
    dlxCacheMaxAge: 0,
    virtualStoreDirMaxLength: process.platform === 'win32' ? 60 : 120,
  }, ['add', '@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0'])

  const { cafsHas } = assertStore(path.join(storeDir, STORE_VERSION))
  cafsHas('@pnpm.e2e/dep-of-pkg-with-1-dep', '100.1.0')
})

test('pnpm store add scoped package that uses not the standard registry', async () => {
  tempDir()

  const cacheDir = path.resolve('cache')
  const storeDir = path.resolve('store')

  await store.handler({
    cacheDir,
    dir: process.cwd(),
    pnpmHomeDir: '',
    rawConfig: {
      registry: 'https://registry.npmjs.org/',
    },
    registries: {
      '@foo': `http://localhost:${REGISTRY_MOCK_PORT}/`,
      default: 'https://registry.npmjs.org/',
    },
    storeDir,
    userConfig: {},
    dlxCacheMaxAge: 0,
    virtualStoreDirMaxLength: process.platform === 'win32' ? 60 : 120,
  }, ['add', '@foo/no-deps@1.0.0'])

  const { cafsHas } = assertStore(path.join(storeDir, STORE_VERSION))
  cafsHas('@foo/no-deps', '1.0.0')
})

test('should fail if some packages can not be added', async () => {
  tempDir()
  fs.mkdirSync('_')
  process.chdir('_')
  const cacheDir = path.resolve('cache')
  const storeDir = path.resolve('pnpm-store')

  let thrown = false
  try {
    await store.handler({
      cacheDir,
      dir: process.cwd(),
      pnpmHomeDir: '',
      rawConfig: {
        registry: 'https://registry.npmjs.org/',
      },
      registries: {
        '@foo': `http://localhost:${REGISTRY_MOCK_PORT}/`,
        default: 'https://registry.npmjs.org/',
      },
      storeDir,
      userConfig: {},
      dlxCacheMaxAge: 0,
      virtualStoreDirMaxLength: process.platform === 'win32' ? 60 : 120,
    }, ['add', '@pnpm/this-does-not-exist'])
  } catch (e: any) { // eslint-disable-line
    thrown = true
    expect(e.code).toBe('ERR_PNPM_STORE_ADD_FAILURE')
    expect(e.message).toBe('Some packages have not been added correctly')
  }
  expect(thrown).toBeTruthy()
})
