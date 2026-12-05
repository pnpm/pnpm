import { createRequire } from 'node:module'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const require = createRequire(import.meta.url)
const appDir = path.dirname(require.resolve('@pnpm/pnpr.apps.pnpr-web/package.json'))

// Mirrors the app component's own vite.config.mjs, which explains the `tty`
// alias and the `process` stand-ins.
export default {
  // pnpr inserts a `<base>` that points at the UI root, so asset URLs stay
  // relative and work behind any path prefix.
  base: './',
  build: {
    outDir: fileURLToPath(new URL('../npm/pnpr-ui/dist', import.meta.url)),
    emptyOutDir: true,
  },
  plugins: [selfHostInter()],
  resolve: {
    alias: {
      tty: path.join(appDir, 'tty-stub.mjs'),
    },
  },
  define: {
    'process.env.PNPR_BASE_URL': 'undefined',
    'process.stderr': JSON.stringify({ fd: 2, isTTY: false }),
    'process.stdout': JSON.stringify({ fd: 1, isTTY: false }),
  },
}

const THIRD_PARTY_FONT_HOSTS = ['fonts.googleapis.com', 'fonts.gstatic.com']
const FONTSOURCE_INTER_CSS = '@fontsource-variable/inter/index.css'
const FONTSOURCE_FAMILY = "font-family: 'Inter Variable';"
const THEME_FAMILY = "font-family: 'Inter';"

/**
 * Serves Inter from the bundle, so the UI makes no third-party requests and
 * pnpr's CSP can stay `font-src 'self'`.
 *
 * - Drops the design theme's Google Fonts `@import`.
 * - Renames the faces of `@fontsource-variable/inter` to `Inter`, the family
 *   the theme asks for.
 * - Fails the build when an output file still names a Google Fonts host.
 */
function selfHostInter () {
  return {
    name: 'pnpr-ui:self-host-inter',
    enforce: 'pre',
    transform (code, id) {
      if (id.endsWith(FONTSOURCE_INTER_CSS)) {
        if (!code.includes(FONTSOURCE_FAMILY)) {
          this.error(`${id} declares no ${FONTSOURCE_FAMILY}`)
        }
        return code.replaceAll(FONTSOURCE_FAMILY, THEME_FAMILY)
      }
      if (!id.endsWith('.scss') && !id.endsWith('.css')) return undefined
      return code
        .split('\n')
        .filter((line) => !isThirdPartyFontImport(line))
        .join('\n')
    },
    generateBundle (_options, bundle) {
      for (const output of Object.values(bundle)) {
        const content = output.type === 'chunk' ? output.code : output.source
        if (typeof content !== 'string') continue
        const host = THIRD_PARTY_FONT_HOSTS.find((fontHost) => content.includes(fontHost))
        if (host) this.error(`${output.fileName} loads a font from ${host}`)
      }
    },
  }
}

function isThirdPartyFontImport (line) {
  const trimmed = line.trim()
  return trimmed.startsWith('@import') && THIRD_PARTY_FONT_HOSTS.some((host) => trimmed.includes(host))
}
