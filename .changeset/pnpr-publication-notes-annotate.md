---
"@pnpm/pnpr": patch
---

Editing or deleting a publication release note now requires `annotate` permission on every member of the publication. Previously, the route checked `publish` permission, which blocked annotate-only credentials and allowed publish-only credentials to change notes.
