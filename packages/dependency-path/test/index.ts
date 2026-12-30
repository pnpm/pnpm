/// <reference path="../../../__typings__/index.d.ts"/>
import { createShortHash } from '@pnpm/crypto.hash'
import {
  depPathToFilename,
  hasDependencyWithRenamedDir,
  getPkgIdWithPatchHash,
  isAbsolute,
  parse,
  refToRelative,
  tryGetPackageId,
  removeSuffix,
} from '@pnpm/dependency-path'
import { type DepPath } from '@pnpm/types'

test('isAbsolute()', () => {
  expect(isAbsolute('/foo/1.0.0')).toBeFalsy()
  expect(isAbsolute('registry.npmjs.org/foo/1.0.0')).toBeTruthy()
})

test('parse()', () => {
  /* eslint-disable @typescript-eslint/no-explicit-any */
  expect(() => parse(undefined as any)).toThrow(/got `undefined`/)
  expect(() => parse({} as any)).toThrow(/got `object`/)
  expect(() => parse(1 as any)).toThrow(/got `number`/)
  /* eslint-enable @typescript-eslint/no-explicit-any */
  expect(parse('foo@1.0.0')).toStrictEqual({
    name: 'foo',
    peerDepGraphHash: undefined,
    version: '1.0.0',
    patchHash: undefined,
  })

  expect(parse('@foo/bar@1.0.0')).toStrictEqual({
    name: '@foo/bar',
    peerDepGraphHash: undefined,
    version: '1.0.0',
    patchHash: undefined,
  })

  expect(parse('foo@1.0.0(@types/babel__core@7.1.14)')).toStrictEqual({
    name: 'foo',
    peerDepGraphHash: '(@types/babel__core@7.1.14)',
    version: '1.0.0',
    patchHash: undefined,
  })

  expect(parse('foo@1.0.0(@types/babel__core@7.1.14)(foo@1.0.0)')).toStrictEqual({
    name: 'foo',
    peerDepGraphHash: '(@types/babel__core@7.1.14)(foo@1.0.0)',
    version: '1.0.0',
    patchHash: undefined,
  })

  expect(parse('@(-.-)/foo@1.0.0(@types/babel__core@7.1.14)(foo@1.0.0)')).toStrictEqual({
    name: '@(-.-)/foo',
    peerDepGraphHash: '(@types/babel__core@7.1.14)(foo@1.0.0)',
    version: '1.0.0',
    patchHash: undefined,
  })

  expect(parse('tar-pkg@file:../tar-pkg-1.0.0.tgz')).toStrictEqual({
    name: 'tar-pkg',
    nonSemverVersion: 'file:../tar-pkg-1.0.0.tgz',
    peerDepGraphHash: undefined,
    patchHash: undefined,
  })

  expect(parse('foo@1.0.0(patch_hash=0000)(@types/babel__core@7.1.14)')).toStrictEqual({
    name: 'foo',
    peerDepGraphHash: '(@types/babel__core@7.1.14)',
    version: '1.0.0',
    patchHash: '(patch_hash=0000)',
  })
})

test('refToRelative()', () => {
  expect(refToRelative('1.3.0', '@most/multicast')).toEqual('@most/multicast@1.3.0')
  expect(refToRelative('1.3.0', 'most')).toEqual('most@1.3.0')
  expect(refToRelative('m@1.3.0', 'most')).toEqual('m@1.3.0')
  expect(refToRelative('@most/multicast@1.3.0', 'most')).toEqual('@most/multicast@1.3.0')
  expect(refToRelative('@most/multicast@1.3.0', '@most/multicast')).toEqual('@most/multicast@1.3.0')
  expect(refToRelative('@most/multicast@1.3.0(@foo/bar@1.0.0)', '@most/multicast')).toEqual('@most/multicast@1.3.0(@foo/bar@1.0.0)')
  expect(refToRelative('@most/multicast@1.3.0(@foo/bar@1.0.0)(@foo/qar@1.0.0)', '@most/multicast')).toEqual('@most/multicast@1.3.0(@foo/bar@1.0.0)(@foo/qar@1.0.0)')
  // linked dependencies don't have a relative path
  expect(refToRelative('link:../foo', 'foo')).toBeNull()
  expect(refToRelative('file:../tarball.tgz', 'foo')).toEqual('foo@file:../tarball.tgz')
  expect(refToRelative('1.3.0(@foo/bar@1.0.0)', '@qar/bar')).toEqual('@qar/bar@1.3.0(@foo/bar@1.0.0)')
  expect(refToRelative('1.3.0(@foo/bar@1.0.0)(@foo/qar@1.0.0)', '@qar/bar')).toEqual('@qar/bar@1.3.0(@foo/bar@1.0.0)(@foo/qar@1.0.0)')
})

