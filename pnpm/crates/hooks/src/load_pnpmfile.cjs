const { pathToFileURL } = require('node:url');

function normalizeEsmModule(loaded) {
  if (Object.hasOwn(loaded, 'module.exports')) return loaded['module.exports'];
  const hasNamedExport = ['hooks', 'finders', 'resolvers', 'fetchers']
    .some((name) => Object.hasOwn(loaded, name));
  return hasNamedExport || !Object.hasOwn(loaded, 'default') ? loaded : loaded.default;
}

async function loadPnpmfile(pnpmfilePath) {
  if (!pnpmfilePath.endsWith('.mjs') && !pnpmfilePath.endsWith('.js')) {
    const mod = require(pnpmfilePath);
    return { mod, scannerSource: mod };
  }
  // require(esm) can hide the named scanner behind a 'module.exports' export.
  // Keep the original hook receiver even when the scanner lives on the namespace.
  const namespace = await import(pathToFileURL(pnpmfilePath).href);
  // The CommonJS namespace synthesizes named exports from static analysis.
  // Read the actual export object, including properties added at runtime.
  const cached = require.cache[require.resolve(pnpmfilePath)];
  if (cached && cached.exports === namespace.default) {
    return { mod: cached.exports, scannerSource: cached.exports };
  }
  const mod = normalizeEsmModule(namespace);
  const scannerSource = Object.hasOwn(namespace, 'scanner') ? namespace : mod;
  return { mod, scannerSource };
}
