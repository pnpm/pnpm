import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { describe, test } from 'node:test'

import { detectInstallOrigin, findShadowingPnpm, pnpmHomeDir, renderShadowingPnpmWarning } from '../lib/shadowingPnpm.js'

// The file name a PATH lookup for `pnpm` accepts on this platform.
const PNPM = process.platform === 'win32' ? 'pnpm.cmd' : 'pnpm'

function tempRoot (): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'get-pnpm-shadowing-'))
}

function writeExecutable (dir: string, name: string, contents = ''): string {
  fs.mkdirSync(dir, { recursive: true })
  const file = path.join(dir, name)
  fs.writeFileSync(file, contents, { mode: 0o755 })
  return file
}

function pathEnv (dirs: string[]): string {
  return dirs.join(path.delimiter)
}

/** The environment with `pathValue` as its only PATH, however Windows spells the variable. */
function withPath (pathValue: string): NodeJS.ProcessEnv {
  const others = Object.entries(process.env).filter(([name]) => name.toUpperCase() !== 'PATH')
  return { ...Object.fromEntries(others), PATH: pathValue }
}

describe('findShadowingPnpm', () => {
  test('nothing shadows without a PATH', () => {
    assert.deepEqual(findShadowingPnpm(tempRoot(), { pathEnv: undefined }), [])
  })

  test('nothing shadows when the pnpm home bin comes first', () => {
    const home = tempRoot()
    const bin = path.join(home, 'bin')
    writeExecutable(bin, PNPM)
    const other = path.join(tempRoot(), 'other')
    writeExecutable(other, PNPM)

    assert.deepEqual(findShadowingPnpm(home, { pathEnv: pathEnv([bin, other]) }), [])
  })

  test('nothing shadows when no pnpm is on the PATH', () => {
    const empty = path.join(tempRoot(), 'empty')
    fs.mkdirSync(empty)

    assert.deepEqual(findShadowingPnpm(tempRoot(), { pathEnv: pathEnv([empty]) }), [])
  })

  test('a pnpm ahead of the pnpm home bin shadows it', () => {
    const home = tempRoot()
    const bin = path.join(home, 'bin')
    writeExecutable(bin, PNPM)
    const other = path.join(tempRoot(), 'other')
    const executable = writeExecutable(other, PNPM)

    assert.deepEqual(findShadowingPnpm(home, { pathEnv: pathEnv([other, bin]) }), [{
      executable,
      origin: 'unknown',
      binOnPath: true,
    }])
  })

  test('a pnpm shadows a pnpm home bin that is not on the PATH yet', () => {
    const other = path.join(tempRoot(), 'other')
    const executable = writeExecutable(other, PNPM)

    assert.deepEqual(findShadowingPnpm(tempRoot(), { pathEnv: pathEnv([other]) }), [{
      executable,
      origin: 'unknown',
      binOnPath: false,
    }])
  })

  // The v10 layout links `pnpm` straight into the pnpm home directory; that is
  // pnpm's own, not another installer's.
  test('a pnpm in the pnpm home directory is pnpm itself', () => {
    const home = tempRoot()
    writeExecutable(home, PNPM)

    assert.deepEqual(findShadowingPnpm(home, { pathEnv: pathEnv([home]) }), [])
  })

  test('a symlink into the pnpm home bin is pnpm itself', () => {
    const home = tempRoot()
    const bin = path.join(home, 'bin')
    const executable = writeExecutable(bin, PNPM)
    const links = path.join(tempRoot(), 'links')
    fs.mkdirSync(links)
    fs.symlinkSync(executable, path.join(links, PNPM))

    assert.deepEqual(findShadowingPnpm(home, { pathEnv: pathEnv([links, bin]) }), [])
  })

  test('looks up every PATHEXT extension on Windows', () => {
    const other = path.join(tempRoot(), 'other')
    const executable = writeExecutable(other, 'pnpm.CMD')

    assert.equal(
      findShadowingPnpm(tempRoot(), { pathEnv: other, platform: 'win32', pathExt: '.EXE;.CMD' })[0]?.executable,
      path.join(other, 'pnpm.CMD')
    )
    assert.equal(fs.existsSync(executable), true)
  })

  test('names a Windows executable as it is spelled on disk, not in PATHEXT', () => {
    const other = path.join(tempRoot(), 'other')
    const executable = writeExecutable(other, 'pnpm.cmd')

    assert.equal(
      findShadowingPnpm(tempRoot(), { pathEnv: other, platform: 'win32', pathExt: '.EXE;.CMD' })[0]?.executable,
      executable
    )
  })

  test('only PowerShell finds a pnpm.ps1 ahead of the installed pnpm when PATHEXT omits .PS1', () => {
    const root = tempRoot()
    const home = path.join(root, 'home')
    const bin = path.join(home, 'bin')
    const other = path.join(root, 'other')
    const executable = writeExecutable(other, 'pnpm.PS1')
    writeExecutable(bin, 'pnpm.cmd')

    assert.deepEqual(findShadowingPnpm(home, {
      pathEnv: `${other};${bin}`,
      platform: 'win32',
      pathExt: '.EXE;.CMD',
    }), [{
      executable,
      origin: 'unknown',
      binOnPath: true,
      shell: 'PowerShell',
    }])
  })

  test('PowerShell prefers pnpm.ps1 to pnpm.cmd when .CMD precedes .PS1 in PATHEXT', () => {
    const other = tempRoot()
    const commandPromptShim = writeExecutable(other, 'pnpm.cmd', '@corepack pnpm %*\r\n')
    const powerShellShim = writeExecutable(other, 'pnpm.ps1')

    assert.deepEqual(findShadowingPnpm(tempRoot(), {
      pathEnv: other,
      platform: 'win32',
      pathExt: '.CMD;.PS1',
    }), [{
      executable: commandPromptShim,
      origin: 'corepack',
      binOnPath: false,
      shell: 'Command Prompt',
    }, {
      executable: powerShellShim,
      origin: 'unknown',
      binOnPath: false,
      shell: 'PowerShell',
    }])
  })

  test('reports the shims that npm writes for both shells once', () => {
    const npmDir = tempRoot()
    const executable = writeExecutable(npmDir, 'pnpm.cmd', '"%dp0%\\node_modules\\pnpm\\bin\\pnpm.mjs" %*\r\n')
    writeExecutable(npmDir, 'pnpm.ps1', '& "$basedir/node_modules/pnpm/bin/pnpm.mjs" $args\n')

    assert.deepEqual(findShadowingPnpm(tempRoot(), {
      pathEnv: npmDir,
      platform: 'win32',
      pathExt: '.EXE;.CMD',
    }), [{
      executable,
      origin: 'npm',
      binOnPath: false,
    }])
  })

  test('names both PATH entries when each shell finds the same directory through its own', () => {
    const root = tempRoot()
    const npmDir = path.join(root, 'npm')
    const alias = path.join(root, 'alias')
    writeExecutable(npmDir, 'pnpm.cmd')
    writeExecutable(npmDir, 'pnpm.ps1')
    fs.symlinkSync(npmDir, alias, 'junction')

    assert.deepEqual(findShadowingPnpm(tempRoot(), {
      pathEnv: `"${npmDir}";${alias}`,
      platform: 'win32',
      pathExt: '.CMD',
    }).map(({ executable, shell }) => ({ executable, shell })), [
      { executable: path.join(npmDir, 'pnpm.cmd'), shell: 'Command Prompt' },
      { executable: path.join(alias, 'pnpm.ps1'), shell: 'PowerShell' },
    ])
  })

  test('reports a Command Prompt warning for a shim in a quoted Windows PATH directory', () => {
    const root = tempRoot()
    const home = path.join(root, 'pnpm home')
    const bin = path.join(home, 'bin')
    writeExecutable(bin, 'pnpm.cmd')
    for (const name of ['existing shim', 'existing;shim']) {
      const directory = path.join(root, name)
      const executable = writeExecutable(directory, 'pnpm.cmd')
      const matches = findShadowingPnpm(home, {
        pathEnv: `"${directory}";"${bin}"`,
        platform: 'win32',
        pathExt: '.CMD',
      })
      assert.deepEqual(matches, [{
        executable,
        origin: 'unknown',
        binOnPath: true,
        shell: 'Command Prompt',
      }])
      assert.match(renderShadowingPnpmWarning(matches[0], home), /"pnpm" in Command Prompt/)
    }
  })

  test('keeps both matches when a quoted directory changes the Windows PATH lookup', () => {
    const root = tempRoot()
    const home = path.join(root, 'pnpm home')
    const quoted = path.join(root, 'quoted shim')
    const other = path.join(root, 'other shim')
    const bin = path.join(home, 'bin')
    const commandPromptShim = writeExecutable(quoted, 'pnpm.cmd')
    const powerShellShim = writeExecutable(other, 'pnpm.cmd')
    writeExecutable(bin, 'pnpm.cmd')

    assert.deepEqual(findShadowingPnpm(home, {
      pathEnv: `"${quoted}";${other};${bin}`,
      platform: 'win32',
      pathExt: '.CMD',
    }), [{
      executable: commandPromptShim,
      origin: 'unknown',
      binOnPath: true,
      shell: 'Command Prompt',
    }, {
      executable: powerShellShim,
      origin: 'unknown',
      binOnPath: true,
      shell: 'PowerShell',
    }])
  })

  test('reports a plain warning when a quoted Windows PATH directory changes nothing', () => {
    const root = tempRoot()
    const home = path.join(root, 'pnpm home')
    const other = path.join(root, 'other shim')
    const bin = path.join(home, 'bin')
    const executable = writeExecutable(other, 'pnpm.cmd')
    writeExecutable(bin, 'pnpm.cmd')

    assert.deepEqual(findShadowingPnpm(home, {
      pathEnv: `${other};"${path.join(root, 'no shim')}";${bin}`,
      platform: 'win32',
      pathExt: '.CMD',
    }), [{
      executable,
      origin: 'unknown',
      binOnPath: true,
    }])
  })

  describe('on Windows', { skip: process.platform !== 'win32' }, () => {
    for (const name of ['existing shim', 'existing;shim']) {
      test(`warns about the pnpm found by each shell when a quoted "${name}" directory changes the lookup`, () => {
        const root = tempRoot()
        const home = path.join(root, 'home')
        const bin = path.join(home, 'bin')
        writeExecutable(bin, 'pnpm.cmd', '@echo own\r\n')
        const commandPromptShim = writeExecutable(path.join(root, name), 'pnpm.cmd', '@echo quoted\r\n')
        const powerShellShim = writeExecutable(path.join(root, 'unquoted shim'), 'pnpm.cmd', '@echo unquoted\r\n')
        const system32 = path.join(process.env.SystemRoot!, 'System32')
        const quotedPath = `"${path.dirname(commandPromptShim)}";${path.dirname(powerShellShim)};${bin};${system32}`
        const runPnpm = (shell: string, args: string[]): string =>
          execFileSync(shell, [...args, 'pnpm'], { cwd: root, env: withPath(quotedPath), encoding: 'utf8' }).trim()

        assert.equal(runPnpm(path.join(system32, 'cmd.exe'), ['/d', '/c']), 'quoted')
        assert.equal(
          runPnpm(path.join(system32, 'WindowsPowerShell', 'v1.0', 'powershell.exe'), ['-NoProfile', '-NonInteractive', '-Command']),
          'unquoted'
        )

        const matches = findShadowingPnpm(home, { pathEnv: quotedPath })
        const warnings = matches.map((match) => renderShadowingPnpmWarning(match, home)).join('\n')
        assert.ok(warnings.includes(`"pnpm" in Command Prompt is ${commandPromptShim}`), warnings)
        assert.ok(warnings.includes(`"pnpm" in PowerShell is ${powerShellShim}`), warnings)
      })
    }
  })
})

