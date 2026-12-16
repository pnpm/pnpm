import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { afterEach, describe, mock, test } from 'node:test'

import { resolveRegistryConfig } from '../lib/index.js'
import { pnpmProxyConfig, pnpmRegistryConfig } from '../lib/pnpmConfig.js'

const CA = fs.readFileSync(path.join(import.meta.dirname, '../../../crates/testing-utils/src/fixtures/tls/ca.pem'), 'utf8').trim()

const tmpDirs: string[] = []

afterEach(() => {
  for (const dir of tmpDirs.splice(0)) {
    fs.rmSync(dir, { recursive: true, force: true })
  }
  mock.restoreAll()
})

describe('pnpmRegistryConfig', () => {
  test('defaults to the npm registry', () => {
    const { cwd, home } = layout()

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }), {
      registry: 'https://registry.npmjs.org/',
    })
  })

  test('reads the registry and credentials of the user .npmrc, expanding its placeholders', () => {
    const { cwd, home } = layout({
      user: ['registry=https://registry.example.test/npm', '//registry.example.test/npm/:_authToken=${TOKEN}'],
    })

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { TOKEN: 'user-token' } }), {
      registry: 'https://registry.example.test/npm/',
      headers: { authorization: 'Bearer user-token' },
      authPath: '/npm/',
    })
  })

  test('reads the user .npmrc that the environment names', () => {
    const { cwd, root } = layout()
    const userconfig = path.join(root, 'elsewhere.npmrc')
    fs.writeFileSync(userconfig, 'registry=https://registry.example.test/\n')

    const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, env: { pnpm_config_userconfig: userconfig } })

    assert.equal(config.registry, 'https://registry.example.test/')
  })

  test('takes @pnpm:registry over the registry of the environment, and that over registry', () => {
    const { cwd, home } = layout({ user: ['registry=https://user.example.test/'] })
    const env = { npm_config_registry: 'https://env.example.test/' }

    assert.equal(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env }).registry, 'https://env.example.test/')

    fs.appendFileSync(path.join(home, '.npmrc'), '@pnpm:registry=https://scope.example.test/\n')
    assert.equal(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env }).registry, 'https://scope.example.test/')
  })

  test('sends the @pnpm scope credentials over the registry-wide ones', () => {
    const { cwd, home } = layout({
      user: [
        'registry=https://registry.example.test/',
        '//registry.example.test/:_authToken=registry-token',
        '//registry.example.test/:@pnpm:_authToken=scope-token',
      ],
    })

    const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} })

    assert.deepEqual(config.headers, { authorization: 'Bearer scope-token' })
  })

  test('takes the credentials of the longest prefix, then those without the port', () => {
    const { cwd, home } = layout({
      user: [
        'registry=https://registry.example.test:8443/npm/private/',
        '//registry.example.test:8443/:_authToken=root-token',
        '//registry.example.test/npm/private/:_authToken=portless-token',
        '//registry.example.test:8443/npm/:_authToken=npm-token',
      ],
    })

    const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} })

    assert.deepEqual(config.headers, { authorization: 'Bearer npm-token' })
    assert.equal(config.authPath, '/npm/')
  })

  test('expands a ${NAME?} placeholder to the variable, or to nothing when it is unset', () => {
    const { cwd, home } = layout({
      user: ['registry=https://registry.example.test/org-a/npm/', '//registry.example.test/org-a/npm/:_authToken=${TOKEN?}'],
    })

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { TOKEN: 'user-token' } }), {
      registry: 'https://registry.example.test/org-a/npm/',
      headers: { authorization: 'Bearer user-token' },
      authPath: '/org-a/npm/',
    })
    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }), {
      registry: 'https://registry.example.test/org-a/npm/',
    })
  })

  test('reads the registry and credentials of the global auth.ini over the user .npmrc', () => {
    const { cwd, home } = layout({
      user: ['registry=https://user.example.test/', '//auth-ini.example.test/:_authToken=user-token'],
    })
    const configHome = writeGlobalConfigFile(home, 'auth.ini', [
      'registry=https://auth-ini.example.test/',
      '//auth-ini.example.test/:_authToken=${TOKEN}',
    ].join('\n'))

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { XDG_CONFIG_HOME: configHome, TOKEN: 'auth-ini-token' } }), {
      registry: 'https://auth-ini.example.test/',
      headers: { authorization: 'Bearer auth-ini-token' },
      authPath: '/',
    })
  })

  test('reads a key that pnpm login quoted because it holds =', () => {
    const { cwd, home } = layout()
    const configHome = writeGlobalConfigFile(home, 'auth.ini', [
      'registry=https://registry.example.test/team=one/npm/',
      '"//registry.example.test/team=one/npm/:_authToken"="login-token"',
    ].join('\n'))

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { XDG_CONFIG_HOME: configHome } }), {
      registry: 'https://registry.example.test/team=one/npm/',
      headers: { authorization: 'Bearer login-token' },
      authPath: '/team=one/npm/',
    })
  })

  test('reads the project .npmrc over the global auth.ini', () => {
    const { cwd, home, project } = layout({ project: ['registry=https://project.example.test/'] })
    fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), '')
    const configHome = writeGlobalConfigFile(home, 'auth.ini', 'registry=https://auth-ini.example.test/\n')

    const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { XDG_CONFIG_HOME: configHome } })

    assert.equal(config.registry, 'https://project.example.test/')
  })

  test('reads the credentials of _auth in the global config.yaml over those of the .npmrc files', () => {
    const { cwd, home } = layout({
      user: ['registry=https://registry.example.test/npm/', '//registry.example.test/npm/:_authToken=user-token'],
    })
    const configHome = writeGlobalConfig(home, [
      '_auth:',
      '  "https://registry.example.test/npm":',
      '    "@":',
      '      authToken: ${TOKEN}',
    ].join('\n'))

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { XDG_CONFIG_HOME: configHome, TOKEN: 'yaml-token' } }), {
      registry: 'https://registry.example.test/npm/',
      headers: { authorization: 'Bearer yaml-token' },
      authPath: '/npm/',
    })
  })

  test('keeps a placeholder literal behind an odd number of backslashes', () => {
    const { cwd, home } = layout()
    const configHome = writeGlobalConfig(home, [
      '_auth:',
      '  "https://registry.example.test/":',
      '    "@":',
      '      authToken: \'\\${TOKEN}\'',
    ].join('\n'))

    const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { XDG_CONFIG_HOME: configHome, TOKEN: 'secret' } })

    assert.deepEqual(config.headers, { authorization: 'Bearer ${TOKEN}' })
  })

  test('skips an _auth entry with a field pnpm does not accept', () => {
    const { cwd, home } = layout({
      user: ['registry=https://registry.example.test/', '//registry.example.test/:_authToken=user-token'],
    })
    const configHome = writeGlobalConfig(home, [
      '_auth:',
      '  "https://registry.example.test/":',
      '    "@pnpm":',
      '      authToken: yaml-token',
      '      username: legacy',
    ].join('\n'))

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { XDG_CONFIG_HOME: configHome } }), {
      registry: 'https://registry.example.test/',
      headers: { authorization: 'Bearer user-token' },
      authPath: '/',
    })
  })

  test('routes to the registries of _auth in the global config.yaml only where no .npmrc declares one', () => {
    const { cwd, home } = layout()
    const configHome = writeGlobalConfig(home, [
      '_auth:',
      '  "https://default.example.test/":',
      '    "@":',
      '      authToken: default-token',
      '  "https://scope.example.test/pnpm/":',
      '    "@pnpm":',
      '      authToken: scope-token',
    ].join('\n'))
    const env = { XDG_CONFIG_HOME: configHome }

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env }), {
      registry: 'https://scope.example.test/pnpm/',
      headers: { authorization: 'Bearer scope-token' },
      authPath: '/pnpm/',
    })

    fs.writeFileSync(path.join(home, '.npmrc'), '@pnpm:registry=https://user.example.test/\n')
    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env }), {
      registry: 'https://user.example.test/',
    })

    fs.writeFileSync(path.join(configHome, 'pnpm', 'config.yaml'), [
      '_auth:',
      '  "https://default.example.test/":',
      '    "@":',
      '      authToken: default-token',
    ].join('\n'))
    fs.writeFileSync(path.join(home, '.npmrc'), '')
    assert.equal(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env }).registry, 'https://default.example.test/')
    fs.writeFileSync(path.join(home, '.npmrc'), 'registry=https://user.example.test/\n')
    assert.equal(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env }).registry, 'https://user.example.test/')
  })

  test('turns _auth and username with _password into Basic credentials', () => {
    const auth = Buffer.from('user:pass').toString('base64')
    const { cwd, home } = layout({
      user: ['registry=https://registry.example.test/', `//registry.example.test/:_auth=${auth}`],
    })
    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }).headers, {
      authorization: `Basic ${auth}`,
    })

    fs.writeFileSync(path.join(home, '.npmrc'), [
      'registry=https://registry.example.test/',
      '//registry.example.test/:username=user',
      `//registry.example.test/:_password=${Buffer.from('p@ss').toString('base64')}`,
    ].join('\n'))
    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }).headers, {
      authorization: `Basic ${Buffer.from('user:p@ss').toString('base64')}`,
    })
  })

  test('sends no credentials over plain HTTP to another machine', () => {
    for (const [registry, sent] of [
      ['http://registry.example.test/', false],
      ['http://127.0.0.1:4873/', true],
      ['http://localhost:4873/', true],
    ] as const) {
      const host = new URL(registry).host
      const { cwd, home } = layout({ user: [`registry=${registry}`, `//${host}/:_authToken=token`] })

      const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} })

      assert.equal(config.headers != null, sent, registry)
    }
  })

  test('reads the .npmrc of the workspace root over the user one', () => {
    const { cwd, home, project } = layout({
      user: ['registry=https://user.example.test/'],
      project: ['registry=https://project.example.test/', '//project.example.test/:_authToken=project-token'],
    })
    fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), '')
    fs.writeFileSync(path.join(cwd, '.npmrc'), 'registry=https://package.example.test/\n')

    assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }), {
      registry: 'https://project.example.test/',
      headers: { authorization: 'Bearer project-token' },
      authPath: '/',
    })
  })

  test('reads the .npmrc of the current directory outside a workspace', () => {
    const { cwd, home } = layout({ project: ['registry=https://project.example.test/'] })
    fs.writeFileSync(path.join(cwd, '.npmrc'), 'registry=https://package.example.test/\n')

    const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} })

    assert.equal(config.registry, 'https://package.example.test/')
  })

  test('reads no project .npmrc unless asked to', () => {
    const { cwd, home, project } = layout({
      user: ['registry=https://user.example.test/'],
      project: ['registry=https://project.example.test/'],
    })
    fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), '')

    const config = pnpmRegistryConfig({ readProjectNpmrc: false, cwd, homeDir: home, env: {} })

    assert.equal(config.registry, 'https://user.example.test/')
  })

  test('drops a project .npmrc entry that names an environment variable', () => {
    const warn = mock.method(console, 'warn', () => {})
    const { cwd, home, project } = layout({
      project: ['registry=https://project.example.test/', '//project.example.test/:_authToken=${TOKEN}'],
    })
    fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), '')

    const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: { TOKEN: 'secret' } })

    assert.deepEqual(config, { registry: 'https://project.example.test/' })
    assert.match(String(warn.mock.calls[0]?.arguments[0]), /Ignored \/\/project\.example\.test\/:_authToken from .*\.npmrc/)
  })

  test('reads only the top-level settings', () => {
    const { cwd, home } = layout({ user: ['[section]', 'registry=https://section.example.test/'] })

    const config = pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} })

    assert.equal(config.registry, 'https://registry.npmjs.org/')
  })

  describe('ca', () => {
    test('reads a cafile of the project .npmrc relative to it', () => {
      const { cwd, home, project } = layout({ project: ['cafile=certs/ca.pem'] })
      fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), '')
      fs.mkdirSync(path.join(project, 'certs'))
      fs.writeFileSync(path.join(project, 'certs', 'ca.pem'), CA)

      assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }).ca, [CA])
    })

    test('reads every ca[] entry of the user .npmrc, with its line breaks escaped', () => {
      const { cwd, home } = layout({ user: [`ca[]="${escaped(CA)}"`, `ca[]="${escaped(CA)}"`] })

      assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }).ca, [CA, CA])
    })

    test('takes the top-level CA settings of the project .npmrc over the user ones', () => {
      const { cwd, home, project } = layout({ user: ['cafile=/nonexistent/ca.pem'], project: [`ca="${escaped(CA)}"`] })
      fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), '')

      assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }).ca, [CA])
    })

    test('adds the CA scoped to the registry, and not one scoped to another', () => {
      const { cwd, home } = layout({
        user: [
          'registry=https://registry.example.test/npm/',
          `//registry.example.test/npm/:ca="${escaped(CA)}"`,
          '//other.example.test/:cafile=/nonexistent/ca.pem',
        ],
      })

      assert.deepEqual(pnpmRegistryConfig({ readProjectNpmrc: true, cwd, homeDir: home, env: {} }).ca, [CA])
    })
  })
})

