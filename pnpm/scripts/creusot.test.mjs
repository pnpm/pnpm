import assert from 'node:assert/strict'
import { test } from 'node:test'
import { expectsProofs, provedFileCount, verifiedPackages, warnedTargets } from './creusot.mjs'

function member (name, dependencies) {
  return { name, dependencies }
}

test('selects the members that take creusot-std under cfg(creusot), sorted', () => {
  const metadata = {
    packages: [
      member('pnpm-zeta', [{ name: 'creusot-std', target: 'cfg(creusot)' }]),
      member('pnpm-plain', [{ name: 'serde', target: null }]),
      member('pnpm-alpha', [{ name: 'pipe-trait', target: null }, { name: 'creusot-std', target: 'cfg(creusot)' }]),
    ],
  }
  assert.deepEqual(verifiedPackages(metadata), ['pnpm-alpha', 'pnpm-zeta'])
})

test('ignores creusot-std taken under any other condition', () => {
  const metadata = {
    packages: [
      member('pnpm-unconditional', [{ name: 'creusot-std', target: null }]),
      member('pnpm-other-target', [{ name: 'creusot-std', target: 'cfg(unix)' }]),
    ],
  }
  assert.deepEqual(verifiedPackages(metadata), [])
})

test('orders a member after a verified member it depends on', () => {
  const metadata = {
    packages: [
      member('pnpm-models', [{ name: 'creusot-std', target: 'cfg(creusot)' }]),
      member('pnpm-checks', [{ name: 'pnpm-models', target: null }, { name: 'creusot-std', target: 'cfg(creusot)' }]),
      member('pnpm-alpha', [{ name: 'creusot-std', target: 'cfg(creusot)' }]),
    ],
  }
  assert.deepEqual(verifiedPackages(metadata), ['pnpm-alpha', 'pnpm-models', 'pnpm-checks'])
})

test('orders a member after a verified member it reaches through an unverified one', () => {
  const metadata = {
    packages: [
      member('pnpm-models', [{ name: 'creusot-std', target: 'cfg(creusot)' }]),
      member('pnpm-plain', [{ name: 'pnpm-models', target: null }]),
      member('pnpm-checks', [{ name: 'pnpm-plain', target: null }, { name: 'creusot-std', target: 'cfg(creusot)' }]),
    ],
  }
  assert.deepEqual(verifiedPackages(metadata), ['pnpm-models', 'pnpm-checks'])
})

test('orders no member by a dev-dependency', () => {
  const metadata = {
    packages: [
      member('pnpm-models', [{ name: 'creusot-std', target: 'cfg(creusot)' }]),
      member('pnpm-checks', [{ name: 'pnpm-models', target: null, kind: 'dev' }, { name: 'creusot-std', target: 'cfg(creusot)' }]),
    ],
  }
  assert.deepEqual(verifiedPackages(metadata), ['pnpm-checks', 'pnpm-models'])
})

test('reads the number of proved files from the why3find summary', () => {
  assert.equal(provedFileCount('    Finished `dev` profile\nProved (23 files) ✔\n'), 23)
  assert.equal(provedFileCount('Proved (1 file) ✔\n'), 1)
})

test('counts no proved files when why3find found none to prove', () => {
  assert.equal(provedFileCount('Warning: No files to prove\nSummary:\nWarning: No files to prove\n'), 0)
})

test('expects proofs unless the arguments stop cargo creusot before proving', () => {
  assert.equal(expectsProofs([]), true)
  assert.equal(expectsProofs(['--no-cache']), true)
  assert.equal(expectsProofs(['--only', 'coma']), false)
  assert.equal(expectsProofs(['--only=coma']), false)
  assert.equal(expectsProofs(['--only', 'prove']), true)
  assert.equal(expectsProofs(['--only=prove']), true)
  assert.equal(expectsProofs(['--dry-run-why3find']), false)
})

test('names each target cargo reports compiler warnings for', () => {
  const output = [
    'warning: unused import: `lowered`',
    'warning: `pnpm-strongly-connected-components` (lib) generated 1 warning (run `cargo fix --lib -p pnpm-strongly-connected-components` to apply 1 suggestion)',
    'warning: `pnpm-creusot-models` (lib test) generated 2 warnings',
    '',
  ].join('\n')
  assert.deepEqual(warnedTargets(output), [
    'pnpm-strongly-connected-components (lib)',
    'pnpm-creusot-models (lib test)',
  ])
})

test('leaves out cargo\'s own manifest warnings', () => {
  const output = [
    'warning: Cargo.toml: unused manifest key `lints.cargo` (may be supported in a future version)',
    'warning: workspace (manifest) generated 1 warning',
    'warning: `pnpm-reporter` (manifest) generated 1 warning',
    '    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.80s',
    '',
  ].join('\n')
  assert.deepEqual(warnedTargets(output), [])
})

test('reads a warning summary cargo printed in colour', () => {
  const output = '\u001b[1m\u001b[33mwarning\u001b[0m: `pnpm-shell-quote` (lib) generated 1 warning (run `cargo fix --lib -p pnpm-shell-quote` to apply 1 suggestion)\n'
  assert.deepEqual(warnedTargets(output), ['pnpm-shell-quote (lib)'])
})