describe('detectInstallOrigin', () => {
  for (const [relative, expected] of [
    ['opt/homebrew/lib/node_modules/pnpm/bin/pnpm.mjs', 'npm'],
    ['opt/homebrew/Cellar/pnpm/12.6.0/bin/pnpm', 'homebrew'],
    ['usr/local/lib/node_modules/corepack/shims/pnpm', 'corepack'],
    ['home/me/.volta/bin/pnpm', 'volta'],
    ['Users/me/scoop/shims/pnpm.cmd', 'scoop'],
    ['home/me/bin/pnpm', 'unknown'],
  ]) {
    test(`is read off the path ${relative}`, () => {
      assert.equal(detectInstallOrigin(path.join(tempRoot(), relative)), expected)
    })
  }

  test('follows a symlink to its target', () => {
    const root = tempRoot()
    const target = writeExecutable(path.join(root, 'lib', 'node_modules', 'pnpm', 'bin'), 'pnpm.mjs')
    const link = path.join(root, 'bin', 'pnpm')
    fs.mkdirSync(path.dirname(link))
    fs.symlinkSync(target, link)

    assert.equal(detectInstallOrigin(link), 'npm')
  })

  // Windows shims are `.cmd` scripts in a directory that says nothing about
  // their origin (`%APPDATA%\npm`), so the script's target decides.
  test('reads a shim script for its target', () => {
    const root = tempRoot()
    const npmShim = writeExecutable(path.join(root, 'npm'), 'pnpm.cmd', '@ECHO off\r\n"%~dp0\\node.exe" "%~dp0\\node_modules\\pnpm\\bin\\pnpm.cjs" %*\r\n')
    assert.equal(detectInstallOrigin(npmShim), 'npm')

    const corepackShim = writeExecutable(path.join(root, 'node'), 'pnpm', '#!/bin/sh\nexec corepack pnpm "$@"\n')
    assert.equal(detectInstallOrigin(corepackShim), 'corepack')

    const plain = writeExecutable(path.join(root, 'plain'), 'pnpm', '#!/bin/sh\nexit 0\n')
    assert.equal(detectInstallOrigin(plain), 'unknown')
  })
})