/**
 * A home directory and a project directory, with the current directory a
 * package inside the project.
 */
describe('pnpmProxyConfig', () => {
  test('falls back to the proxy variables of the environment', () => {
    const { home } = layout()

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { https_proxy: 'http://env-https.test/', NO_PROXY: 'env.test' } }), {
      HTTPS_PROXY: 'http://env-https.test/',
      HTTP_PROXY: 'http://env-https.test/',
      NO_PROXY: 'env.test',
    })
    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: {} }), {})
  })

  test('reads the uppercase proxy variables before the lowercase ones', () => {
    const { home } = layout()

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { https_proxy: '', HTTPS_PROXY: 'http://upper.test/', no_proxy: 'lower.test', NO_PROXY: 'upper.test' } }), {
      HTTPS_PROXY: 'http://upper.test/',
      HTTP_PROXY: 'http://upper.test/',
      NO_PROXY: 'upper.test',
    })
  })

  test('an empty HTTPS_PROXY turns the proxy off, as it does in pnpm', () => {
    const { home } = layout()

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { HTTPS_PROXY: '', HTTP_PROXY: 'http://proxy.test/' } }), {
      HTTPS_PROXY: '',
      HTTP_PROXY: '',
    })
  })

  test('takes PNPM_CONFIG_* over the global config.yaml, that over the user .npmrc, and leaves out the project .npmrc', () => {
    const { cwd, home, project } = layout({
      user: ['https-proxy=http://npmrc-https.test/', 'http-proxy=http://npmrc-http.test/', 'no-proxy=npmrc.test'],
      project: ['https-proxy=http://project.test/', 'no-proxy=project.test'],
    })
    fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), 'httpsProxy: http://project.test/\n')
    const configHome = path.join(home, 'config')
    fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
    fs.writeFileSync(path.join(configHome, 'pnpm', 'config.yaml'), 'httpsProxy: http://yaml-https.test/\nnoProxy: yaml.test\n')
    const env = { XDG_CONFIG_HOME: configHome, HTTPS_PROXY: 'http://env.test/' }

    mock.method(process, 'cwd', () => cwd)
    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env }), {
      HTTPS_PROXY: 'http://yaml-https.test/',
      HTTP_PROXY: 'http://npmrc-http.test/',
      NO_PROXY: 'yaml.test',
    })
    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { ...env, PNPM_CONFIG_HTTPS_PROXY: 'http://pnpm-env.test/', pnpm_config_no_proxy: 'pnpm-env.test' } }), {
      HTTPS_PROXY: 'http://pnpm-env.test/',
      HTTP_PROXY: 'http://npmrc-http.test/',
      NO_PROXY: 'pnpm-env.test',
    })
  })

  test('reads a value that is empty, false, or null as unset, falling through to the environment', () => {
    const { home } = layout({ user: ['https-proxy=http://npmrc.test/', 'no-proxy=npmrc.test'] })
    const configHome = path.join(home, 'config')
    fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
    fs.writeFileSync(path.join(configHome, 'pnpm', 'config.yaml'), 'httpsProxy: ""\nnoProxy: false\n')

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome, HTTPS_PROXY: 'http://env.test/', NO_PROXY: 'env.test' } }), {
      HTTPS_PROXY: 'http://env.test/',
      HTTP_PROXY: 'http://env.test/',
      NO_PROXY: 'env.test',
    })
  })

  test('takes the legacy proxy of the .npmrc, and turns the proxy off with proxy=false', () => {
    const legacy = layout({ user: ['proxy=http://legacy.test/'] })
    assert.deepEqual(pnpmProxyConfig({ homeDir: legacy.home, env: { HTTPS_PROXY: 'http://env.test/' } }), {
      HTTPS_PROXY: 'http://legacy.test/',
      HTTP_PROXY: 'http://legacy.test/',
    })

    const disabled = layout({ user: ['proxy=false'] })
    assert.deepEqual(pnpmProxyConfig({ homeDir: disabled.home, env: { HTTPS_PROXY: 'http://env.test/', HTTP_PROXY: 'http://env.test/' } }), {})
  })

  test('takes the later of pnpm_config_https_proxy and PNPM_CONFIG_HTTPS_PROXY, skipping an empty one', () => {
    const { cwd, home } = layout({})
    mock.method(process, 'cwd', () => cwd)
    const httpsProxy = (env: NodeJS.ProcessEnv): string | undefined => pnpmProxyConfig({ homeDir: home, env }).HTTPS_PROXY
    assert.equal(httpsProxy({ pnpm_config_https_proxy: 'http://lower.test/', PNPM_CONFIG_HTTPS_PROXY: 'http://upper.test/' }), 'http://upper.test/')
    assert.equal(httpsProxy({ PNPM_CONFIG_HTTPS_PROXY: 'http://upper.test/', pnpm_config_https_proxy: 'http://lower.test/' }), 'http://lower.test/')
    assert.equal(httpsProxy({ pnpm_config_https_proxy: 'http://lower.test/', PNPM_CONFIG_HTTPS_PROXY: '' }), 'http://lower.test/')
  })

  test('takes proxy and noproxy from the global config.yaml and PNPM_CONFIG_*, and turns the proxy off with proxy: false', () => {
    const { home } = layout({ user: ['proxy=http://npmrc-legacy.test/', 'noproxy=npmrc.test'] })
    const configHome = writeGlobalConfig(home, 'proxy: http://yaml-legacy.test/\nnoproxy: yaml.test\n')

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome } }), {
      HTTPS_PROXY: 'http://yaml-legacy.test/',
      HTTP_PROXY: 'http://yaml-legacy.test/',
      NO_PROXY: 'yaml.test',
    })
    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome, PNPM_CONFIG_PROXY: 'false', HTTPS_PROXY: 'http://env.test/' } }), {
      NO_PROXY: 'yaml.test',
    })

    writeGlobalConfig(home, 'proxy: false\n')
    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome, HTTPS_PROXY: 'http://env.test/' } }), {
      NO_PROXY: 'npmrc.test',
    })
  })

  test('falls back to the default of a ${NAME-default} or ${NAME:-default} placeholder', () => {
    const { home } = layout({ user: ['https-proxy=${UNSET_PROXY-http://npmrc-default.test/}'] })
    const configHome = writeGlobalConfig(home, 'noProxy: "${EMPTY_NO_PROXY:-yaml-default.test}"\n')

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome, EMPTY_NO_PROXY: '' } }), {
      HTTPS_PROXY: 'http://npmrc-default.test/',
      HTTP_PROXY: 'http://npmrc-default.test/',
      NO_PROXY: 'yaml-default.test',
    })
  })

  test('throws when the global config.yaml cannot be parsed', () => {
    const { home } = layout()
    const configHome = writeGlobalConfig(home, 'httpsProxy: [\n')

    assert.throws(() => pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome } }), /config\.yaml/)
  })

  test('reads a global config.yaml of only blank lines and comments as no settings', () => {
    const { home } = layout()

    for (const content of ['', '\n\n', '# no settings yet\n', '# no settings yet\n...\n']) {
      const configHome = writeGlobalConfig(home, content)
      assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome, HTTPS_PROXY: 'http://env.test/' } }), {
        HTTPS_PROXY: 'http://env.test/',
        HTTP_PROXY: 'http://env.test/',
      })
    }
  })

  test('reads the settings of a global config.yaml that breaks lines with CR only', () => {
    const { home } = layout()
    const configHome = writeGlobalConfig(home, '# proxy\rhttpsProxy: http://yaml.test/\r')

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome } }), {
      HTTPS_PROXY: 'http://yaml.test/',
      HTTP_PROXY: 'http://yaml.test/',
    })
  })

  test('expands the %NAME% references of LOCALAPPDATA on Windows, and throws on one that names nothing', () => {
    const { home } = layout()
    fs.mkdirSync(path.join(home, 'local', 'pnpm', 'config'), { recursive: true })
    fs.writeFileSync(path.join(home, 'local', 'pnpm', 'config', 'config.yaml'), 'httpsProxy: http://windows.test/\n')

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, platform: 'win32', env: { BASE: home, LOCALAPPDATA: '%base%/local' } }), {
      HTTPS_PROXY: 'http://windows.test/',
      HTTP_PROXY: 'http://windows.test/',
    })
    assert.throws(
      () => pnpmProxyConfig({ homeDir: home, platform: 'win32', env: { LOCALAPPDATA: '%MISSING%/local' } }),
      /LOCALAPPDATA contains an unexpanded environment variable: %MISSING%/
    )
    assert.throws(
      () => pnpmProxyConfig({ homeDir: home, platform: 'win32', env: { X: '%X%%X%', LOCALAPPDATA: '%X%' } }),
      /LOCALAPPDATA contains an unexpanded environment variable: %X%/
    )
  })

  test('bypasses the proxy for every host when the global config.yaml sets noProxy: true', () => {
    const { home } = layout()
    const configHome = path.join(home, 'config')
    fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
    fs.writeFileSync(path.join(configHome, 'pnpm', 'config.yaml'), 'httpProxy: http://yaml.test/\nnoProxy: true\n')

    assert.deepEqual(pnpmProxyConfig({ homeDir: home, env: { XDG_CONFIG_HOME: configHome } }), {
      HTTP_PROXY: 'http://yaml.test/',
      NO_PROXY: '*',
    })
  })
})

