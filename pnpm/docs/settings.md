---
id: settings
title: "Settings (pnpm-workspace.yaml)"
---

import SettingsAnchorRedirect from '@site/src/components/SettingsAnchorRedirect'

<SettingsAnchorRedirect />

pnpm gets its configuration from the command line, environment variables, and `pnpm-workspace.yaml`.

Only auth, registry, TLS, proxy, and `local-address` settings are read from `.npmrc` files. All other settings are configured in `pnpm-workspace.yaml` or the [global `config.yaml`](./configuring.md#global-configuration). Some settings are limited to one of them: settings that define the structure of `node_modules` (like `hoistPattern`, `publicHoistPattern`, `nodeLinker`, or `shamefullyHoist`) can only be set in `pnpm-workspace.yaml`, while settings that name machine-level state (like `stateDir` or `pnpmHomeDir`) are not read from `pnpm-workspace.yaml`.

The `pnpm config` command can be used to read and edit the contents of the project and global configuration files.

The relevant configuration files are:

* Per-project configuration file: `/path/to/my/project/pnpm-workspace.yaml`
* [Global configuration file](./configuring.md#global-configuration)

:::note

Authorization-related settings are handled via [`.npmrc`](./npmrc.md).

:::

Values in the configuration files may contain env variables using the `${NAME}` syntax. The env variables may also be specified with default values. Using `${NAME-fallback}` will return `fallback` if `NAME` isn't set. `${NAME:-fallback}` will return `fallback` if `NAME` isn't set, or is an empty string. Since v12.7.0, `${NAME?}` expands to an empty string without a warning when `NAME` isn't set, as in npm. Since v12.23.0, a reference to an unset or empty variable without a fallback fails with [`ERR_PNPM_CONFIG_UNRESOLVED_ENV_VAR`](./errors.md#err_pnpm_config_unresolved_env_var).

:::warning

Env variables are **not** expanded in settings of `pnpm-workspace.yaml` that define registry URLs: `registry` and the URL values of [`registries`](./settings/dependency-resolution.md#registries) and [`namedRegistries`](./settings/dependency-resolution.md#namedregistries). A `${...}` placeholder in these settings fails the command, because ignoring the URL would resolve packages from another registry. In the [registry declaration shape](./registries.md) of `registries`, the URL is the key rather than the value, and the same rule applies to the keys. Because `pnpm-workspace.yaml` is committed to the repository, expanding env variables in registry URLs could be exploited by a malicious repository to leak secrets from the environment to an attacker-controlled registry. Configure dynamic registry URLs in a trusted location instead: the global configuration file or CLI options.

Since v12.7.0, the same applies to [`userAgent`](./settings/network.md#useragent): a `userAgent` in `pnpm-workspace.yaml` that contains a `${...}` placeholder is ignored, because the user agent is sent to the configured registry with every request.

:::

:::note

A project's `pnpm-workspace.yaml` cannot choose where pnpm keeps its credentials, its own installation, or other machine-level state: `bin`, `configDir`, `dir`, `globalBinDir`, `globalDir`, `macosBackup`, `npmrcAuthFile`, `pnpmHomeDir`, `scope`, `stateDir`, `userconfig`, and `workspaceDir` are ignored there, with a warning. So are [`ci`](./settings/other.md#ci), [`globalShims`](./settings/other.md#globalshims), [`symlinkedLockfileTargetDirs`](./settings/store.md#symlinkedlockfiletargetdirs), and [`tools`](./settings/cli.md#tools). Of these, only `globalShims` may also be set in a `pnpm-workspace.yaml` in the pnpm home directory. Set them in the [global configuration file](./configuring.md#global-configuration) or on the command line instead. `cacheDir` and `storeDir` are unaffected.

:::

## packages

Besides settings, `pnpm-workspace.yaml` defines the root of the [workspace] and
enables you to include / exclude directories from the workspace. If the
`packages` field is omitted, only the root package is included in the workspace.

For example:

```yaml title="pnpm-workspace.yaml"
packages:
  # specify a package in a direct subdir of the root
  - 'my-app'
  # all packages in direct subdirs of packages/
  - 'packages/*'
  # all packages in subdirs of components/
  - 'components/**'
  # exclude packages that are inside test directories
  - '!**/test/**'
```

The root package is always included, even when custom location wildcards are
used.

A pattern may be written with a `./` prefix, may contain `.` and `..` segments,
and may repeat slashes: `./packages/*` and `packages//*` select the same
projects, and `!./packages/legacy` excludes the same directory that
`!packages/legacy` does. A `*` never matches a name beginning with a dot, so
`packages/*` skips `packages/.cache`; name such a directory explicitly to
include it.

:::note

pnpm reads the workspace from `pnpm-workspace.yaml`, not from the `workspaces`
field of the root `package.json`. Since v12.4.1, a root manifest that declares a
non-empty `workspaces` array in a project with no `pnpm-workspace.yaml` gets a
warning, because such an install silently links no project at all.

:::

Catalogs are also defined in the `pnpm-workspace.yaml` file. See [_Catalogs_](./catalogs.md) for details.

```yaml title="pnpm-workspace.yaml"
packages:
  - 'packages/*'

catalog:
  chalk: ^4.1.2

catalogs:
  react16:
    react: ^16.7.0
    react-dom: ^16.7.0
  react17:
    react: ^17.10.0
    react-dom: ^17.10.0
```

[workspace]: ./workspaces.md

## packageConfigs

Allows setting project-specific configuration for individual workspace packages. This replaces workspace project-specific `.npmrc` files.

`packageConfigs` can be specified as a map of package names to config objects:

```yaml title="pnpm-workspace.yaml"
packages:
  - "packages/project-1"
  - "packages/project-2"
packageConfigs:
  "project-1":
    saveExact: true
  "project-2":
    savePrefix: "~"
```

Or as an array of pattern-matched rules:

```yaml title="pnpm-workspace.yaml"
packages:
  - "packages/project-1"
  - "packages/project-2"
packageConfigs:
  - match: ["project-1", "project-2"]
    modulesDir: "node_modules"
    saveExact: true
```

Settings that shape resolution or the layout of `node_modules` (`overrides`,
`hoist`, `modulesDir`, `saveExact`, `savePrefix`, and their neighbours) take
effect per project only where each project has its own lockfile, that is with
[`sharedWorkspaceLockfile: false`](./workspaces.md#sharedworkspacelockfile). A
workspace on the default shared lockfile has one resolution for every project,
so pnpm reports which entries it ignored instead of applying them silently.

## Settings

Every setting is listed below, grouped by topic. Follow a setting to read its documentation, or open the full reference of a group.

### Dependency resolution

[Full reference →](./settings/dependency-resolution.md)

* [overrides](./settings/dependency-resolution.md#overrides)
  * [Convergence overrides](./settings/dependency-resolution.md#convergence-overrides)
  * [Overriding peer dependencies](./settings/dependency-resolution.md#overriding-peer-dependencies)
* [overrides.unused](./settings/dependency-resolution.md#overridesrules-and-overridesunused)
* [warnUnusedOverrides](./settings/dependency-resolution.md#warnunusedoverrides)
* [packageExtensions](./settings/dependency-resolution.md#packageextensions)
* [ghReleaseTools](./settings/dependency-resolution.md#ghreleasetools)
* [allowedDeprecatedVersions](./settings/dependency-resolution.md#alloweddeprecatedversions)
* [update](./settings/dependency-resolution.md#update)
  * [update.ignoreDeps](./settings/dependency-resolution.md#updateignoredeps)
  * [update.changeset](./settings/dependency-resolution.md#updatechangeset)
  * [update.githubActions](./settings/dependency-resolution.md#updategithubactions)
  * [update.githubActionsServer](./settings/dependency-resolution.md#updategithubactionsserver)
* [supportedArchitectures](./settings/dependency-resolution.md#supportedarchitectures)
* [optional](./settings/dependency-resolution.md#optional)
* [ignoredOptionalDependencies](./settings/dependency-resolution.md#ignoredoptionaldependencies)
* [forceIgnoresPlatform](./settings/dependency-resolution.md#forceignoresplatform)
* [agePolicy](./settings/dependency-resolution.md#agepolicy)
* [minimumReleaseAge](./settings/dependency-resolution.md#minimumreleaseage)
* [minimumReleaseAgeExclude](./settings/dependency-resolution.md#minimumreleaseageexclude)
* [minimumReleaseAgeExcludePrune](./settings/dependency-resolution.md#minimumreleaseageexcludeprune)
* [minimumReleaseAgeIgnoreMissingTime](./settings/dependency-resolution.md#minimumreleaseageignoremissingtime)
* [referenceTime](./settings/dependency-resolution.md#referencetime)
* [minimumReleaseAgeStrict](./settings/dependency-resolution.md#minimumreleaseagestrict)
* [trustPolicy](./settings/dependency-resolution.md#trustpolicy)
  * [trustPolicy.unused](./settings/dependency-resolution.md#trustpolicyunused)
* [trustPolicyExclude](./settings/dependency-resolution.md#trustpolicyexclude)
* [trustPolicyIgnoreAfter](./settings/dependency-resolution.md#trustpolicyignoreafter)
* [trustPolicyExcludePrune](./settings/dependency-resolution.md#trustpolicyexcludeprune)
* [trustLockfile](./settings/dependency-resolution.md#trustlockfile)
* [blockExoticSubdeps](./settings/dependency-resolution.md#blockexoticsubdeps)
* [registries](./settings/dependency-resolution.md#registries)
* [namedRegistries](./settings/dependency-resolution.md#namedregistries)
* [pnprServer](./settings/dependency-resolution.md#pnprserver)
* [autoDedupe](./settings/dependency-resolution.md#autodedupe)

### `node_modules` settings {#node-modules-settings}

[Full reference →](./settings/node-modules.md#node-modules-settings)

* [modulesDir](./settings/node-modules.md#modulesdir)
* [nodeLinker](./settings/node-modules.md#nodelinker)
* [nodeLinker.excluded](./settings/node-modules.md#nodelinkerexcluded)
* [nodePackageMap.mode](./settings/node-modules.md#nodepackagemapmode)
* [nodePackageMap.type](./settings/node-modules.md#nodepackagemaptype)
* [nodeExperimentalPackageMap](./settings/node-modules.md#nodeexperimentalpackagemap)
* [nodePackageMapType](./settings/node-modules.md#nodepackagemaptype-1)
* [symlink](./settings/node-modules.md#symlink)
* [enableModulesDir](./settings/node-modules.md#enablemodulesdir)
* [virtualStore](./settings/node-modules.md#virtualstore)
* [virtualStoreDir](./settings/node-modules.md#virtualstoredir)
* [virtualStoreDirMaxLength](./settings/node-modules.md#virtualstoredirmaxlength)
* [virtualStoreOnly](./settings/node-modules.md#virtualstoreonly)
* [packageImportMethod](./settings/node-modules.md#packageimportmethod)
* [modulesCacheMaxAge](./settings/node-modules.md#modulescachemaxage)
* [dlxCacheMaxAge](./settings/node-modules.md#dlxcachemaxage)
* [virtualStoreType](./settings/node-modules.md#virtualstoretype)
* [enableGlobalVirtualStore](./settings/node-modules.md#enableglobalvirtualstore)
* [globalVirtualStoreDir](./settings/node-modules.md#globalvirtualstoredir)

### Dependency hoisting settings

[Full reference →](./settings/node-modules.md#dependency-hoisting-settings)

* [hoist](./settings/node-modules.md#hoist)
* [hoistPattern](./settings/node-modules.md#hoistpattern)
* [publicHoistPattern](./settings/node-modules.md#publichoistpattern)
* [hoistWorkspacePackages](./settings/node-modules.md#hoistworkspacepackages)
* [shamefullyHoist](./settings/node-modules.md#shamefullyhoist)
* [hoistingLimits](./settings/node-modules.md#hoistinglimits)
* [externalDependencies](./settings/node-modules.md#externaldependencies)

### Store settings

[Full reference →](./settings/store.md#store-settings)

* [storeDir](./settings/store.md#storedir)
* [verifyStoreIntegrity](./settings/store.md#verifystoreintegrity)
* [strictStorePkgContentCheck](./settings/store.md#strictstorepkgcontentcheck)
* [frozenStore](./settings/store.md#frozenstore)
* [storeIndexFormat](./settings/store.md#storeindexformat)

### Lockfile settings

[Full reference →](./settings/store.md#lockfile-settings)

* [lockfile](./settings/store.md#lockfile)
* [lockfileDir](./settings/store.md#lockfiledir)
* [frozenLockfile](./settings/store.md#frozenlockfile)
* [preferFrozenLockfile](./settings/store.md#preferfrozenlockfile)
* [excludeLinksFromLockfile](./settings/store.md#excludelinksfromlockfile)
* [lockfileIncludeTarballUrl](./settings/store.md#lockfileincludetarballurl)
* [symlinkedLockfileTargetDirs](./settings/store.md#symlinkedlockfiletargetdirs)
* [lockfile.includeResolutionSettings](./settings/store.md#lockfileincluderesolutionsettings)
* [lockfile.integrityTarget](./settings/store.md#lockfileintegritytarget)
* [lockfile.format](./settings/store.md#lockfileformat)
* [gitBranchLockfile](./settings/store.md#gitbranchlockfile)
* [mergeGitBranchLockfilesBranchPattern](./settings/store.md#mergegitbranchlockfilesbranchpattern)
* [peersSuffixMaxLength](./settings/store.md#peerssuffixmaxlength)

### Network settings

[Full reference →](./settings/network.md#network-settings)

* [httpsProxy](./settings/network.md#httpsproxy)
* [httpProxy](./settings/network.md#httpproxy)
* [noProxy](./settings/network.md#noproxy)
* [localAddress](./settings/network.md#localaddress)
* [maxsockets](./settings/network.md#maxsockets)
* [strictSsl](./settings/network.md#strictssl)
* [userAgent](./settings/network.md#useragent)

### Request settings

[Full reference →](./settings/network.md#request-settings)

* [gitShallowHosts](./settings/network.md#gitshallowhosts)
* [networkConcurrency](./settings/network.md#networkconcurrency)
* [fetch](./settings/network.md#fetch)
* [fetchRetries](./settings/network.md#fetchretries)
* [fetchRetryFactor](./settings/network.md#fetchretryfactor)
* [fetchRetryMintimeout](./settings/network.md#fetchretrymintimeout)
* [fetchRetryMaxtimeout](./settings/network.md#fetchretrymaxtimeout)
* [fetchTimeout](./settings/network.md#fetchtimeout)
* [fetchWarnTimeoutMs](./settings/network.md#fetchwarntimeoutms)
* [fetchMinSpeedKiBps](./settings/network.md#fetchminspeedkibps)
* [maxTarballUnpackedSize](./settings/network.md#maxtarballunpackedsize)

### Peer dependency settings

[Full reference →](./settings/peer-dependencies.md)

* [autoInstallPeers](./settings/peer-dependencies.md#autoinstallpeers)
  * [Optional peer dependencies](./settings/peer-dependencies.md#optional-peer-dependencies)
  * [Version Conflicts](./settings/peer-dependencies.md#version-conflicts)
  * [Conflict Resolution](./settings/peer-dependencies.md#conflict-resolution)
* [autoInstallPeersFromHighestMatch](./settings/peer-dependencies.md#autoinstallpeersfromhighestmatch)
* [dedupePeerDependents](./settings/peer-dependencies.md#dedupepeerdependents)
* [projectScopedOptionalPeers](./settings/peer-dependencies.md#projectscopedoptionalpeers)
* [dedupePeers](./settings/peer-dependencies.md#dedupepeers)
* [addMissingPeerTypes](./settings/peer-dependencies.md#addmissingpeertypes)
* [strictPeerDependencies](./settings/peer-dependencies.md#strictpeerdependencies)
* [resolvePeersFromWorkspaceRoot](./settings/peer-dependencies.md#resolvepeersfromworkspaceroot)
* [peerDependencyRules](./settings/peer-dependencies.md#peerdependencyrules)
  * [peerDependencyRules.ignoreMissing](./settings/peer-dependencies.md#peerdependencyrulesignoremissing)
  * [peerDependencyRules.allowedVersions](./settings/peer-dependencies.md#peerdependencyrulesallowedversions)
  * [peerDependencyRules.allowAny](./settings/peer-dependencies.md#peerdependencyrulesallowany)

### CLI Settings

[Full reference →](./settings/cli.md#cli-settings)

* [[no-]color](./settings/cli.md#no-color)
* [progress](./settings/cli.md#progress)
* [loglevel](./settings/cli.md#loglevel)
* [reporter](./settings/cli.md#reporter)
* [useBetaCli](./settings/cli.md#usebetacli)
* [recursiveInstall](./settings/cli.md#recursiveinstall)
* [engineStrict](./settings/cli.md#enginestrict)
* [npmPath](./settings/cli.md#npmpath)
* [pmOnFail](./settings/cli.md#pmonfail)

### Node.js settings

[Full reference →](./settings/cli.md#nodejs-settings)

* [nodeVersion](./settings/cli.md#nodeversion)
* [runtime](./settings/cli.md#runtime)
* [runtimeOnFail](./settings/cli.md#runtimeonfail)
* [nodeDownloadMirrors](./settings/cli.md#nodedownloadmirrors)
* [tools](./settings/cli.md#tools)

### Build settings

[Full reference →](./settings/build.md)

* [ignoreScripts](./settings/build.md#ignorescripts)
* [childConcurrency](./settings/build.md#childconcurrency)
* [sideEffectsCache](./settings/build.md#sideeffectscache)
* [sideEffectsCacheReadonly](./settings/build.md#sideeffectscachereadonly)
* [sideEffectsCache.remote](./settings/build.md#sideeffectscacheremote)
* [sideEffectsCache.exclude](./settings/build.md#sideeffectscacheexclude)
* [sideEffectsCache.key](./settings/build.md#sideeffectscachekey)
* [sideEffectsCache.key.env](./settings/build.md#sideeffectscachekeyenv)
* [sideEffectsCache.key.excludeNodeVersion](./settings/build.md#sideeffectscachekeyexcludenodeversion)
* [remoteCache](./settings/build.md#remotecache)
* [unsafePerm](./settings/build.md#unsafeperm)
* [nodeOptions](./settings/build.md#nodeoptions)
* [verifyDepsBeforeRun](./settings/build.md#verifydepsbeforerun)
* [strictDepBuilds](./settings/build.md#strictdepbuilds)
* [allowBuilds](./settings/build.md#allowbuilds)
* [permissions.unused](./settings/build.md#permissionsrules-and-permissionsunused)
* [permissions](./settings/build.md#permissions)
* [skills.dirs](./settings/build.md#skillsdirs)
* [skills.gitignore](./settings/build.md#skillsgitignore)
* [dangerouslyAllowAllBuilds](./settings/build.md#dangerouslyallowallbuilds)

### Versioning settings

[Full reference →](./settings/versioning.md)

* [versioning.fixed](./settings/versioning.md#versioningfixed)
* [versioning.ignore](./settings/versioning.md#versioningignore)
* [versioning.includePrivatePackages](./settings/versioning.md#versioningincludeprivatepackages)
* [versioning.publishedPrivatePackages](./settings/versioning.md#versioningpublishedprivatepackages)
* [versioning.maxBump](./settings/versioning.md#versioningmaxbump)
* [versioning.lanes](./settings/versioning.md#versioninglanes)
* [versioning.epics](./settings/versioning.md#versioningepics)
* [versioning.changelog.storage](./settings/versioning.md#versioningchangelogstorage)

### Other settings

[Full reference →](./settings/other.md)

* [savePrefix](./settings/other.md#saveprefix)
* [saveExact](./settings/other.md#saveexact)
* [saveTypes](./settings/other.md#savetypes)
* [tag](./settings/other.md#tag)
* [globalDir](./settings/other.md#globaldir)
* [globalBinDir](./settings/other.md#globalbindir)
* [globalShims](./settings/other.md#globalshims)
* [npmrcAuthFile](./settings/other.md#npmrcauthfile)
* [stateDir](./settings/other.md#statedir)
* [cacheDir](./settings/other.md#cachedir)
* [useStderr](./settings/other.md#usestderr)
* [updateNotifier](./settings/other.md#updatenotifier)
* [preferSymlinkedExecutables](./settings/other.md#prefersymlinkedexecutables)
* [ignoreCompatibilityDb](./settings/other.md#ignorecompatibilitydb)
* [resolutionMode](./settings/other.md#resolutionmode)
* [registrySupportsTimeField](./settings/other.md#registrysupportstimefield)
* [extendNodePath](./settings/other.md#extendnodepath)
  * [Why this is needed](./settings/other.md#why-this-is-needed)
  * [When to disable](./settings/other.md#when-to-disable)
* [deployAllFiles](./settings/other.md#deployallfiles)
* [embedReadme](./settings/other.md#embedreadme)
* [dedupeDirectDeps](./settings/other.md#dedupedirectdeps)
* [optimisticRepeatInstall](./settings/other.md#optimisticrepeatinstall)
* [requiredScripts](./settings/other.md#requiredscripts)
* [enablePrePostScripts](./settings/other.md#enableprepostscripts)
* [scriptShell](./settings/other.md#scriptshell)
* [shellEmulator](./settings/other.md#shellemulator)
* [catalog.mode](./settings/other.md#catalogmode)
* [catalog.defaultSaveTarget](./settings/other.md#catalogdefaultsavetarget)
* [catalogMode](./settings/other.md#catalogmode)
* [ci](./settings/other.md#ci)
* [catalog.unused](./settings/other.md#catalogentries-and-catalogunused)
* [catalogPrune](./settings/other.md#catalogprune)
* [macosBackup.excludeModulesDir](./settings/other.md#macosbackupexcludemodulesdir)
* [macosBackup.excludeStoreDir](./settings/other.md#macosbackupexcludestoredir)

### Workspace settings

These settings are configured in `pnpm-workspace.yaml` as well, but are documented together with the workspace feature they belong to.

[Full reference →](./workspaces.md#configuration)

* [workspace](./workspaces.md#workspace)
  * [workspace.localResolution](./workspaces.md#workspacelocalresolution)
  * [workspace.cycles](./workspaces.md#workspacecycles)
  * [workspace.addToRoot](./workspaces.md#workspaceaddtoroot)
  * [workspace.symlinkLocalDeps](./workspaces.md#workspacesymlinklocaldeps)
  * [workspace.syncLocalDepsAfterScripts](./workspaces.md#workspacesynclocaldepsafterscripts)
* [linkWorkspacePackages](./workspaces.md#linkworkspacepackages)
* [injectWorkspacePackages](./workspaces.md#injectworkspacepackages)
* [dedupeInjectedDeps](./workspaces.md#dedupeinjecteddeps)
* [syncInjectedDepsAfterScripts](./workspaces.md#syncinjecteddepsafterscripts)
* [preferWorkspacePackages](./workspaces.md#preferworkspacepackages)
* [sharedWorkspaceLockfile](./workspaces.md#sharedworkspacelockfile)
* [saveWorkspaceProtocol](./workspaces.md#saveworkspaceprotocol)
* [includeWorkspaceRoot](./workspaces.md#includeworkspaceroot)
* [ignoreWorkspaceCycles](./workspaces.md#ignoreworkspacecycles)
* [disallowWorkspaceCycles](./workspaces.md#disallowworkspacecycles)
* [workspaceConcurrency](./workspaces.md#workspaceconcurrency)
* [ignoreWorkspaceRootCheck](./workspaces.md#ignoreworkspacerootcheck)
* [failIfNoMatch](./workspaces.md#failifnomatch)

### Settings documented elsewhere

* [publishBranch](./cli/publish.md#publishbranch), [publishWaitTimeout](./cli/publish.md#publishwaittimeout) and [access](./cli/publish.md#access)
* [patchedDependencies](./cli/patch.md#patcheddependencies)
* [pnpmfile](./pnpmfile.md#pnpmfile), [globalPnpmfile](./pnpmfile.md#globalpnpmfile) and [ignorePnpmfile](./pnpmfile.md#ignorepnpmfile)
* [audit.level](./cli/audit.md#auditlevel), [audit.ignore](./cli/audit.md#auditignore) and [audit.unused](./cli/audit.md#auditunused)
* [init](./cli/init.md#init), [initPackageManager](./cli/init.md#initpackagemanager), [initType](./cli/init.md#inittype), [initVersion](./cli/init.md#initversion), [initLicense](./cli/init.md#initlicense) and [initAuthorName / initAuthorEmail / initAuthorUrl](./cli/init.md#initauthorname-initauthoremail-initauthorurl)
* [legacyDirFiltering](./filtering.md#legacydirfiltering)
* [globalPackagesConfig](./configuring.md#settings-for-global-packages)
* [concurrencyGroups](./workspace-task-orchestration.md#concurrencygroups)
* [tasks](./workspace-task-orchestration.md#configure-task-dependencies), [pipelines](./cli/pipeline.md#pipelines) and [pipelineBase](./cli/pipeline.md#pipelinebase)
* [cargo.enabled](./cargo.md#cargoenabled) and [Cargo registries](./cargo.md#registries)
* [python.enabled](./python.md#pythonenabled), [python.executable](./python.md#pythonexecutable), [Python indexes](./python.md#python-indexes), [python.extras](./python.md#pythonextras) and [python.groups](./python.md#pythongroups)
* [python.versions](./python.md#pythonversions), [python.overrides](./python.md#pythonoverrides) and [python.constraints](./python.md#pythonconstraints)
* Authorization settings, which are read from [`.npmrc`](./npmrc.md)
