import { expect, jest, test } from '@jest/globals'
import {
  addDependenciesToPackage,
} from '@pnpm/installing.deps-installer'
import { prepareEmpty } from '@pnpm/prepare'

import { testDefaults } from '../utils/index.js'

// TODO: use a smaller package for testing deprecation
test('reports warning when installing deprecated packages', async () => {
  const project = prepareEmpty()
  const reporter = jest.fn()

  const { updatedManifest: manifest } = await addDependenciesToPackage({}, ['express@0.14.1'], testDefaults({ fastUnpack: false, reporter }))

  expect(reporter).toHaveBeenCalledWith(expect.objectContaining({
    level: 'debug',
    name: 'pnpm:deprecation',
    pkgId: 'express@0.14.1',
  }))
  expect(reporter).not.toHaveBeenCalledWith(expect.objectContaining({
    name: 'pnpm:deprecation',
    deprecated: expect.anything(),
  }))

  const lockfile = project.readLockfile()
  expect(lockfile.packages['express@0.14.1'].deprecated).toBe('express 0.x series is deprecated')

  reporter.mockReset()

  await addDependenciesToPackage(manifest, ['express@4.16.3'], testDefaults({ fastUnpack: false, reporter }))

  expect(reporter).not.toHaveBeenCalledWith(expect.objectContaining({
    level: 'debug',
    name: 'pnpm:deprecation',
    pkgId: 'express@4.16.3',
  }))
})

test('doesn\'t report a warning when the deprecated package is allowed', async () => {
  prepareEmpty()
  const reporter = jest.fn()

  await addDependenciesToPackage({}, ['express@0.14.1'], testDefaults({
    allowedDeprecatedVersions: {
      express: '0.14.1',
    },
    reporter,
  }))

  expect(reporter).not.toHaveBeenCalledWith(expect.objectContaining({
    level: 'debug',
    name: 'pnpm:deprecation',
  }))
})
