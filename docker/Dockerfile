# syntax=docker/dockerfile:1.7

# Dependabot keeps the base image digests current (.github/dependabot.yml).
FROM debian:stable-slim@sha256:a64d9dbf633e2a2503afac76be521dc25d9b5765150b30d31a3914d4ae969cab AS pnpm-debian

ARG PNPM_VERSION
ARG PNPM_SHA256_AMD64
ARG PNPM_SHA256_ARM64
ARG TARGETARCH

ENV PNPM_HOME=/pnpm
ENV PATH=$PNPM_HOME/bin:$PATH

RUN set -eu; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates curl libatomic1; \
    rm -rf /var/lib/apt/lists/*

RUN --mount=type=bind,source=install-pnpm.sh,target=/tmp/install-pnpm.sh \
    PNPM_ASSET_SUFFIX= sh /tmp/install-pnpm.sh

WORKDIR /app

FROM gcr.io/distroless/cc:latest@sha256:d3060f1f46d2e4b2e11b5dfc1244df4402ec9f3e3cc2ecca5eae6bd1ee76890a AS pnpm-distroless

ENV PNPM_HOME=/pnpm
ENV PATH=$PNPM_HOME/bin:/opt/pnpm:$PATH
# The image has no shell to run scripts or the shell shims in node_modules/.bin.
ENV PNPM_CONFIG_SHELL_EMULATOR=true
ENV PNPM_CONFIG_PREFER_SYMLINKED_EXECUTABLES=true

# Executables of npm packages start with "#!/usr/bin/env node".
COPY --from=pnpm-debian /usr/bin/env /usr/bin/
# The Node.js builds that `pnpm runtime` installs can link against libatomic.
COPY --from=pnpm-debian /usr/lib/*-linux-gnu/libatomic.so.1 /usr/lib/
COPY --from=pnpm-debian /opt/pnpm /opt/pnpm
# 65532 is the "nonroot" user of the distroless images.
COPY --from=pnpm-debian --chown=65532:65532 /pnpm/ /pnpm/
COPY --from=pnpm-debian --chown=65532:65532 /app/ /app/

# Fails when `env` from the Debian stage needs a newer glibc than this base has.
RUN ["/usr/bin/env", "pnpm", "--version"]

WORKDIR /app

# The last stage is the one built without `--target`.
FROM pnpm-debian
