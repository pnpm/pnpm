---
"pnpm": patch
---

In StackBlitz WebContainers, a response without a body, such as one to a `HEAD` request or a `204`, now keeps its `Content-Length` and `Content-Encoding` headers [#18991](https://github.com/pnpm/pnpm/issues/18991).
