#!/usr/bin/env bash
# Retry a release build. Pass --auditable first to embed the dependency graph.
#
# The release runners occasionally hit transient failures that a plain rerun
# clears: the Apple linker has segfaulted mid-build, and tool downloads can
# time out. Cargo keeps every crate a failed attempt did finish, so a retry
# only redoes the crate that died. This wrapper saves the maintainer from
# waiting on the whole run, then clicking "re-run failed jobs".
#
# An Apple target builds with Cargo. cross has no image for it
# and would only call cargo, and cross publishes no arm64 macOS build, so the
# Apple Silicon runners could only run it through Rosetta.

set -euo pipefail

attempts=3
delay_seconds=15

if [[ ${1:-} == --auditable ]]; then
  shift
  # cargo-auditable invokes CARGO and sets RUSTC_WORKSPACE_WRAPPER to its
  # own absolute path. cross needs both the variable and the file inside
  # the container. Apple and MSVC targets build on the host.
  if [[ $OSTYPE == linux* ]]; then
    export CARGO=cross
    export CROSS_BUILD_ENV_VOLUMES=RUSTC_WORKSPACE_WRAPPER
    export CROSS_BUILD_ENV_PASSTHROUGH=RUSTC_WORKSPACE_WRAPPER
  else
    export CARGO=cargo
  fi
  command=(cargo-auditable auditable build)
else
  command=(cross build)
  for arg in "$@"; do
    if [[ "$arg" == --target=*-apple-darwin ]]; then
      command=(cargo build)
    fi
  done
fi

for attempt in $(seq 1 "$attempts"); do
  if "${command[@]}" "$@"; then
    exit 0
  fi
  if [ "$attempt" -lt "$attempts" ]; then
    echo "::warning::${command[*]} failed (attempt $attempt of $attempts), retrying in ${delay_seconds}s" >&2
    sleep "$delay_seconds"
  fi
done

echo "::error::${command[*]} failed after $attempts attempts" >&2
exit 1
