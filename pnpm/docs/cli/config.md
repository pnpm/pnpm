---
id: config
title: pnpm config
---

Aliases: `c`

Manage the configuration files.

pnpm settings are split across two kinds of configuration files:

* **Legacy and npm-compatible registry/authentication settings** live in INI
  files: the global `auth.ini` file and local `.npmrc` files.
* **pnpm settings** live in YAML files: the global `config.yaml` and the
  per-project `pnpm-workspace.yaml`. The global file may also hold the
  structured [`_auth`](../npmrc.md#_auth) and [`registries`](../registries.md)
  values that pnpm 12.1 and newer writes during `pnpm login`.

The local workspace configuration file is located at the root of the project and is named `pnpm-workspace.yaml`. The global YAML configuration file (`config.yaml`) is located at:

* If **$PNPM_CONFIG_HOME** is non-empty, then **$PNPM_CONFIG_HOME/config.yaml**
* Otherwise, if the **$XDG_CONFIG_HOME** env variable is set, then **$XDG_CONFIG_HOME/pnpm/config.yaml**
* On Windows: **~/AppData/Local/pnpm/config/config.yaml**
* On macOS: **~/Library/Preferences/pnpm/config.yaml**
* On Linux: **~/.config/pnpm/config.yaml**

The global `auth.ini` file uses the same directory. See [Auth file locations](../npmrc.md#auth-file-locations).

You can also retrieve the path to your global config file by running:

```sh
pnpm config get globalconfig
```

## Commands

### set &lt;key> &lt;value>

Set the config key to the value provided.

Without the `--json` flag, it parses the value as plain string:

```sh
pnpm config set --location=project nodeVersion 22.0.0
```

With the `--json` flag, it parses the value as JSON:

```sh
pnpm config set --location=project --json nodeVersion '"22.0.0"'
```

The `--json` flag also allows `pnpm config set` to create arrays and objects:

```sh
pnpm config set --location=project --json allowBuilds '{"react": true, "react-dom": true}'
pnpm config set --location=project --json catalog '{ "react": "19" }'
```

A list setting, such as `minimumReleaseAgeExclude`, needs `--json`. pnpm refuses a plain value for it. The new list replaces the old one:

```sh
pnpm config set --location=project --json minimumReleaseAgeExclude '["webpack"]'
```

To change one field of a YAML setting and keep its sibling fields, use a dotted key:

```sh
pnpm config set -g globalPackagesConfig.virtualStoreType project
```

Dotted keys address fields as written in YAML. A flat catalog can contain a package named `mode`; use `catalogMode` to set the policy independently of the catalog layout. pnpm accepts plain numbers and booleans when the field requires them. For build permissions, plain `true` and `false` record a decision. Use `--json` to supply an explicitly typed value:

```sh
pnpm config set --location=project --json tasks.build.priority 1
```

Setting the top-level key with `--json` replaces the whole value.

`pnpm config set` refuses to write a setting to a project's `pnpm-workspace.yaml` that pnpm does not read from there, such as `configDir`, `pnpmHomeDir`, `stateDir`, and the other settings that name machine-level state. Since v12.1.0, this includes `scope`, which controls the machine-wide default for `pnpm login`. The command fails with `ERR_PNPM_CONFIG_SET_NOT_A_PROJECT_SETTING`, naming where the setting belongs when it belongs somewhere. `pnpm config delete` still clears such a key from a file that already carries it.

### get &lt;key>

Print the config value at the provided property path. Strings, numbers, and booleans are printed as plain text, objects and arrays as JSON, and an unset key as `undefined`. With `--json`, every value is printed as JSON.

The `key` can be a simple key:

```sh
pnpm config get nodeVersion
pnpm config get --json nodeVersion
pnpm config get --json packageExtensions
pnpm config get --json allowBuilds
pnpm config get --json catalog
```

It can also be a property path:

```sh
pnpm config get 'packageExtensions["@babel/parser"].peerDependencies["@babel/types"]'
pnpm config get --json 'packageExtensions["@babel/parser"].peerDependencies["@babel/types"]'
pnpm config get 'allowBuilds.react'
pnpm config get --json 'allowBuilds.react'
pnpm config get catalog.react
pnpm config get --json catalog.react
```

The syntax of the property path emulates JavaScript property paths. A scoped package name needs no quotes, as in `catalog.@babel/core`. Put a key that contains a dot or a space in quotes and brackets.

### delete &lt;key>

Remove the config key from the config file. A dotted key removes one field of a YAML setting and keeps its sibling fields:

```sh
pnpm config delete -g globalPackagesConfig.virtualStoreType
```

Deleting a field that is not present succeeds and leaves the file unchanged.

### list

Show all the config settings. Output is a JSON object.

`pnpm config list` masks tokens, usernames, passwords, TLS private keys, and credentials in proxy URLs. `pnpm config get` fails when asked for a protected auth setting.

## Options

### --global, -g

Set the configuration in the global config file.

With `get` and `list`, show the global configuration without the settings from the project's `pnpm-workspace.yaml` and `.npmrc`.

### --location

* Type: **project**, **global**

By default, `--location` is set to `global`.

When set to `project`, pnpm writes the setting to `pnpm-workspace.yaml` at the workspace root (or, for registry/auth settings, to the `.npmrc` in the workspace root).

When set to `global`, the behavior is the same as passing the `--global` option.

### --json

Make `get` and `list` show all the config settings in JSON format and make `set` parse the value as JSON.
