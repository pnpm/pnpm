---
id: permissions
title: pnpm permissions
---

Added in: v12.11.0

Review what dependencies may do: run build scripts (`build`) and provide [agent skills](../agent-skills.md) (`skills`). The decisions are stored in the [`permissions`] setting of `pnpm-workspace.yaml`.

[`permissions`]: ../settings/build.md#permissions

## Commands

### pnpm permissions approve

Alias: `pnpm approve`

Approve or deny what the dependencies awaiting approval request. An install that skips a package's build scripts or skills records it as awaiting approval, so run `pnpm install` first. A package appears once, with everything it requests:

```
drizzle-kit  build, skills
esbuild      build
```

Without package arguments or `--all`, the packages are chosen in an interactive prompt. In CI or without an interactive terminal, running `pnpm approve` without package arguments or `--all` fails with `ERR_PNPM_APPROVE_NON_INTERACTIVE` when packages are awaiting approval. The packages you do not select are denied. For a package you approve that ships several skills, a follow-up prompt lists them and you choose which ones to link. A skill you leave out is neither linked nor offered again: the recorded list names the only skills pnpm may link. If [`skills.dirs`](../settings/build.md#skillsdirs) is not set yet, pnpm also asks which agent skill directories to link into and saves your choices as `skills.dirs` in the global `config.yaml`. Leave every directory unselected and the detected directories decide instead.

You can also pass package names, prefixing a name with `!` to deny it:

```sh
pnpm approve drizzle-kit !esbuild
```

A named package is approved or denied for every permission that the last install recorded as awaiting approval. This includes every skill it ships if its skills are recorded. If only its build is recorded, add `--capability=skills` to decide its skills. Approving a package also runs its build if `pnpm install --ignore-scripts` deferred it. To approve only the skills of such a package, pass `--capability=skills`. If a named package has no pending request, pnpm asks which permissions to grant in advance. Each permission starts unchecked. Leaving one unchecked preserves its current setting. Cancelling the prompt saves no decisions from the command.

In CI or without an interactive terminal, naming a package to approve with no pending request fails before any decisions are saved. Pass [`--capability`](#--capability) to name the permissions to grant without a prompt. An explicit denial (`!<pkg>`) with no pending request denies every capability, or only the ones `--capability` names.

Each Git package appears once per repository. Press **Space** to approve its pending commits, or **R** to include future commits. Press **Enter** to save. To approve a single revision, pass its full commit selector to `pnpm approve`. `--all` approves only pending commits.

To approve a Git package across updates without a prompt, pass its package name and exact `git+` repository URL without a commit or branch suffix. For a `github:` dependency, the URL ends in `.git`. See the [repository matching rules](../settings/build.md#allowbuilds).

```sh
pnpm approve 'example@git+https://github.com/example/project.git'
```

This approves the requested capabilities for any commit from that repository.

A bare name only approves default-registry dependencies. If a bare name approves a pending `file:`, `link:`, tarball, or Git dependency, pnpm lists the valid selectors and saves no decisions. It does the same for a Git selector whose commit is not pending while another commit of its repository is. A bare name may still deny such a dependency.

After the decision is written, pnpm rebuilds the packages approved to build and links the approved agent skills.

A `build` decision is written to `permissions` only when `pnpm-workspace.yaml` already has a `permissions` setting. Otherwise it is written to [`allowBuilds`](../settings/build.md#allowbuilds), which older pnpm versions read too.

#### --all

Approve everything awaiting approval without interactive prompts.

#### --capability

Added in: v12.30.0

Decide only the named capabilities: `build`, `skills`, or both, comma-separated. Requests for the other capabilities stay pending. A named package with no pending request is approved or denied for these capabilities without a prompt:

```sh
pnpm approve --capability=build esbuild
```

[`pnpm approve-builds`](./approve-builds.md) is an alias of `pnpm approve --capability=build`.

#### --global, -g

Approve permissions for [globally installed packages](../global-packages.md).

pnpm gathers the packages awaiting approval across every [isolated install
group](../global-packages.md#isolated-installations), asks about them once, and
writes the decisions to [`globalPackagesConfig.permissions`](../configuring.md#settings-for-global-packages)
in the global `config.yaml`. Skill directory choices are written to
`globalPackagesConfig.skills.dirs`. Only the groups that actually contain an
approved package are then rebuilt, and approved skills are linked into agent
skill directories under your home directory.

### pnpm permissions list

Alias: `pnpm permissions`, `pnpm permissions ls`

List the granted and denied permissions, and the packages awaiting approval.

#### --json

Print one JSON object with the recorded decisions and the requests that
still need a decision. Listing permissions never prompts for approval or
changes your decisions.

```sh
pnpm permissions list --json
```

```json
{
  "schemaVersion": 1,
  "granted": [
    { "selector": "example-tools", "capability": "skills", "skills": ["guide"] }
  ],
  "denied": [
    { "selector": "example-tools", "capability": "build" }
  ],
  "pending": [
    { "selector": "example-addon", "capability": "build" },
    { "selector": "example-addon", "capability": "skills" }
  ]
}
```

Each row describes one capability. A `skills` array lists the selected
skills. A grant for `skills` without that array covers every skill the
package ships. The `selector` is the package name or rule. It is `null`
when pnpm hides a selector, for example when a URL contains credentials.

Use `--status=pending` to find requests that still need approval. The JSON
list includes builds deferred by `--ignore-scripts` and excludes approved
builds waiting to run. With a separate lockfile per project, run the command
in the project you want to check. Filters leave excluded arrays empty.

The command exits with code 0 even when requests are pending. Warnings and
reporter events go to stderr, including with `--reporter=ndjson`. A listing
failure exits with a nonzero status and prints an `error` object with
`code` and `message` to stdout. Argument and startup errors can appear on
stderr before listing starts. If configuration dependencies are missing,
run `pnpm install` first.

#### --capability

Added in: v12.30.0

List only the named capabilities: `build`, `skills`, or both, comma-separated.

#### --status

Added in: v12.30.0

List only the sections with the named statuses, comma-separated: `granted`, `denied`, or `pending`. [`pnpm ignored-builds`](./ignored-builds.md) is an alias of `pnpm permissions list --capability=build --status=denied,pending`.

### pnpm permissions check

Added in: v12.31.0

Fail with `ERR_PNPM_PERMISSIONS_PENDING` when an installed dependency has a build script or agent skills without a permission decision. Use this command in CI to catch new permission requests after dependency updates.

If [`sharedWorkspaceLockfile`](../workspaces.md#sharedworkspacelockfile) is `false`, running the command at the workspace root checks every project, and running it in a project checks only that project. Run `pnpm approve` in each project it lists.
