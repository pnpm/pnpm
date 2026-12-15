---
"pnpm": patch
---

pnpm now leaves the symbolic links of a zip archive out when it extracts a runtime or another archive that does not keep links, as it does for a tarball. It used to store each link as an executable file holding the link's target [#18993](https://github.com/pnpm/pnpm/issues/18993).
