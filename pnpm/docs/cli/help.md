---
id: help
title: "pnpm help <command>"
---

Display help information about pnpm.

## Options

### --all, -a

Print all the available commands.

### --json

Use `pnpm help --json` to list the public commands supported by the installed
version of pnpm. Add a command or a command path to inspect its arguments.
For example, `pnpm help store add --json` describes `pnpm store add`.

To check whether this version supports JSON install previews, look for
`--json` in the options for `install`.

```sh
pnpm help install --json | jq '.options[] | select(.names | index("--json"))'
```

```json
{
  "names": ["--json"],
  "requiresEquals": false,
  "description": "With --dry-run, print dependency and package snapshot changes as JSON",
  "required": false,
  "minValues": 0,
  "maxValues": 0,
  "allowedValues": []
}
```

On success, stdout contains one JSON object. Schema version 1 uses the same
fields at every level.

- `schemaVersion` is the number `1`. `pnpmVersion` is the version string of the pnpm binary answering the request.
- `path` lists the command names in order. It is empty for top-level help. Aliases resolve to their full names, so `pnpm help i --json` returns `["install"]` in `path`.
- `name`, `aliases` and `description` give the command name, its public aliases and a short description. Each entry in `subcommands` has these same three fields.
- `positionals` lists arguments in order. Each has a `name`.
- `options` includes global options. Each entry lists the accepted spellings in `names`, including leading dashes. If `requiresEquals` is true, attach the value with `=`, as in `--color=always`.

Each positional and option has a `description` and a `required` flag. When the
argument is present, `minValues` and `maxValues` give the number of values it
accepts per occurrence. A flag takes zero values. A `null` maximum means
there is no upper limit. `allowedValues` lists known choices. An empty list
means pnpm does not advertise a fixed set of choices.

Help works outside a project and runs no project scripts. An unknown command
exits with a nonzero status and prints a diagnostic to stderr. Warnings also
go to stderr. `--reporter=ndjson` leaves the help output and diagnostics
unchanged.
