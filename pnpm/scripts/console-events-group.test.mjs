import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

// The `console-events` test group of `.config/nextest.toml` selects tests by
// name, and nextest accepts a filter that matches nothing. These checks fail
// when a rename leaves the group's filter behind.

const repo = path.resolve(fileURLToPath(new URL('../..', import.meta.url)))
const suite = path.join(repo, 'pnpm/crates/cli/tests/suite')

function consoleEventsFilter () {
  const config = fs.readFileSync(path.join(repo, '.config/nextest.toml'), 'utf8')
  const override = config.match(/filter = '([^']*)'\ntest-group = 'console-events'/)
  assert.ok(override != null, 'an override must put tests in the console-events group')
  return override[1]
}

function testPatterns () {
  return [...consoleEventsFilter().matchAll(/test\(\/(.+?)\/\)/g)].map(([, pattern]) => new RegExp(pattern))
}

function suiteFiles () {
  return fs.readdirSync(suite, { recursive: true })
    .filter(file => file.endsWith('.rs'))
    .map(file => {
      const source = fs.readFileSync(path.join(suite, file), 'utf8')
      return { file, source, tests: declaredTests(modulePath(file), source) }
    })
}

function modulePath (file) {
  const segments = file.replace(/\.rs$/, '').split(path.sep)
  if (segments.at(-1) === 'mod') segments.pop()
  return segments.join('::')
}

function declaredTests (module, source) {
  const declarations = source.matchAll(/#\[(?:tokio::)?test[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:async\s+)?fn\s+(\w+)/g)
  return [...declarations].map(([, name]) => `${module}::${name}`)
}

test('the console-events group selects the binary that holds the suite', () => {
  assert.ok(consoleEventsFilter().includes('binary_id(pnpm-cli::suite)'))
  assert.match(fs.readFileSync(path.join(repo, 'pnpm/crates/cli/Cargo.toml'), 'utf8'), /^name = "pnpm-cli"$/m)
  assert.ok(fs.existsSync(path.join(suite, 'main.rs')), 'the suite test binary is pnpm/crates/cli/tests/suite')
})

test('every console-events pattern matches a test in the suite', () => {
  const tests = suiteFiles().flatMap(file => file.tests)
  for (const pattern of testPatterns()) {
    assert.ok(tests.some(name => pattern.test(name)), `test(${pattern}) matches no test in the suite`)
  }
})

test('every test of a suite file with a private console is in the console-events group', () => {
  const patterns = testPatterns()
  const consoleFiles = suiteFiles().filter(file => file.tests.length > 0 && file.source.includes('PrivateConsole'))
  assert.ok(consoleFiles.length > 0, 'no suite file uses PrivateConsole')
  for (const { file, tests } of consoleFiles) {
    for (const name of tests) {
      assert.ok(patterns.some(pattern => pattern.test(name)),
        `${file} uses PrivateConsole, but its test ${name} is not in the console-events group`)
    }
  }
})
