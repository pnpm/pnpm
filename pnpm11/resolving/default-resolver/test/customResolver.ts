/// <reference path="../../../__typings__/index.d.ts"/>
import { expect, jest, test } from '@jest/globals'
import type { CustomResolver, WantedDependency } from '@pnpm/hooks.types'
import { createResolver } from '@pnpm/resolving.default-resolver'
import type { PkgResolutionId } from '@pnpm/types'

test('custom resolver intercepts matching packages', async () => {
  const customResolver: CustomResolver = {
    canResolve: (wantedDependency: WantedDependency) => {
      return wantedDependency.alias === 'test-package'
    },
    // eslint-disable-next-line @typescript-eslint/no-explicit-any -- the test resolver ignores its options
    resolve: async (wantedDependency: WantedDependency, _opts: any) => {
      return {
        id: `custom:${wantedDependency.alias}@${wantedDependency.bareSpecifier}`,
        resolution: {
          type: 'directory',
          directory: '/test/path',
        },
      }
    },
  }

  const fetchFromRegistry = async (): Promise<Response> => new Response('')
  const getAuthHeader = () => undefined

  const { resolve } = createResolver(fetchFromRegistry, getAuthHeader, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  const result = await resolve(
    { alias: 'test-package', bareSpecifier: '1.0.0' },
    {
      lockfileDir: '/test',
      projectDir: '/test',
      preferredVersions: {},
    }
  )

  expect(result.id).toBe('custom:test-package@1.0.0')
  expect(result.resolvedVia).toBe('custom-resolver')
})

test('custom resolver with synchronous methods', async () => {
  const customResolver: CustomResolver = {
    // Synchronous support check
    canResolve: (wantedDependency: WantedDependency) => {
      return wantedDependency.alias!.startsWith('@sync/')
    },
    // Synchronous resolution
    resolve: (wantedDependency: WantedDependency) => {
      return {
        id: `sync:${wantedDependency.alias}@${wantedDependency.bareSpecifier}`,
        resolution: {
          tarball: `file://${wantedDependency.alias}-${wantedDependency.bareSpecifier}.tgz`,
          integrity: 'sha512-test',
        },
      }
    },
  }

  const fetchFromRegistry = async (): Promise<Response> => new Response('')
  const getAuthHeader = () => undefined

  const { resolve } = createResolver(fetchFromRegistry, getAuthHeader, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  const result = await resolve(
    { alias: '@sync/test', bareSpecifier: '2.0.0' },
    {
      lockfileDir: '/test',
      projectDir: '/test',
      preferredVersions: {},
    }
  )

  expect(result.id).toBe('sync:@sync/test@2.0.0')
  expect(result.resolvedVia).toBe('custom-resolver')
})

test('multiple custom resolvers - first matching wins', async () => {
  const resolver1: CustomResolver = {
    canResolve: (wantedDependency) => wantedDependency.alias === 'shared-package',
    resolve: () => ({
      id: 'resolver-1:shared-package',
      resolution: { tarball: 'file://resolver1.tgz', integrity: 'sha512-1' },
    }),
  }

  const resolver2: CustomResolver = {
    canResolve: (wantedDependency) => wantedDependency.alias === 'shared-package',
    resolve: () => ({
      id: 'resolver-2:shared-package',
      resolution: { tarball: 'file://resolver2.tgz', integrity: 'sha512-2' },
    }),
  }

  const fetchFromRegistry = async (): Promise<Response> => new Response('')
  const getAuthHeader = () => undefined

  const { resolve } = createResolver(fetchFromRegistry, getAuthHeader, {
    customResolvers: [resolver1, resolver2], // Order matters
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  const result = await resolve(
    { alias: 'shared-package', bareSpecifier: '1.0.0' },
    {
      lockfileDir: '/test',
      projectDir: '/test',
      preferredVersions: {},
    }
  )

  // First custom resolver should win
  expect(result.id).toBe('resolver-1:shared-package')
  expect(result.resolvedVia).toBe('custom-resolver')
})

test('custom resolver error handling', async () => {
  const customResolver: CustomResolver = {
    canResolve: () => true,
    resolve: () => {
      throw new Error('Custom resolver failed')
    },
  }

  const { resolve } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  await expect(resolve({ alias: 'any', bareSpecifier: '1.0.0' }, { lockfileDir: '/test', projectDir: '/test', preferredVersions: {} })).rejects.toThrow('Custom resolver failed')
})

test('preferredVersions are passed to custom resolver', async () => {
  const resolve = jest.fn<NonNullable<CustomResolver['resolve']>>(() => ({
    id: 'test@1.0.0',
    resolution: { tarball: 'file://test.tgz', integrity: 'sha512-test' },
  }))
  const customResolver: CustomResolver = {
    canResolve: () => true,
    resolve,
  }

  const { resolve: resolvePackage } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  await resolvePackage(
    { alias: 'any', bareSpecifier: '1.0.0' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions: { any: { '1.0.0': 'version' } } as unknown as Record<string, Record<string, 'version' | 'range' | 'tag'>> }
  )

  expect(resolve).toHaveBeenCalledWith(
    { alias: 'any', bareSpecifier: '1.0.0' },
    expect.objectContaining({
      lockfileDir: '/test',
      projectDir: '/test',
      preferredVersions: { any: { '1.0.0': 'version' } },
    })
  )
})

test('a custom resolver receives inherited preferredVersions as own entries', async () => {
  const resolve = jest.fn<NonNullable<CustomResolver['resolve']>>(() => ({
    id: 'test@1.0.0',
    resolution: { tarball: 'file://test.tgz', integrity: 'sha512-test' },
  }))
  const customResolver: CustomResolver = {
    canResolve: () => true,
    resolve,
  }

  const { resolve: resolvePackage } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  const inherited = { other: { '2.0.0': 'version' } }
  const preferredVersions = Object.create(inherited, {
    any: { value: { '1.0.0': 'version' }, configurable: true, enumerable: true, writable: true },
  }) as Record<string, Record<string, 'version' | 'range' | 'tag'>>

  await resolvePackage(
    { alias: 'any', bareSpecifier: '1.0.0' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions }
  )

  const received = resolve.mock.calls[0][1].preferredVersions
  expect(Object.keys(received).sort()).toEqual(['any', 'other'])
  expect({ ...received }).toEqual({ any: { '1.0.0': 'version' }, other: { '2.0.0': 'version' } })
})

test('a custom resolver reads inherited preferredVersions by name and its writes stay in its view', async () => {
  const { inherited, preferredVersions } = createInheritedPreferredVersions()
  const view = await viewOfPreferredVersions(preferredVersions)

  expect(view.other).toEqual({ '2.0.0': 'version' })
  expect('other' in view).toBe(true)
  expect(Object.hasOwn(view, 'other')).toBe(true)
  expect('constructor' in view).toBe(false)

  view.other = { '3.0.0': 'version' }
  delete view.any

  expect(view.other).toEqual({ '3.0.0': 'version' })
  expect(view.any).toBeUndefined()
  expect(inherited.other).toEqual({ '2.0.0': 'version' })
  expect(preferredVersions.any).toEqual({ '1.0.0': 'version' })
})

test('a write through an object that inherits from the preferredVersions view lands on that object', async () => {
  const { preferredVersions } = createInheritedPreferredVersions()
  const view = await viewOfPreferredVersions(preferredVersions)
  const child = Object.create(view) as Record<string, unknown>

  child.any = { '4.0.0': 'version' }

  expect(Object.hasOwn(child, 'any')).toBe(true)
  expect(view.any).toEqual({ '1.0.0': 'version' })
})

test('a prototype change on the preferredVersions view applies to lookups by name', async () => {
  const { preferredVersions } = createInheritedPreferredVersions()
  const view = await viewOfPreferredVersions(preferredVersions)

  Object.setPrototypeOf(view, { fallback: { '5.0.0': 'version' } })

  expect(view.fallback).toEqual({ '5.0.0': 'version' })
  expect(view.other).toEqual({ '2.0.0': 'version' })
})

test('a custom resolver receives a preferred version of a package named __proto__ as an own entry', async () => {
  const resolve = jest.fn<NonNullable<CustomResolver['resolve']>>(() => ({
    id: 'test@1.0.0',
    resolution: { tarball: 'file://test.tgz', integrity: 'sha512-test' },
  }))
  const customResolver: CustomResolver = {
    canResolve: () => true,
    resolve,
  }

  const { resolve: resolvePackage } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  const preferredVersions = Object.create(null) as Record<string, Record<string, 'version' | 'range' | 'tag'>>
  preferredVersions['__proto__'] = { '1.0.0': 'version' }
  preferredVersions.any = { '2.0.0': 'version' }

  await resolvePackage(
    { alias: 'any', bareSpecifier: '2.0.0' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions }
  )

  const received = Object.freeze(resolve.mock.calls[0][1].preferredVersions)
  expect(Object.keys(received).sort()).toEqual(['__proto__', 'any'])
  expect(Object.getOwnPropertyDescriptor(received, '__proto__')?.value).toEqual({ '1.0.0': 'version' })
})

test('custom resolver can intercept any protocol', async () => {
  const customResolver: CustomResolver = {
    canResolve: (wantedDependency: WantedDependency) => {
      return wantedDependency.alias!.startsWith('custom-')
    },
    resolve: (wantedDependency: WantedDependency) => ({
      id: `custom-handled:${wantedDependency.alias}@${wantedDependency.bareSpecifier}`,
      resolution: {
        type: 'custom:test',
        directory: `/custom/${wantedDependency.alias}`,
      },
    }),
  }

  const { resolve } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  const result = await resolve(
    { alias: 'custom-package', bareSpecifier: 'file:../some-path' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions: {} }
  )

  expect(result.resolvedVia).toBe('custom-resolver')
  expect(result.id).toBe('custom-handled:custom-package@file:../some-path')
})

test('custom resolver falls through when not supported', async () => {
  const customResolver: CustomResolver = {
    canResolve: (wantedDependency: WantedDependency) => {
      return wantedDependency.alias!.startsWith('custom-')
    },
    resolve: (wantedDependency: WantedDependency) => ({
      id: `custom:${wantedDependency.alias}@${wantedDependency.bareSpecifier}`,
      resolution: { type: 'custom:test', directory: '/custom' },
    }),
  }

  const { resolve } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  await expect(
    resolve(
      { alias: 'regular-package', bareSpecifier: 'file:../nonexistent' },
      { lockfileDir: '/test', projectDir: '/test', preferredVersions: {} }
    )
  ).rejects.toThrow()
})

test('custom resolver can override npm registry resolution', async () => {
  const npmStyleResolver: CustomResolver = {
    canResolve: (wantedDependency) => {
      return !wantedDependency.bareSpecifier!.includes(':')
    },
    resolve: (wantedDependency) => ({
      id: `custom-registry:${wantedDependency.alias}@${wantedDependency.bareSpecifier}`,
      resolution: {
        tarball: `https://custom-registry.com/${wantedDependency.alias}/-/${wantedDependency.alias}-${wantedDependency.bareSpecifier}.tgz`,
        integrity: 'sha512-custom',
      },
    }),
  }

  const { resolve } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [npmStyleResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  const result = await resolve(
    { alias: 'express', bareSpecifier: '^4.0.0' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions: {} }
  )

  expect(result.resolvedVia).toBe('custom-resolver')
  expect('tarball' in result.resolution && result.resolution.tarball).toContain('custom-registry.com')
})

// Fetch phase custom fetcher tests - showing complete fetcher replacements

test('custom custom fetcher: reuse local tarball fetcher', async () => {
  // This demonstrates how a custom resolver can reuse pnpm's local tarball fetcher
  // for a custom protocol like "company-local:package-name"
  const localTarballResolver: CustomResolver = {
    canResolve: (wantedDependency) => wantedDependency.alias!.startsWith('company-local:'),
    resolve: (wantedDependency) => {
      const actualName = wantedDependency.alias!.replace('company-local:', '')
      return {
        id: wantedDependency.alias!,
        resolution: {
          type: 'custom:local',
          localPath: `/company/tarballs/${actualName}-${wantedDependency.bareSpecifier}.tgz`,
        },
      }
    },
  }

  const { resolve } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [localTarballResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    registriesByScope: { default: 'https://registry.npmjs.org/' },
    storeDir: '.store',
  })

  const result = await resolve(
    { alias: 'company-local:my-package', bareSpecifier: '1.0.0' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions: {} }
  )

  expect(result.resolvedVia).toBe('custom-resolver')
  expect(result.resolution).toHaveProperty('type', 'custom:local')
})

test('custom custom fetcher: reuse remote tarball downloader', async () => {
  // This demonstrates fetching from a custom CDN using pnpm's download utilities
  // for a custom protocol like "cdn:package-name"
  const cdnResolver: CustomResolver = {
    canResolve: (wantedDependency) => wantedDependency.alias!.startsWith('cdn:'),
    resolve: (wantedDependency) => {
      const actualName = wantedDependency.alias!.replace('cdn:', '')
      return {
        id: wantedDependency.alias!,
        resolution: {
          type: 'custom:cdn',
          cdnUrl: `https://cdn.example.com/packages/${actualName}/${wantedDependency.bareSpecifier}/${actualName}-${wantedDependency.bareSpecifier}.tgz`,
        },
      }
    },
  }

  const { resolve } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [cdnResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    registriesByScope: { default: 'https://registry.npmjs.org/' },
    storeDir: '.store',
  })

  const result = await resolve(
    { alias: 'cdn:awesome-lib', bareSpecifier: '2.0.0' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions: {} }
  )

  expect(result.resolvedVia).toBe('custom-resolver')
  expect(result.resolution).toHaveProperty('type', 'custom:cdn')
})

test('custom custom fetcher: wrap npm registry with custom logic', async () => {
  // This demonstrates wrapping/enhancing standard npm registry resolution and fetching
  // for a protocol like "private-npm:package-name" that uses private registry
  const privateNpmResolver: CustomResolver = {
    canResolve: (wantedDependency) => wantedDependency.alias!.startsWith('private-npm:'),
    resolve: async (wantedDependency, _opts) => {
      const actualName = wantedDependency.alias!.replace('private-npm:', '')

      // In a real implementation, you'd fetch from your private registry here
      // For this test, we mock the registry response
      return {
        id: `private-npm:${actualName}@${wantedDependency.bareSpecifier}`,
        resolution: {
          tarball: `https://private-registry.company.com/${actualName}/-/${actualName}-${wantedDependency.bareSpecifier}.tgz`,
          integrity: 'sha512-mock-integrity',
          registry: 'https://private-registry.company.com/',
        },
      }
    },
  }

  const { resolve } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [privateNpmResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    registriesByScope: { default: 'https://registry.npmjs.org/' },
    storeDir: '.store',
  })

  const result = await resolve(
    { alias: 'private-npm:company-utils', bareSpecifier: '3.0.0' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions: {} }
  )

  expect(result.resolvedVia).toBe('custom-resolver')
  expect('tarball' in result.resolution && result.resolution.tarball).toContain('private-registry.company.com')
})

test('custom resolver receives currentPkg when provided', async () => {
  let receivedCurrentPkg: unknown = null

  const customResolver: CustomResolver = {
    canResolve: (wantedDependency: WantedDependency) => {
      return wantedDependency.alias === 'test-package'
    },
    resolve: async (wantedDependency: WantedDependency, opts) => {
      receivedCurrentPkg = opts.currentPkg
      // If currentPkg is provided, return existing resolution
      if (opts.currentPkg) {
        return {
          id: opts.currentPkg.id,
          resolution: opts.currentPkg.resolution,
        }
      }
      return {
        id: `custom:${wantedDependency.alias}@1.0.0`,
        resolution: {
          type: 'directory',
          directory: '/test/path',
        },
      }
    },
  }

  const fetchFromRegistry = async (): Promise<Response> => new Response('')
  const getAuthHeader = () => undefined

  const { resolve } = createResolver(fetchFromRegistry, getAuthHeader, {
    customResolvers: [customResolver],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })

  // First call without currentPkg
  const result1 = await resolve(
    { alias: 'test-package', bareSpecifier: '1.0.0' },
    {
      lockfileDir: '/test',
      projectDir: '/test',
      preferredVersions: {},
    }
  )

  expect(result1.id).toBe('custom:test-package@1.0.0')
  expect(receivedCurrentPkg).toBeUndefined()

  // Second call with currentPkg
  const existingResolution = {
    type: 'directory' as const,
    directory: '/existing/path',
  }
  const result2 = await resolve(
    { alias: 'test-package', bareSpecifier: '1.0.0' },
    {
      lockfileDir: '/test',
      projectDir: '/test',
      preferredVersions: {},
      currentPkg: {
        id: 'existing:test-package@1.0.0' as PkgResolutionId,
        resolution: existingResolution,
      },
    }
  )

  expect(receivedCurrentPkg).toBeTruthy()
  expect((receivedCurrentPkg as { id: string }).id).toBe('existing:test-package@1.0.0')
  expect(result2.id).toBe('existing:test-package@1.0.0')
  expect(result2.resolution).toBe(existingResolution)
})

type PreferredVersionsMap = Record<string, Record<string, 'version' | 'range' | 'tag'>>

function createInheritedPreferredVersions (): { inherited: PreferredVersionsMap, preferredVersions: PreferredVersionsMap } {
  const inherited: PreferredVersionsMap = { other: { '2.0.0': 'version' } }
  const preferredVersions = Object.create(inherited, {
    any: { value: { '1.0.0': 'version' }, configurable: true, enumerable: true, writable: true },
  }) as PreferredVersionsMap
  return { inherited, preferredVersions }
}

async function viewOfPreferredVersions (preferredVersions: PreferredVersionsMap): Promise<Record<string, unknown>> {
  const resolve = jest.fn<NonNullable<CustomResolver['resolve']>>(() => ({
    id: 'test@1.0.0',
    resolution: { tarball: 'file://test.tgz', integrity: 'sha512-test' },
  }))
  const { resolve: resolvePackage } = createResolver(async () => new Response(''), () => undefined, {
    customResolvers: [{ canResolve: () => true, resolve }],
    cacheDir: '/tmp/test-cache',
    offline: false,
    preferOffline: false,
    retry: {},
    timeout: 60000,
    storeDir: '.store',
    registriesByScope: { default: 'https://registry.npmjs.org/' },
  })
  await resolvePackage(
    { alias: 'any', bareSpecifier: '1.0.0' },
    { lockfileDir: '/test', projectDir: '/test', preferredVersions }
  )
  return resolve.mock.calls[0][1].preferredVersions as unknown as Record<string, unknown>
}
