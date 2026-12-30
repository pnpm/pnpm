const readline = require('node:readline');
const { isBoxedPrimitive } = require('node:util').types;
let mod = null;
let scannerSource = null;
let loadErr = null;
let nextCallbackId = 0;
const pendingCallbacks = new Map();
// stdout carries the protocol. Output the pnpmfile writes there itself goes
// to the log of the preResolution call it was written from, or nowhere.
const { AsyncLocalStorage } = require('node:async_hooks');
const writeProtocol = process.stdout.write.bind(process.stdout);
const outputForwarder = new AsyncLocalStorage();
process.stdout.write = (chunk, encoding, callback) => {
  const forwardOutput = outputForwarder.getStore();
  if (forwardOutput !== undefined) {
    for (const line of String(chunk).split('\n')) {
      if (line.trim() !== '') forwardOutput(line.trim());
    }
  }
  const done = typeof encoding === 'function' ? encoding : callback;
  if (typeof done === 'function') done();
  return true;
};
class HookReturnError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}
class BadReadPackageResultError extends HookReturnError {
  constructor(message) {
    super("ERR_PNPM_BAD_READ_PACKAGE_HOOK_RESULT", message + " Hook imported via " + pnpmfilePath);
  }
}
async function ensureLoaded() {
  if (mod !== null || loadErr !== null) return;
  try { ({ mod, scannerSource } = await loadPnpmfile(pnpmfilePath)); } catch (err) { loadErr = err && err.stack ? err.stack : String(err); }
}
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  let req;
  try { req = JSON.parse(line); } catch { return; }
  if (Object.prototype.hasOwnProperty.call(req, 'callbackResponse')) {
    const pending = pendingCallbacks.get(req.callbackResponse);
    if (!pending) return;
    pendingCallbacks.delete(req.callbackResponse);
    if (req.err) {
      const error = Object.assign(new Error(req.err.message), req.err);
      if (req.err.status != null) error.response = { status: req.err.status };
      pending.reject(error);
    } else {
      const result = req.ok;
      if (result && result.filesMap && !(result.filesMap instanceof Map)) {
        result.filesMap = new Map(Object.entries(result.filesMap));
      }
      pending.resolve(result);
    }
    return;
  }
  handle(req);
});
async function handle(req) {
  const id = req.id;
  const send = (obj) => writeProtocol(JSON.stringify(Object.assign({ id }, obj)) + '\n');
  await ensureLoaded();
  if (loadErr !== null) { send({ err: loadErr }); return; }
  try {
    if (req.query === 'hasHooks') { send({ ok: mod != null && mod.hooks != null }); return; }
    if (req.query === 'definedHooks') {
      const hooks = mod != null && mod.hooks != null ? mod.hooks : {};
      send({ ok: req.names.filter((name) => typeof hooks[name] === 'function') });
      return;
    }
    if (req.query === 'hasScanner') {
      send({ ok: scannerSource != null && Object.hasOwn(scannerSource, 'scanner') });
      return;
    }
    if (req.target === 'scanner') {
      const scanner = scannerSource.scanner;
      if (scanner?.version !== '1' || typeof scanner.scan !== 'function') {
        throw new TypeError('Expected scanner.version "1" and a scanner.scan function');
      }
      const advisories = await scanner.scan({ packages: req.payload });
      if (!Array.isArray(advisories)) throw new TypeError('Expected scanner.scan to return an array');
      send({ ok: advisories });
      return;
    }
    if (req.query === 'hasReadPackage') {
      send({ ok: mod != null && mod.hooks != null && typeof mod.hooks.readPackage === 'function' });
      return;
    }
    if (req.query === 'hasAfterAllResolved') {
      send({ ok: mod != null && mod.hooks != null && typeof mod.hooks.afterAllResolved === 'function' });
      return;
    }
    if (req.query === 'hasPreResolution') {
      send({ ok: mod != null && mod.hooks != null && typeof mod.hooks.preResolution === 'function' });
      return;
    }
    const fn = mod && mod.hooks && mod.hooks[req.hook];
    const context = { log: (m) => send({ log: String(m) }) };
    if (req.target === 'resolvers') {
      const resolvers = mod && mod.resolvers;
      send({ ok: (Array.isArray(resolvers) ? resolvers.map((resolver) => ({
        canResolve: typeof resolver.canResolve === 'function',
        resolve: typeof resolver.resolve === 'function',
        shouldRefreshResolution: typeof resolver.shouldRefreshResolution === 'function',
      })) : []) });
      return;
    }
    if (req.target === 'resolver') {
      const resolvers = mod && mod.resolvers;
      const resolver = Array.isArray(resolvers) ? resolvers[req.index] : null;
      if (!resolver || typeof resolver[req.method] !== 'function') {
        send({ ok: null });
        return;
      }
      const args = req.payload || [];
      const res = await resolver[req.method](...args);
      send({ ok: res === undefined ? null : res });
      return;
    }
    if (req.target === 'fetchers') {
      const fetchers = mod && mod.fetchers;
      send({ ok: (Array.isArray(fetchers) ? fetchers.map((f) => ({
        canFetch: f != null && typeof f.canFetch === 'function',
        fetch: f != null && typeof f.fetch === 'function',
      })) : []) });
      return;
    }
    if (req.target === 'finders') {
      const finders = mod && mod.finders;
      send({ ok: (finders != null && typeof finders === 'object')
        ? Object.keys(finders).filter((name) => typeof finders[name] === 'function')
        : [] });
      return;
    }
    if (req.target === 'finder') {
      const finders = mod && mod.finders;
      const finder = (finders != null && typeof finders === 'object') ? finders[req.name] : null;
      if (typeof finder !== 'function') {
        send({ ok: false });
        return;
      }
      const ctx = req.ctx || {};
      const res = await finder({
        alias: ctx.alias,
        name: ctx.name,
        version: ctx.version,
        readManifest: () => ctx.manifest,
      });
      send({ ok: res === undefined ? false : res });
      return;
    }
    if (req.target === 'fetcher') {
      const fetchers = mod && mod.fetchers;
      const fetcher = Array.isArray(fetchers) ? fetchers[req.index] : null;
      if (!fetcher || typeof fetcher[req.method] !== 'function') {
        send({ ok: null });
        return;
      }
      const args = req.payload || [];
      if (req.method === 'fetch' && req.callbacks) {
        const callNative = (method, resolution, options) => {
          const callbackId = nextCallbackId++;
          return new Promise((resolve, reject) => {
            pendingCallbacks.set(callbackId, { resolve, reject });
            send({ callback: { id: callbackId, method, resolution, options } });
          });
        };
        const cafs = Object.freeze({
          ...(await callNative('cafsInfo')),
          tempDir: () => callNative('tempDir'),
        });
        const callBuiltin = (method, providedCafs, resolution, options) => {
          if (providedCafs !== cafs) {
            return Promise.reject(new Error('Built-in fetcher received an invalid CAFS handle'));
          }
          return callNative(method, resolution, options);
        };
        args[0] = cafs;
        args[3] = Object.freeze({
          localTarball: (handle, resolution, options) =>
            callBuiltin('localTarball', handle, resolution, options),
          remoteTarball: (handle, resolution, options) =>
            callBuiltin('remoteTarball', handle, resolution, options),
          gitHostedTarball: (handle, resolution, options) =>
            callBuiltin('gitHostedTarball', handle, resolution, options),
          directory: (handle, resolution, options) =>
            callBuiltin('directory', handle, resolution, options),
          git: (handle, resolution, options) =>
            callBuiltin('git', handle, resolution, options),
          binary: (handle, resolution, options) =>
            callBuiltin('binary', handle, resolution, options),
        });
      }
      const res = await fetcher[req.method](...args);
      if (req.method === 'canFetch') {
        send({ ok: { value: res === undefined ? null : res, resolution: args[1] } });
      } else if (res && res.filesMap instanceof Map) {
        send({ ok: { ...res, filesMap: Object.fromEntries(res.filesMap) } });
      } else {
        send({ ok: res === undefined ? null : res });
      }
      return;
    }
    if (req.hook === 'readPackage') {
      const pkg = req.payload;
      if (typeof fn !== 'function') { send({ ok: pkg }); return; }
      pkg.dependencies = pkg.dependencies ?? {};
      pkg.devDependencies = pkg.devDependencies ?? {};
      pkg.optionalDependencies = pkg.optionalDependencies ?? {};
      pkg.peerDependencies = pkg.peerDependencies ?? {};
      const newPkg = await fn(pkg, context);
      writeProtocol(serializeReadPackageResult(id, newPkg) + '\n');
    } else if (req.hook === 'preResolution') {
      // pnpm passes the lockfile objects themselves and ignores what the hook
      // returns, so only changes made to these two objects in place count.
      const ctx = req.payload;
      const { wantedLockfile, currentLockfile } = ctx;
      if (typeof fn === 'function') {
        const logger = {
          info: (m) => send({ log: String(m) }),
          warn: (m) => send({ log: String(m), level: 'warn' }),
        };
        await outputForwarder.run((line) => send({ log: line }), () => fn(ctx, logger));
      }
      send({ ok: { wantedLockfile, currentLockfile } });
    } else if (req.hook === 'beforePacking') {
      if (typeof fn !== 'function') { send({ ok: req.payload }); return; }
      const newPkg = await fn(req.payload, req.dir, context);
      send({ ok: newPkg == null ? req.payload : newPkg });
    } else if (req.hook === 'updateConfig') {
      if (typeof fn !== 'function') { send({ ok: req.payload }); return; }
      const updated = await fn(req.payload, context);
      const response = serializeHookObjectResult(id, updated, {
        code: 'ERR_PNPM_CONFIG_IS_UNDEFINED',
        hook: 'updateConfig',
        noun: 'config',
      });
      writeProtocol(response + '\n');
    } else if (req.hook === 'afterAllResolved') {
      if (typeof fn !== 'function') { send({ ok: null }); return; }
      const updated = await fn(req.payload, context);
      const response = serializeHookObjectResult(id, updated, {
        code: 'ERR_PNPM_BAD_AFTER_ALL_RESOLVED_RETURN',
        hook: 'afterAllResolved',
        noun: 'lockfile',
      });
      writeProtocol(response + '\n');
    } else {
      const res = (typeof fn === 'function') ? await fn(req.payload, context) : null;
      send({ ok: res === undefined ? null : res });
    }
  } catch (err) {
    if (err instanceof HookReturnError) {
      send({ err: err.message, code: err.code });
    } else {
      send({ err: err && err.stack ? err.stack : String(err) });
    }
  }
}

