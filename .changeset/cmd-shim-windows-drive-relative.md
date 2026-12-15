---
"pnpm": patch
---

On Windows, bin shims now point to a target on the same drive with a relative path even when the drive letters differ in case. A target on another drive or UNC share is still written as an absolute path [#19014](https://github.com/pnpm/pnpm/issues/19014).
