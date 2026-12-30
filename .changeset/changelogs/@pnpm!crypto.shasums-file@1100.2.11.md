## 1100.2.11

### Patch Changes

- pnpm now rejects a Node.js release signed with a release key that the Node.js project revoked in December 2026, because the key may have been stolen. The releases that key signed earlier, such as Node.js 22.22.0, still install.

- Updated the embedded Node.js release keys to the current canonical `nodejs/release-keys` list.