function describePackage(pkg) {
  if (typeof pkg.name !== "string" || !pkg.name) return "an unnamed package";
  return typeof pkg.version === "string" && pkg.version ? pkg.name + "@" + pkg.version : pkg.name;
}

const DEPENDENCY_FIELDS = new Set(["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]);

// Validates the values JSON.stringify emits while it emits them, so the
// response carries exactly what was validated, whatever getters or `toJSON`
// methods the hook's result has.
function serializeReadPackageResult(id, pkg) {
  const response = { id, ok: pkg };
  let manifest;
  let dependencyField = null;
  let dependencyMap = null;
  function validateSerializedValue(key, value) {
    if (this === response) {
      if (key === "ok") {
        if (!isJsonObject(value)) {
          throw new BadReadPackageResultError("readPackage hook did not return a package manifest object.");
        }
        manifest = value;
      }
    } else if (this === manifest) {
      // JSON.stringify writes a property's whole value before it visits the
      // next one, so the dependency map in progress ends at the next manifest
      // key. The same object can appear again elsewhere as other metadata.
      dependencyField = null;
      dependencyMap = null;
      if (DEPENDENCY_FIELDS.has(key) && value != null) {
        if (!isJsonObject(value)) {
          throw new BadReadPackageResultError("readPackage hook returned package manifest object's property '" + key + "' must be an object.");
        }
        dependencyField = key;
        dependencyMap = value;
      }
    } else if (this === dependencyMap && typeof value !== "string") {
      throw new BadReadPackageResultError("readPackage hook returned an invalid range for '" + key + "' in the '" + dependencyField + "' of " + describePackage(manifest) + ". Expected a string, got " + (value === null ? "null" : typeof value) + ". To remove the dependency, delete the property.");
    }
    return value;
  }
  try {
    return JSON.stringify(response, validateSerializedValue);
  } catch (err) {
    if (err instanceof BadReadPackageResultError) throw err;
    throw new BadReadPackageResultError("readPackage hook did not return a serializable package manifest object.");
  }
}

// JSON.stringify writes a boxed primitive or a raw JSON wrapper as the value
// it holds, not as an object.
function isJsonObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value) &&
    !isBoxedPrimitive(value) && !JSON.isRawJSON?.(value);
}

function serializeHookObjectResult(id, updated, spec) {
  if (updated == null) {
    throw new HookReturnError(spec.code, `The ${spec.hook} hook returned undefined`);
  }
  if (typeof updated !== 'object' || Array.isArray(updated)) {
    throw new HookReturnError(spec.code, `The ${spec.hook} hook did not return a ${spec.noun} object`);
  }
  let response;
  try {
    response = JSON.stringify({ id, ok: updated });
  } catch {
    throw new HookReturnError(spec.code, `The ${spec.hook} hook did not return a serializable ${spec.noun} object`);
  }
  const prefix = `{"id":${JSON.stringify(id)},"ok":{`;
  if (!response.startsWith(prefix)) {
    throw new HookReturnError(spec.code, `The ${spec.hook} hook did not return a ${spec.noun} object`);
  }
  return response;
}