describe('pnpmHomeDir', () => {
  test('recognizes its own Windows executable when PNPM_HOME references another variable', () => {
    const root = tempRoot()
    const bin = path.join(root, 'pnpm', 'bin')
    writeExecutable(bin, 'pnpm.exe')
    const home = pnpmHomeDir({
      PNPM_HOME: path.join('%base%', 'pnpm'),
      BASE: '%USERPROFILE%',
      USERPROFILE: root,
      XDG_DATA_HOME: '%UNSET%',
    }, 'win32', '12.8.0')

    assert.deepEqual(findShadowingPnpm(home, { pathEnv: bin, platform: 'win32', pathExt: '.EXE' }), [])
    assert.equal(home, path.join(root, 'pnpm'))
  })

  test('expands Windows data directories only when needed and leaves Unix paths literal', () => {
    const env = { PNPM_HOME: '%EMPTY%', EMPTY: '', XDG_DATA_HOME: '%DATA%', DATA: 'D:\\Data', LOCALAPPDATA: '%UNSET%' }
    assert.equal(pnpmHomeDir(env, 'win32', '12.31.0'), path.join(env.DATA, 'pnpm'))
    assert.equal(pnpmHomeDir({ LOCALAPPDATA: '%DATA%', DATA: env.DATA }, 'win32', '11.28.1'), path.join(env.DATA, 'pnpm'))
    assert.equal(pnpmHomeDir(env, 'linux', '12.31.0'), '%EMPTY%')
  })

  test('keeps literal paths with older versions of pnpm setup on Windows', () => {
    for (const version of ['10.34.6', '11.28.0', '12.7.0']) {
      const env = { PNPM_HOME: '%DATA%\\pnpm', DATA: 'D:\\Data' }
      assert.equal(pnpmHomeDir(env, 'win32', version), env.PNPM_HOME)
      assert.equal(pnpmHomeDir({ PNPM_HOME: '%MISSING%' }, 'win32', version), '%MISSING%')
    }
  })

  test('takes PNPM_HOME first, then XDG_DATA_HOME, then the platform default', () => {
    assert.equal(pnpmHomeDir({ PNPM_HOME: '/opt/pnpm', XDG_DATA_HOME: '/data' }, 'linux', '12.31.0'), '/opt/pnpm')
    assert.equal(pnpmHomeDir({ XDG_DATA_HOME: '/data' }, 'darwin', '12.31.0'), path.join('/data', 'pnpm'))
    assert.equal(pnpmHomeDir({}, 'darwin', '12.31.0'), path.join(os.homedir(), 'Library', 'pnpm'))
    assert.equal(pnpmHomeDir({}, 'linux', '12.31.0'), path.join(os.homedir(), '.local', 'share', 'pnpm'))
    assert.equal(pnpmHomeDir({ LOCALAPPDATA: 'C:\\Users\\me\\AppData\\Local' }, 'win32', '12.31.0'), path.join('C:\\Users\\me\\AppData\\Local', 'pnpm'))
  })
})

