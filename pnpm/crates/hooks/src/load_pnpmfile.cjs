const { pathToFileURL } = require('node:url');

function normalizeEsmModule(loaded) {
  const hasNamedExport = ['hooks', 'finders', 'resolvers', 'fetchers']
    .some((name) => Object.hasOwn(loaded, name));
  let mod = loaded;
  if (!hasNamedExport) {
    if (Object.hasOwn(loaded, 'default')) mod = loaded.default;
    else if (Object.hasOwn(loaded, 'module.exports')) mod = loaded['module.exports'];
  }
  return { mod, scannerSource: scannerExport(loaded, mod) };
}

function scannerExport(namespace, mod) {
  return [namespace, mod, namespace.default, namespace['module.exports']]
    .find(source => source != null && Object.hasOwn(source, 'scanner'));
}

async function loadPnpmfile(pnpmfilePath) {
  const file = require.resolve(pnpmfilePath);
  let loaded;
  try {
    loaded = require(file);
  } catch (error) {
    if (error?.code !== 'ERR_REQUIRE_ESM' && error?.code !== 'ERR_REQUIRE_ASYNC_MODULE') {
      throw error;
    }
    return normalizeEsmModule(await import(pathToFileURL(file).href));
  }
  if (Object.prototype.toString.call(loaded) === '[object Module]') {
    return normalizeEsmModule(loaded);
  }
  // Synchronous ESM can expose a separate 'module.exports' object to require.
  // Keep that receiver for existing hooks and check the namespace for a scanner.
  if (file.endsWith('.mjs') || file.endsWith('.js') || file.endsWith('.mts') || file.endsWith('.ts')) {
    const namespace = await import(pathToFileURL(file).href);
    if (Object.hasOwn(namespace, 'module.exports')) {
      return { mod: loaded, scannerSource: scannerExport(namespace, loaded) };
    }
  }
  return { mod: loaded, scannerSource: loaded };
}