test('depPathToFilename()', () => {
  expect(depPathToFilename('/foo@1.0.0', 120)).toBe('foo@1.0.0')
  expect(depPathToFilename('/@foo/bar@1.0.0', 120)).toBe('@foo+bar@1.0.0')
  expect(depPathToFilename('github.com/something/foo/0000?v=1', 120)).toBe('github.com+something+foo+0000+v=1')
  expect(depPathToFilename('\\//:*?"<>|', 120)).toBe('++++++++++')
  expect(depPathToFilename('/foo@1.0.0(react@16.0.0)(react-dom@16.0.0)', 120)).toBe('foo@1.0.0_react@16.0.0_react-dom@16.0.0')
  expect(depPathToFilename('/foo@1.0.0(react@16.0.0(react-dom@1.0.0))(react-dom@16.0.0)', 120)).toBe('foo@1.0.0_react@16.0.0_react-dom@1.0.0__react-dom@16.0.0')

  const filename = depPathToFilename('file:test/foo-1.0.0.tgz_foo@2.0.0', 120)
  expect(filename).toMatch(/^file\+test\+foo-1\.0\.0\.tgz_foo@2\.0\.0_[0-9a-f]{32}$/)
  expect(depPathToFilename('foo@file:packages/foo_bar', 120)).toBe('foo@file+packages+foo_bar')

  expect(depPathToFilename('foo@file:packages/foo(react@18.0.0)', 120)).toBe('foo@file+packages+foo_react@18.0.0')
  expect(depPathToFilename('abcd/'.repeat(200), 120)).toBe('abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+abcd+ab_e7c10c3598ebbc0ca640b6524c68e602') // cspell:disable-line
  expect(depPathToFilename('/JSONSteam@1.0.0', 120)).toBe('JSONSteam@1.0.0_533d3b11e9111b7a24f914844c021ddf') // cspell:disable-line

  expect(depPathToFilename('foo@git+https://github.com/something/foo', 120)).toBe('foo@git+https+++github.com+something+foo')
})

test.each([
  ['objects/trusted/package.tgz', 'objects/trusted+package.tgz'],
  ['pkg(1).tgz', 'pkg_1_.tgz'],
  ['a.tgz(peer@1.0.0)', 'a.tgz_peer@1.0.0'],
])('depPathToFilename() keeps %s separate from %s', (first, second) => {
  for (const limit of [60, 120]) {
    const prefix = 'pkg@https://example.com/'
    expect(depPathToFilename(prefix + first, limit)).not.toBe(depPathToFilename(prefix + second, limit))
  }
})

test('a literal hash suffix cannot imitate a generated directory name', () => {
  const hashed = depPathToFilename('pkg@https://example.com/t+p.tgz', 120)
  expect(hashed).toMatch(/_[0-9a-f]{32}$/)
  expect(depPathToFilename(`pkg@https://example.com/t/p.tgz${hashed.slice(-33)}`, 120)).not.toBe(hashed)
})

test.each([
  'foo@git+https://github.com/something/foo#1234',
  'foo@https://codeload.github.com/something/foo/tar.gz/1234#path:packages/foo',
])('hashes the original Git dependency path %s', (depPath) => {
  expect(depPathToFilename(depPath, 120)).toMatch(`_${createShortHash(depPath)}`)
})

test('only parents of dependencies with changed filenames need their links checked', () => {
  expect(hasDependencyWithRenamedDir({ foo: '1.0.0', bar: 'link:../a+b', baz: 'file:packages/baz' })).toBe(false)
  expect(hasDependencyWithRenamedDir({ foo: 'file:../a+b.tgz' })).toBe(true)
  expect(hasDependencyWithRenamedDir({ alias: 'foo@https://example.com/a.tgz(peer@1.0.0)' })).toBe(true)
  expect(hasDependencyWithRenamedDir({ foo: '1.0.0(peer@file:..)' })).toBe(true)
})