describe('renderShadowingPnpmWarning', () => {
  test('names the removal command and the PATH order', () => {
    const home = path.join('/home', 'me', '.local', 'share', 'pnpm')
    const bin = path.join(home, 'bin')
    const executable = path.join('/opt', 'homebrew', 'bin', 'pnpm')
    assert.equal(
      renderShadowingPnpmWarning({ executable, origin: 'npm', binOnPath: true }, home),
      `Warning: "pnpm" on PATH is ${executable} (installed with npm), which comes before ${bin}.\n` +
      `Your shell keeps running that pnpm, not the one pnpm installed to ${bin}.\n` +
      `To finish switching, run "npm uninstall -g pnpm" or move ${bin} ahead of ${path.dirname(executable)} in PATH.`
    )
  })

  test('only reorders the PATH for an unknown origin', () => {
    const home = path.join('/home', 'me', '.local', 'share', 'pnpm')
    const bin = path.join(home, 'bin')
    const executable = path.join('/usr', 'local', 'bin', 'pnpm')
    assert.equal(
      renderShadowingPnpmWarning({ executable, origin: 'unknown', binOnPath: false }, home),
      `Warning: "pnpm" on PATH is ${executable} (not installed by pnpm), and ${bin} is not on PATH yet.\n` +
      `Once a new shell adds it, it has to come first: move ${bin} ahead of ${path.dirname(executable)} in PATH.`
    )
  })

  test('leaves adding the bin directory to the user when setup left PATH alone', () => {
    const home = path.join('/home', 'me', '.local', 'share', 'pnpm')
    const bin = path.join(home, 'bin')
    const executable = path.join('/usr', 'local', 'bin', 'pnpm')
    assert.equal(
      renderShadowingPnpmWarning({ executable, origin: 'unknown', binOnPath: false }, home, { modifiedPath: false }),
      `Warning: "pnpm" on PATH is ${executable} (not installed by pnpm), and ${bin} is not on PATH yet.\n` +
      `When you add it, it has to come first: move ${bin} ahead of ${path.dirname(executable)} in PATH.`
    )
  })
})