function layout (npmrcs: { user?: string[], project?: string[] } = {}): { root: string, home: string, project: string, cwd: string } {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'get-pnpm-pnpm-config-'))
  tmpDirs.push(root)
  const home = path.join(root, 'home')
  const project = path.join(root, 'project')
  const cwd = path.join(project, 'packages', 'a')
  fs.mkdirSync(home)
  fs.mkdirSync(cwd, { recursive: true })
  if (npmrcs.user != null) fs.writeFileSync(path.join(home, '.npmrc'), `${npmrcs.user.join('\n')}\n`)
  if (npmrcs.project != null) fs.writeFileSync(path.join(project, '.npmrc'), `${npmrcs.project.join('\n')}\n`)
  return { root, home, project, cwd }
}

/** Writes the global config.yaml under `home`, returning the XDG_CONFIG_HOME that finds it. */
function writeGlobalConfig (home: string, content: string): string {
  return writeGlobalConfigFile(home, 'config.yaml', content)
}

/** Writes `name` into pnpm's global config directory under `home`, returning the XDG_CONFIG_HOME that finds it. */
function writeGlobalConfigFile (home: string, name: string, content: string): string {
  const configHome = path.join(home, 'config')
  fs.mkdirSync(path.join(configHome, 'pnpm'), { recursive: true })
  fs.writeFileSync(path.join(configHome, 'pnpm', name), content)
  return configHome
}

