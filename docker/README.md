# pnpm base Docker image

Official base image for pnpm, published to GitHub Container Registry.

```
ghcr.io/pnpm/pnpm
```

Based on `debian:stable-slim` with the pnpm standalone binary. Node.js is **not** bundled — install the version you need inside your own image with `pnpm runtime set node <version> -g` (the `-g` flag makes `node` available on `PATH` for subsequent layers and at runtime).

## Tags

| Tag                   | Meaning                                                                 |
| --------------------- | ----------------------------------------------------------------------- |
| `<version>`           | Exact, immutable (e.g. `11.0.0`). Includes prereleases.                 |
| `<major>`             | Tracks the latest stable release within that major (e.g. `11`).         |
| `latest`              | Highest stable pnpm version. Not updated for prereleases.               |
| `<version>-alpine`, `<major>-alpine`, `alpine` | The same, based on Alpine Linux with the musl build of pnpm. |
| `<version>-distroless`, `<major>-distroless`, `distroless` | The same, based on [distroless](https://github.com/GoogleContainerTools/distroless), without a shell or a system package manager. |

## Alpine variant

The `-alpine` tags are based on `alpine:3.24` and contain the musl build of pnpm in `/opt/pnpm`. They are published for pnpm 12 and later.

To add pnpm to an existing image, such as `node:<version>-alpine`, copy the whole directory. The `dist` directory next to the binary holds the bundled `node-gyp`:

```dockerfile
FROM node:24-alpine
COPY --from=ghcr.io/pnpm/pnpm:12-alpine /opt/pnpm /opt/pnpm
RUN for bin in pnpm pn pnpx pnx; do ln -s "/opt/pnpm/$bin" "/usr/local/bin/$bin"; done
```

## Distroless variant

The `-distroless` tags are the `pnpm-distroless` stage of `Dockerfile`, based on `gcr.io/distroless/cc`. They are published for pnpm 12 and later. See [the documentation](https://pnpm.io/docker#distroless-image) for usage and limitations.

The stage copies `env` and libatomic from the Debian stage, so both base images have to be on the same Debian release.

## Supported platforms

`linux/amd64`, `linux/arm64`.

## Usage

Install Node.js explicitly with `pnpm runtime set`:

```dockerfile
FROM ghcr.io/pnpm/pnpm:latest
RUN pnpm runtime set node 22 -g
WORKDIR /app
COPY . .
RUN pnpm install --frozen-lockfile
CMD ["node", "index.js"]
```

Or let pnpm install Node.js from `devEngines.runtime` in your `package.json`:

```json
{
  "devEngines": {
    "runtime": {
      "name": "node",
      "version": "22.x",
      "onFail": "download"
    }
  }
}
```

```dockerfile
FROM ghcr.io/pnpm/pnpm:latest
WORKDIR /app
COPY package.json pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY . .
CMD ["pnpm", "start"]
```

## Build locally

```sh
VERSION=11.0.0-rc.2
SHA=$(curl -fsSL "https://github.com/pnpm/pnpm/releases/download/v${VERSION}/pnpm-linux-x64.tar.gz" \
      | sha256sum | awk '{print $1}')
docker buildx build \
  --build-arg PNPM_VERSION=${VERSION} \
  --build-arg PNPM_SHA256_AMD64=${SHA} \
  --platform linux/amd64 \
  --load \
  -t pnpm-test ./docker
docker run --rm pnpm-test pnpm --version
```

For the Alpine image, checksum `pnpm-linux-x64-musl.tar.gz` instead and pass `-f docker/Dockerfile.alpine`. For the distroless image, pass `--target pnpm-distroless`.

## Release

Images are built and pushed by [`.github/workflows/docker.yml`](../.github/workflows/docker.yml) on `release: published`, or manually via `workflow_dispatch`. The build fails if `pnpm --version` in the image doesn't match the `PNPM_VERSION` build-arg.
