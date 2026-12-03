import { expect, test } from '@jest/globals'
import { graphSequencer } from '@pnpm/deps.graph-sequencer'

import { buildGraph } from '../lib/buildGraph.js'

test('buildGraph() test 1', () => {
  const graph = buildGraph({
    '/a/1.0.0': {
      children: {
        c: '/c/1.0.0',
      },
      requiresBuild: true,
    },
    '/b/1.0.0': {
      children: {
        c: '/c/1.0.0',
      },
      requiresBuild: true,
    },
    '/c/1.0.0': {
      children: {},
      requiresBuild: true,
    },
  }, ['/a/1.0.0', '/b/1.0.0'])
  expect(graph).toStrictEqual(new Map([
    ['/c/1.0.0', []],
    ['/a/1.0.0', ['/c/1.0.0']],
    ['/b/1.0.0', ['/c/1.0.0']],
  ]))
})

test('buildGraph keeps a shared dependency path to a later builder', () => {
  const graph = buildGraph({
    '/a/1.0.0': {
      children: {
        c: '/c/1.0.0',
      },
    },
    '/x/1.0.0': {
      children: {
        b: '/b/1.0.0',
      },
      requiresBuild: true,
    },
    '/b/1.0.0': {
      children: { c: '/c/1.0.0' },
    },
    '/c/1.0.0': {
      children: {},
      requiresBuild: true,
    },
  }, ['/a/1.0.0', '/x/1.0.0'])
  expect(graph).toStrictEqual(new Map([
    ['/c/1.0.0', []],
    ['/a/1.0.0', ['/c/1.0.0']],
    ['/b/1.0.0', ['/c/1.0.0']],
    ['/x/1.0.0', ['/b/1.0.0']],
  ]))
})

test('buildGraph orders builders through a dependency cycle', () => {
  const graph = buildGraph({
    '/a/1.0.0': {
      children: {
        b: '/b/1.0.0',
        c: '/c/1.0.0',
      },
    },
    '/b/1.0.0': {
      children: {
        a: '/a/1.0.0',
      },
    },
    '/c/1.0.0': {
      children: {},
      requiresBuild: true,
    },
    '/x/1.0.0': {
      children: {
        b: '/b/1.0.0',
      },
      requiresBuild: true,
    },
  }, ['/a/1.0.0', '/x/1.0.0'])
  expect(graph).toStrictEqual(new Map([
    ['/b/1.0.0', ['/c/1.0.0']],
    ['/c/1.0.0', []],
    ['/a/1.0.0', ['/b/1.0.0']],
    ['/x/1.0.0', ['/a/1.0.0']],
  ]))
})

test('buildGraph orders an external builder after every builder in a dependency cycle', () => {
  const graph = buildGraph({
    '/a/1.0.0': {
      children: {
        b: '/b/1.0.0',
      },
      requiresBuild: true,
    },
    '/b/1.0.0': {
      children: {
        a: '/a/1.0.0',
      },
      requiresBuild: true,
    },
    '/x/1.0.0': {
      children: {
        a: '/a/1.0.0',
      },
      requiresBuild: true,
    },
  }, ['/a/1.0.0', '/x/1.0.0'])
  expect(graph).toStrictEqual(new Map([
    ['/b/1.0.0', []],
    ['/a/1.0.0', ['/b/1.0.0']],
    ['/x/1.0.0', ['/a/1.0.0']],
  ]))
  expect(graphSequencer(graph)).toStrictEqual({
    order: ['/b/1.0.0', '/a/1.0.0', '/x/1.0.0'],
    cycles: [],
  })
})

test('buildGraph includes patched dependencies without build scripts', () => {
  const graph = buildGraph({
    '/root/1.0.0': {
      children: {
        patched: '/patched/1.0.0',
      },
    },
    '/patched/1.0.0': {
      children: {},
      patch: { hash: 'patch-hash' },
    },
  }, ['/root/1.0.0'])
  expect(graph).toStrictEqual(new Map([
    ['/patched/1.0.0', []],
    ['/root/1.0.0', ['/patched/1.0.0']],
  ]))
})

test('buildGraph handles a deep dependency chain', () => {
  const length = 20_000
  const graph: Record<string, { children: Record<string, string>, requiresBuild: boolean }> = {}
  for (let index = 0; index < length; index++) {
    graph[`/p${index}`] = {
      children: index + 1 < length ? { next: `/p${index + 1}` } : {},
      requiresBuild: index === length - 1,
    }
  }
  expect(buildGraph(graph, ['/p0']).size).toBe(length)
})

test('buildGraph() test 3', () => {
  const graph = buildGraph({
    '/a/1.0.0': {
      children: {
        c: '/c/1.0.0',
      },
      requiresBuild: true,
    },
    '/b/1.0.0': {
      children: {
        d: '/d/1.0.0',
      },
    },
    '/c/1.0.0': {
      children: {},
      requiresBuild: true,
    },
    '/d/1.0.0': {
      children: {
        c: '/c/1.0.0',
      },
      requiresBuild: true,
    },
  }, ['/a/1.0.0', '/b/1.0.0'])
  expect(graph).toStrictEqual(new Map([
    ['/c/1.0.0', []],
    ['/a/1.0.0', ['/c/1.0.0']],
    ['/d/1.0.0', ['/c/1.0.0']],
    ['/b/1.0.0', ['/d/1.0.0']],
  ]))
})
