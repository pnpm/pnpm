---
"@pnpm/pnpr": minor
---

A new hosted registry now denies all access until a grant covers it. This applies to the `local` registry stored on first start, to `pnpr registries import`, and to the registry admin API. Before, a new hosted registry got a grant that let everyone read it, or every signed-in account for `local`, and let any signed-in account publish a new package name. Upstream registries keep their default grants.

After you add a hosted registry, give a team or an account access to it with `pnpr grants import` or `PUT /-/pnpr/v0/admin/grants/{name}`. Accounts in `auth.admins` and `auth.registryAdmins` can now create teams and run `npm access grant` under a scope whose registry they cannot read. Replacing an upstream with a hosted registry of the same name now removes the upstream's grants.

Existing grants do not change. To audit them, run `pnpr grants export` and look at each grant that names a hosted registry or `*`. `$all` with `read` makes its packages public. `$authenticated` admits every account on the server. `$owners` with `publish` lets any signed-in account publish a new package name.
