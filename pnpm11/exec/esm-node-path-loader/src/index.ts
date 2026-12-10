/**
 * Node.js ignores the `NODE_PATH` environment variable when resolving ESM
 * imports. With a global virtual store, hoisted (phantom) dependencies are
 * reachable only through `NODE_PATH`, because package directories live
 * outside the project, so Node's upward `node_modules` walk from their real
 * paths never reaches the project's hoisted `node_modules`. The resolve hook
 * built here restores `NODE_PATH` lookups for bare specifiers that the
 * default ESM resolution fails to find.
 *
 * The retry goes through the default resolver with a synthetic parent
 * inside each `NODE_PATH` entry, so the caller's export conditions (import
 * vs require) are preserved. Every entry pnpm puts on `NODE_PATH` ends in
 * `node_modules`, which is why the parent walk finds the entry's packages:
 * the resolver checks `<parent dir>/node_modules`, and the entry's parent
 * dir maps straight back to the entry itself. Node.js merges the context
 * passed to `nextResolve` into the object every hook in the chain shares, so
 * the hook puts the importer's `parentURL` back after the retry for the
 * hooks that run before it.
 *
 * Any `--import` flag makes Node.js run the main entry point through the
 * ESM loader, which rejects file extensions that only CommonJS require
 * hooks handle, such as the `.ts` entry point of ts-node. The hook marks
 * such an entry point as CommonJS, which hands it back to the CommonJS
 * loader, as Node.js does without `--import`. Entry points ending in `.js`
 * or without an extension are left alone, because Node.js may detect module
 * syntax in them. So are entry points in a package whose nearest
 * `package.json` has `"type": "module"`, because Node.js runs those through
 * the ESM loader without `--import` too, where an ESM loader such as
 * `ts-node/esm` handles them. Like Node.js, the hook stops the search for
 * that `package.json` at a `node_modules` directory. A `require()` from a
 * module without a filename also has no
 * `parentURL`. Unless the user adds `--conditions=import`, only the entry
 * point resolves with the `import` condition, so the hook leaves such a
 * `require()` to `require.extensions`. Some Node.js versions pass the
 * conditions of a `require()` as a `Set`, so the hook spreads them before
 * searching.
 *
 * The Rust CLI embeds an identical copy of these sources. The two must
 * stay in sync so both CLIs inject the same `NODE_OPTIONS` value.
 */
const RESOLVE_HELPERS = `\
const nodePaths = (process.env.NODE_PATH ?? '').split(delimiter).filter(Boolean)
const isBareSpecifier = (specifier) => !specifier.startsWith('.') && !specifier.startsWith('/') && !specifier.startsWith('#') && !specifier.includes(':')
const isEntryPointUnknownToEsm = (resolved, context) => context.parentURL === undefined && [...(context.conditions ?? ['import'])].includes('import') && resolved.format == null && resolved.url.startsWith('file:') && !['', '.js'].includes(extname(new URL(resolved.url).pathname)) && !isInModulePackage(fileURLToPath(resolved.url))
const isInModulePackage = (path) => {
  for (let dir = dirname(path); basename(dir) !== 'node_modules'; dir = dirname(dir)) {
    try {
      return JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8').replace(/^\\uFEFF/, '')).type === 'module'
    } catch (error) {
      if (error?.code !== 'ENOENT' || dirname(dir) === dir) return false
    }
  }
  return false
}
const markUnknownEntryPointAsCommonJs = (resolved, context) => isEntryPointUnknownToEsm(resolved, context) ? { ...resolved, format: 'commonjs' } : resolved
`

/*
 * Fallback for Node.js versions that have module.register() but not
 * module.registerHooks() (>=18.19 <22.15): an off-thread hooks module for
 * module.register(). Runtimes with neither API (--import parses from
 * 18.18/19.0) get no hook at all. CJS NODE_PATH resolution still works
 * natively there.
 */