function escaped (pem: string): string {
  return pem.replaceAll('\n', '\\n')
}

describe('resolveRegistryConfig', () => {
  test('uses scoped environment credentials without letting the environment select a registry', () => {
    const { cwd, home } = layout({ user: ['//mirror.test/team/:_authToken=file-token'] })
    const env = {
      npm_config_registry: 'https://other.test/',
      'npm_config_//mirror.test/team/:_authToken': 'env-token',
      'npm_config_//other.test/:_authToken': 'other-token',
    }
    const opts = { cwd, homeDir: home, env }
    assert.deepEqual(resolveRegistryConfig({ ...opts, registry: 'https://mirror.test/team/npm' }), {
      registry: 'https://mirror.test/team/npm/',
      headers: { authorization: 'Bearer env-token' },
      authPath: '/team/',
    })
    assert.deepEqual(resolveRegistryConfig(opts), { registry: 'https://registry.npmjs.org/' })
    assert.deepEqual(resolveRegistryConfig({ ...opts, registry: 'https://mirror.test/elsewhere/' }), {
      registry: 'https://mirror.test/elsewhere/',
    })
  })

  test('checks the checkout itself and never reads its parent, including mixed-case Windows roots', () => {
    const { cwd, home, project, root } = layout()
    fs.writeFileSync(path.join(root, 'pnpm-workspace.yaml'), 'registry: https://outside.test/')
    fs.writeFileSync(path.join(root, '.npmrc'), '//registry.npmjs.org/:_authToken=outside')
    const boundary = process.platform === 'win32' ? project.toUpperCase() : project
    const opts = { cwd, root: boundary, homeDir: home, env: {}, readProjectNpmrc: true }
    assert.deepEqual(resolveRegistryConfig(opts), { registry: 'https://registry.npmjs.org/' })
    fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), 'registry: https://inside.test/')
    assert.deepEqual(resolveRegistryConfig(opts), { registry: 'https://inside.test/' })
  })

  test('pairs the workspace registry with matching user credentials only', () => {
    const { cwd, home, project } = layout({
      project: ['@pnpm:registry=https://other.test/', '//mirror.test/team/:_authToken=${OTHER}'],
      user: ['//mirror.test/team/:_authToken=${TOKEN}', '//mirror.test/:_authToken=broad'],
    })
    fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), 'registry: https://mirror.test/team/npm')
    const opts = { cwd, root: project, homeDir: home, readProjectNpmrc: true, env: { TOKEN: 'example', OTHER: 'ignored', npm_config_registry: 'https://other.test/' } }
    assert.deepEqual(resolveRegistryConfig(opts), {
      registry: 'https://mirror.test/team/npm/',
      headers: { authorization: 'Bearer example' },
      authPath: '/team/',
    })
    for (const registry of ['https://other.test/', 'https://mirror.test:444/team/', 'http://mirror.test/team/']) {
      assert.deepEqual(resolveRegistryConfig({ ...opts, registry }), { registry })
    }
  })

  test('bounds workspace and project credential lookup and requires explicit project opt-in', () => {
    const { cwd, home, project } = layout({ project: ['//mirror.test/:_auth=abc', `ca="${escaped(CA)}"`] })
    fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), 'registry: https://mirror.test/')
    const opts = { cwd, homeDir: home, env: {} }
    assert.deepEqual(resolveRegistryConfig(opts), { registry: 'https://mirror.test/' })
    assert.deepEqual(resolveRegistryConfig({ ...opts, readProjectNpmrc: true }), {
      registry: 'https://mirror.test/', headers: { authorization: 'Basic abc' }, authPath: '/',
    })
    for (const root of [cwd, home]) {
      assert.deepEqual(resolveRegistryConfig({ ...opts, root, readProjectNpmrc: true }), { registry: 'https://registry.npmjs.org/' })
    }
  })

  test('warns without leaking workspace values and skips parsing for an override', () => {
    const { cwd, home, project } = layout()
    const warnings: string[] = []
    const opts = { cwd, homeDir: home, env: {}, onWarning: (message: string) => warnings.push(message) }
    for (const text of ['registry: ${SECRET}', 'registry: [SECRET']) {
      fs.writeFileSync(path.join(project, 'pnpm-workspace.yaml'), text)
      assert.equal(resolveRegistryConfig(opts).registry, 'https://registry.npmjs.org/')
      assert.equal(resolveRegistryConfig({ ...opts, registry: 'https://override.test' }).registry, 'https://override.test/')
    }
    assert.equal(warnings.length, 2)
    assert.doesNotMatch(warnings.join(' '), /SECRET/)
    for (const registry of ['https://user:SECRET@mirror.test', 'https://mirror.test/?SECRET', 'file:///SECRET']) {
      assert.throws(() => resolveRegistryConfig({ ...opts, registry }), (err: Error) => !err.message.includes('SECRET'))
    }
  })
})
