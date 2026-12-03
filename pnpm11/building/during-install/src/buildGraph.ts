import { computeStronglyConnectedComponents } from '@pnpm/deps.graph-sequencer'
import type { LockfileResolution } from '@pnpm/lockfile.types'
import type { PatchInfo } from '@pnpm/patching.types'
import type { PkgRequestFetchResult } from '@pnpm/store.controller-types'
import type { DepPath, PkgIdWithPatchHash } from '@pnpm/types'

export interface DependenciesGraphNode<NodeId extends string> {
  children: Record<string, NodeId>
  depPath: DepPath
  pkgIdWithPatchHash: PkgIdWithPatchHash
  name: string
  version: string
  dir: string
  /** The `node_modules` directory `dir` sits in. */
  modules: string
  fetching?: () => Promise<PkgRequestFetchResult>
  filesIndexFile?: string
  hasBin: boolean
  hasBundledDependencies: boolean
  installable?: boolean
  isBuilt?: boolean
  optional: boolean
  optionalDependencies: Set<string>
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- the graphs passed in by different installers do not agree on this field's type
  requiresBuild?: boolean | any // this is a dirty workaround added in https://github.com/pnpm/pnpm/pull/4898
  patch?: PatchInfo
  resolution?: LockfileResolution
  /**
   * The global virtual store staging directory the link phase imported the
   * package into, for this install to build it there and place it in `dir`.
   */
  stagingDir?: string
  /** See `ImportTarget.buildsForOutsideEffects`. */
  buildsForOutsideEffects?: boolean
}

export type DependenciesGraph<NodeId extends string> = Record<NodeId, DependenciesGraphNode<NodeId>>

type BuildGraphNode<NodeId extends string> = Pick<DependenciesGraphNode<NodeId>, 'children' | 'requiresBuild' | 'patch'>

interface GraphWalkFrame<NodeId extends string> {
  depPath: NodeId
  children: NodeId[]
  nextChildIndex: number
}

interface GraphWalk<NodeId extends string> {
  graph: Record<string, Pick<BuildGraphNode<NodeId>, 'children'>>
  walked: Set<NodeId>
  visitOrder: NodeId[]
  frames: Array<GraphWalkFrame<NodeId>>
}

export function buildGraph<NodeId extends string> (
  depGraph: Record<string, BuildGraphNode<NodeId>>,
  rootDepPaths: NodeId[]
): Map<NodeId, NodeId[]> {
  const walked = walkGraph(depGraph, rootDepPaths)
  const nodesToBuild = findNodesReachingBuildCandidates(depGraph, walked)
  return makeAcyclicGraph(depGraph, nodesToBuild)
}

/**
 * Returns the nodes reachable from `entryNodes` in post-order, dependencies before dependents.
 * Nodes missing from `graph` are already in node_modules and are skipped.
 */
function walkGraph<NodeId extends string> (
  graph: Record<string, Pick<BuildGraphNode<NodeId>, 'children'>>,
  entryNodes: NodeId[]
): NodeId[] {
  const walk: GraphWalk<NodeId> = { graph, walked: new Set(), visitOrder: [], frames: [] }
  for (const entry of entryNodes) {
    enterNode(walk, entry)
    while (walk.frames.length > 0) {
      stepWalk(walk)
    }
  }
  return walk.visitOrder
}

function enterNode<NodeId extends string> (walk: GraphWalk<NodeId>, depPath: NodeId): void {
  const node = walk.graph[depPath]
  if (node == null || walk.walked.has(depPath)) return
  walk.walked.add(depPath)
  walk.frames.push({ depPath, children: Object.values(node.children), nextChildIndex: 0 })
}

function stepWalk<NodeId extends string> (walk: GraphWalk<NodeId>): void {
  const frame = walk.frames[walk.frames.length - 1]
  if (frame.nextChildIndex < frame.children.length) {
    enterNode(walk, frame.children[frame.nextChildIndex++])
    return
  }
  walk.visitOrder.push(frame.depPath)
  walk.frames.pop()
}

