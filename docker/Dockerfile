# syntax=docker/dockerfile:1.7

# Dependabot keeps this digest current (.github/dependabot.yml).
FROM debian:stable-slim@sha256:a64d9dbf633e2a2503afac76be521dc25d9b5765150b30d31a3914d4ae969cab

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
