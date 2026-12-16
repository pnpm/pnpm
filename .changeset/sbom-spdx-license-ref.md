---
"pnpm": patch
---

`pnpm sbom --sbom-format spdx` now writes a license that is not an SPDX identifier or expression, such as `UNLICENSED`, as a `LicenseRef-` identifier. The document lists each one in `hasExtractedLicensingInfos` with the original text. Before, the SBOM put the raw text in `licenseDeclared` and `licenseConcluded`, which strict SPDX validators reject. Each `LicenseRef-` that a license expression names is now listed there too, so every reference in the document is declared. If several packages name the same `LicenseRef-`, each package gets its own. An SPDX identifier in a different case, such as `mit`, is now written in its canonical form.