function findNodesReachingBuildCandidates<NodeId extends string> (
  graph: Record<string, BuildGraphNode<NodeId>>,
  walked: NodeId[]
): NodeId[] {
  const reachesBuild = new Set(walked.filter((depPath) => {
    const node = graph[depPath]
    return node.requiresBuild || node.patch != null
  }))
  const pending = [...reachesBuild]
  const parents = buildParentMap(graph, walked)
  addReachableParents(reachesBuild, pending, parents)
  return walked.filter((depPath) => reachesBuild.has(depPath))
}

function buildParentMap<NodeId extends string> (
  graph: Record<string, BuildGraphNode<NodeId>>,
  walked: NodeId[]
): Map<NodeId, NodeId[]> {
  const walkedSet = new Set(walked)
  const parents = new Map<NodeId, NodeId[]>()
  for (const parent of walked) {
    for (const child of Object.values(graph[parent].children)) {
      if (!walkedSet.has(child)) continue
      let childParents = parents.get(child)
      if (childParents == null) {
        parents.set(child, childParents = [])
      }
      childParents.push(parent)
    }
  }
  return parents
}

function addReachableParents<NodeId extends string> (
  reachesBuild: Set<NodeId>,
  pending: NodeId[],
  parents: Map<NodeId, NodeId[]>
): void {
  while (pending.length > 0) {
    const child = pending.pop()!
    for (const parent of parents.get(child) ?? []) {
      if (reachesBuild.has(parent)) continue
      reachesBuild.add(parent)
      pending.push(parent)
    }
  }
}

interface Components {
  adjacency: number[][]
  componentOf: number[]
  members: number[][]
}

/**
 * Collapses every dependency cycle into a chain in walk order, so the result has no cycles.
 * A node that depends on a cycle member waits for the whole chain.
 */
function makeAcyclicGraph<NodeId extends string> (
  graph: Record<string, BuildGraphNode<NodeId>>,
  nodes: NodeId[]
): Map<NodeId, NodeId[]> {
  const indexOf = new Map(nodes.map((depPath, index) => [depPath, index]))
  const adjacency = buildAdjacency(graph, nodes, indexOf)
  const { componentOf, componentSize } = computeStronglyConnectedComponents(adjacency, Array(nodes.length).fill(false))
  const members = groupComponentMembers(componentOf, componentSize.length)
  const acyclicEdges = buildAcyclicEdges({ adjacency, componentOf, members })
  return new Map(nodes.map((depPath, index) => [depPath, acyclicEdges[index].map((dependency) => nodes[dependency])]))
}

function buildAdjacency<NodeId extends string> (
  graph: Record<string, BuildGraphNode<NodeId>>,
  nodes: NodeId[],
  indexOf: Map<NodeId, number>
): number[][] {
  return nodes.map((depPath) => Object.values(graph[depPath].children).flatMap((child) => {
    const dependency = indexOf.get(child)
    return dependency == null ? [] : [dependency]
  }))
}

function groupComponentMembers (componentOf: number[], componentCount: number): number[][] {
  const members: number[][] = Array.from({ length: componentCount }, () => [])
  for (const [node, component] of componentOf.entries()) {
    members[component].push(node)
  }
  return members
}

function buildAcyclicEdges (components: Components): number[][] {
  const acyclicEdges: number[][] = Array.from({ length: components.adjacency.length }, () => [])
  for (const [component, chain] of components.members.entries()) {
    acyclicEdges[chain[0]] = findExternalDependencies(components, component)
    for (let index = 1; index < chain.length; index++) {
      acyclicEdges[chain[index]] = [chain[index - 1]]
    }
  }
  return acyclicEdges
}

/**
 * Returns the last chain member of every other component that a member of `component` depends on.
 */
function findExternalDependencies ({ adjacency, componentOf, members }: Components, component: number): number[] {
  const dependencies = new Set<number>()
  for (const member of members[component]) {
    for (const dependency of adjacency[member]) {
      const dependencyComponent = componentOf[dependency]
      if (dependencyComponent === component) continue
      const dependencyChain = members[dependencyComponent]
      dependencies.add(dependencyChain[dependencyChain.length - 1])
    }
  }
  return [...dependencies]
}