const ASYNC_LOADER_SOURCE = `\
import { readFileSync } from 'node:fs'
import { basename, delimiter, dirname, extname, join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
${RESOLVE_HELPERS}
export async function resolve (specifier, context, nextResolve) {
  try {
    return markUnknownEntryPointAsCommonJs(await nextResolve(specifier, context), context)
  } catch (originalError) {
    if (originalError?.code !== 'ERR_MODULE_NOT_FOUND' || !isBareSpecifier(specifier)) throw originalError
    const { parentURL } = context
    try {
      for (const nodePath of nodePaths) {
        try {
          return await nextResolve(specifier, { ...context, parentURL: pathToFileURL(nodePath + '/x').href })
        } catch (fallbackError) {
          if (fallbackError?.code !== 'ERR_MODULE_NOT_FOUND') throw fallbackError
        }
      }
    } finally {
      context.parentURL = parentURL
    }
    throw originalError
  }
}
`

const REGISTRATION_SOURCE = `\
const { register, registerHooks } = await import('node:module')
if (registerHooks) {
  const { readFileSync } = await import('node:fs')
  const { basename, delimiter, dirname, extname, join } = await import('node:path')
  const { fileURLToPath, pathToFileURL } = await import('node:url')
  ${RESOLVE_HELPERS.replaceAll('\n', '\n  ').trimEnd()}
  registerHooks({
    resolve (specifier, context, nextResolve) {
      try {
        return markUnknownEntryPointAsCommonJs(nextResolve(specifier, context), context)
      } catch (originalError) {
        if (originalError?.code !== 'ERR_MODULE_NOT_FOUND' || !isBareSpecifier(specifier)) throw originalError
        const { parentURL } = context
        try {
          for (const nodePath of nodePaths) {
            try {
              return nextResolve(specifier, { ...context, parentURL: pathToFileURL(nodePath + '/x').href })
            } catch (fallbackError) {
              if (fallbackError?.code !== 'ERR_MODULE_NOT_FOUND') throw fallbackError
            }
          }
        } finally {
          context.parentURL = parentURL
        }
        throw originalError
      }
    },
  })
} else if (register) {
  register(${JSON.stringify(`data:text/javascript;base64,${Buffer.from(ASYNC_LOADER_SOURCE).toString('base64')}`)})
}
`

/*
 * Encodes everything outside the RFC 3986 unreserved set. Unlike
 * encodeURIComponent, this also encodes ! ' ( ) *, the single quote in
 * particular, which Node's NODE_OPTIONS tokenizer treats as a quote
 * delimiter and would strip from the flag.
 */
function strictUriEncode (text: string): string {
  return encodeURIComponent(text).replace(/[!'()*]/g, (char) => `%${char.charCodeAt(0).toString(16).toUpperCase()}`)
}

/*
 * The hooks are inlined into the flag as data: URLs, so the flag is a
 * self-contained constant: no file has to exist on disk for the child
 * Node.js process to load it, and it stays valid no matter which project or
 * pnpm version spawned the child. The hook is installed even when NODE_PATH
 * is empty, because the flag alone already sends the entry point through
 * the ESM loader. The nested hooks module is base64-encoded: percent-encoding
 * it a second time would push the flag past the 8191 characters cmd.exe
 * accepts in a command line or an expanded variable.
 */
export const esmNodePathLoaderImportFlag = `--import=data:text/javascript,${strictUriEncode(REGISTRATION_SOURCE)}`

/**
 * Reapplies the loader flag after `nodeOptions` from config replaces a
 * previously built `NODE_OPTIONS` value that carried it.
 */
export function keepEsmNodePathLoaderOption (nodeOptions: string, previousNodeOptions: string | undefined): string {
  if (previousNodeOptions?.includes(esmNodePathLoaderImportFlag)) {
    return addEsmNodePathLoaderOption(nodeOptions)
  }
  return nodeOptions
}

export function addEsmNodePathLoaderOption (nodeOptions: string | undefined): string {
  if (!nodeOptions) return esmNodePathLoaderImportFlag
  if (nodeOptions.includes(esmNodePathLoaderImportFlag)) return nodeOptions
  return `${nodeOptions} ${esmNodePathLoaderImportFlag}`
}