test('depPathToFilename() escapes Windows trailing dots and spaces', () => {
  expect(depPathToFilename('pkg@file:.', 120)).toBe(`pkg@file++_${createShortHash('pkg@file+.')}`)
  expect(depPathToFilename('parent-pkg@file:..', 120)).not.toBe(depPathToFilename('parent-pkg@file:++', 120))

  for (const depPath of ['pkg@file:./a.', 'pkg@file:../weird. . ', 'pkg@file:../dir ', `pkg@file:${'a'.repeat(60)}.`]) {
    const name = depPathToFilename(depPath, 60)
    expect(name).not.toMatch(/[. ]$/)
    expect(name.length).toBeLessThanOrEqual(60)
    expect(name).not.toBe(depPathToFilename(depPath.replace(/[. ]+$/, ''), 60))
  }
})

test('tryGetPackageId', () => {
  expect(tryGetPackageId('/foo@1.0.0(@types/babel__core@7.1.14)' as DepPath)).toEqual('/foo@1.0.0')
  expect(tryGetPackageId('/foo@1.0.0(@types/babel__core@7.1.14(is-odd@1.0.0))' as DepPath)).toEqual('/foo@1.0.0')
  expect(tryGetPackageId('/@(-.-)/foo@1.0.0(@types/babel__core@7.1.14)' as DepPath)).toEqual('/@(-.-)/foo@1.0.0')
  expect(tryGetPackageId('foo@1.0.0(patch_hash=xxxx)(@types/babel__core@7.1.14)' as DepPath)).toEqual('foo@1.0.0')
})

test('getPkgIdWithPatchHash', () => {
  // Runtime dependency
  expect(getPkgIdWithPatchHash('node@runtime:24.11.1' as DepPath)).toBe('node@runtime:24.11.1')

  // Regular packages
  expect(getPkgIdWithPatchHash('foo@1.0.0' as DepPath)).toBe('foo@1.0.0')

  // Packages with patch hash
  expect(getPkgIdWithPatchHash('foo@1.0.0(patch_hash=xxxx)' as DepPath)).toBe('foo@1.0.0(patch_hash=xxxx)')

  // Packages with peer dependencies (should remove peer dependencies)
  expect(getPkgIdWithPatchHash('foo@1.0.0(@types/babel__core@7.1.14)' as DepPath)).toBe('foo@1.0.0')

  // Packages with both patch hash and peer dependencies (should keep patch hash, remove peer dependencies)
  expect(getPkgIdWithPatchHash('foo@1.0.0(patch_hash=xxxx)(@types/babel__core@7.1.14)' as DepPath)).toBe('foo@1.0.0(patch_hash=xxxx)')

  // Scoped packages
  expect(getPkgIdWithPatchHash('@foo/bar@1.0.0' as DepPath)).toBe('@foo/bar@1.0.0')

  // Scoped packages with patch hash
  expect(getPkgIdWithPatchHash('@foo/bar@1.0.0(patch_hash=yyyy)' as DepPath)).toBe('@foo/bar@1.0.0(patch_hash=yyyy)')

  // Scoped packages with peer dependencies
  expect(getPkgIdWithPatchHash('@foo/bar@1.0.0(@types/node@18.0.0)' as DepPath)).toBe('@foo/bar@1.0.0')

  // Scoped packages with both patch hash and peer dependencies
  expect(getPkgIdWithPatchHash('@foo/bar@1.0.0(patch_hash=zzzz)(@types/node@18.0.0)' as DepPath)).toBe('@foo/bar@1.0.0(patch_hash=zzzz)')
})

test('removeSuffix', () => {
  expect(removeSuffix('foo@1.0.0(patch_hash=0000)(@types/babel__core@7.1.14)')).toBe('foo@1.0.0')
})
test.each(['https://example.com/', 'file:'])('distinguishes escaped %s paths in peer suffixes', (scheme) => {
  const first = `foo@1.0.0(peer@${scheme}a+b)`
  const second = `foo@1.0.0(peer@${scheme}a/b)`
  expect(depPathToFilename(first, 120)).not.toBe(depPathToFilename(second, 120))
})

test.each([
  ['(bar@1.0.0)', '_bar@1.0.0'],
  ['(@scope/bar@1.0.0)', '_@scope/bar@1.0.0'],
  ['(patch_hash=0000)', '_patch_hash=0000'],
  ['(bar@1.0.0)(qar@1.0.0)', '_bar@1.0.0(qar@1.0.0)'],
])('distinguishes a file dependency with the suffix %s from the literal path %s', (suffix, literal) => {
  expect(depPathToFilename(`foo@file:pkg${suffix}`, 120)).not.toBe(depPathToFilename(`foo@file:pkg${literal}`, 120))
})
