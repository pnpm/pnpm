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

export function buildGraph<NodeId extends string> (
  depGraph: Record<string, BuildGraphNode<NodeId>>,
  rootDepPaths: NodeId[]
): Map<NodeId, NodeId[]> {
  const walked = walkGraph(depGraph, rootDepPaths)
  const nodesToBuild = findNodesReachingBuildCandidates(depGraph, walked)
  return makeAcyclicGraph(depGraph, nodesToBuild)
}

function walkGraph<NodeId extends string> (
  graph: Record<string, Pick<BuildGraphNode<NodeId>, 'children'>>,
  entryNodes: NodeId[]
): NodeId[] {
  const walked = new Set<NodeId>()
  const result: NodeId[] = []
  for (const entry of entryNodes) {
    const entryNode = graph[entry]
    if (entryNode == null || walked.has(entry)) continue
    walked.add(entry)
    walkEntryGraph(graph, entry, entryNode.children, walked, result)
  }
  return result
}

function walkEntryGraph<NodeId extends string> (
  graph: Record<string, Pick<BuildGraphNode<NodeId>, 'children'>>,
  entry: NodeId,
  children: Record<string, NodeId>,
  walked: Set<NodeId>,
  result: NodeId[]
): void {
  const frames: GraphWalkFrame<NodeId>[] = [
    { depPath: entry, children: Object.values(children), nextChildIndex: 0 },
  ]
  while (frames.length > 0) {
    walkFrame(graph, frames, walked, result)
  }
}

function walkFrame<NodeId extends string> (
  graph: Record<string, Pick<BuildGraphNode<NodeId>, 'children'>>,
  frames: GraphWalkFrame<NodeId>[],
  walked: Set<NodeId>,
  result: NodeId[]
): void {
  const frame = frames[frames.length - 1]
  const child = frame.children[frame.nextChildIndex]
  frame.nextChildIndex++
  if (child == null) {
    result.push(frame.depPath)
    frames.pop()
    return
  }
  const childNode = graph[child]
  if (childNode == null || walked.has(child)) return
  walked.add(child)
  frames.push({
    depPath: child,
    children: Object.values(childNode.children),
    nextChildIndex: 0,
  })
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

function makeAcyclicGraph<NodeId extends string> (
  graph: Record<string, BuildGraphNode<NodeId>>,
  nodes: NodeId[]
): Map<NodeId, NodeId[]> {
  const indexOf = new Map(nodes.map((depPath, index) => [depPath, index]))
  const adjacency = buildAdjacency(graph, nodes, indexOf)
  const components = computeStronglyConnectedComponents(adjacency, Array(nodes.length).fill(false))
  const members = groupComponentMembers(components.componentOf, components.componentSize.length)
  const acyclicEdges = buildAcyclicEdges(adjacency, components.componentOf, members)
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

function buildAcyclicEdges (
  adjacency: number[][],
  componentOf: number[],
  members: number[][]
): number[][] {
  const acyclicEdges: number[][] = Array.from({ length: adjacency.length }, () => [])
  for (const [component, chain] of members.entries()) {
    acyclicEdges[chain[0]] = findExternalDependencies(component, chain, adjacency, componentOf, members)
    for (let index = 1; index < chain.length; index++) {
      acyclicEdges[chain[index]] = [chain[index - 1]]
    }
  }
  return acyclicEdges
}

function findExternalDependencies (
  component: number,
  chain: number[],
  adjacency: number[][],
  componentOf: number[],
  members: number[][]
): number[] {
  const dependencies = new Set<number>()
  for (const member of chain) {
    for (const dependency of adjacency[member]) {
      const dependencyComponent = componentOf[dependency]
      if (dependencyComponent === component) continue
      const lastMember = members[dependencyComponent][members[dependencyComponent].length - 1]
      dependencies.add(lastMember)
    }
  }
  return [...dependencies]
}
