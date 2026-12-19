import path from 'path'
import { setImmediate as tick } from 'timers/promises'
import { createExportableManifest } from '@pnpm/exportable-manifest'
import { tryReadProjectManifest } from '@pnpm/read-project-manifest'
import { type ProjectManifest } from '@pnpm/types'

jest.mock('@pnpm/read-project-manifest', () => ({
  tryReadProjectManifest: jest.fn(),
}))

interface Deferred<T> {
  promise: Promise<T>
  resolve: (value: T) => void
}

const reads = new Map<string, Deferred<ProjectManifest>>()
const completionOrder: string[] = []

beforeEach(() => {
  reads.clear()
  completionOrder.length = 0
  jest.mocked(tryReadProjectManifest).mockReset()
  jest.mocked(tryReadProjectManifest).mockImplementation(async (dependencyDir: string) => {
    const name = path.basename(dependencyDir)
    const read = reads.get(name)
    if (read == null) throw new Error(`Unexpected dependency: ${name}`)
    const manifest = await read.promise
    completionOrder.push(name)
    return {
      fileName: 'package.json',
      manifest,
      writeProjectManifest: jest.fn().mockResolvedValue(undefined),
    }
  })
})

test('workspace dependencies preserve declaration order when manifest reads resolve out of order', async () => {
  const first = deferred<ProjectManifest>()
  const second = deferred<ProjectManifest>()
  reads.set('first', first)
  reads.set('second', second)

  const resultPromise = createExportableManifest(path.resolve('project'), {
    name: 'project',
    version: '1.0.0',
    dependencies: {
      first: 'workspace:*',
      external: '^3.0.0',
      second: 'workspace:*',
    },
  }, {
    catalogs: {},
    modulesDir: path.resolve('node_modules'),
  })

  second.resolve({ name: 'second', version: '2.0.0' })
  await tick()
  expect(completionOrder).toStrictEqual(['second'])

  first.resolve({ name: 'first', version: '1.0.0' })
  const result = await resultPromise

  expect(completionOrder).toStrictEqual(['second', 'first'])
  expect(Object.keys(result.dependencies ?? {})).toStrictEqual(['first', 'external', 'second'])
  expect(result.dependencies).toStrictEqual({
    first: '1.0.0',
    external: '^3.0.0',
    second: '2.0.0',
  })
})

function deferred<T> (): Deferred<T> {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((_resolve) => {
    resolve = _resolve
  })
  return { promise, resolve }
}
