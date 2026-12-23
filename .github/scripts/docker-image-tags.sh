#!/usr/bin/env bash
# Prints the mutable tags the Docker workflow points at a published release,
# one "<target> <source>" pair per line.
#
# Usage: docker-image-tags.sh <image> <version> [<variant>...] < release-tags
#
# stdin lists the tag names of the published stable releases, one per line.
# `<major>` and `latest` move only for the highest stable version in that
# major and overall, because maintenance releases of an older line are
# published after newer ones. Each `<variant>` names an image the release
# also has, such as "alpine", which gets `<major>-<variant>` and `<variant>`
# the same way.

set -euo pipefail

image=$1
version=$2
shift 2
variants=("$@")
major=${version%%.*}

stable=$(sed -n 's/^v\([0-9]*\.[0-9]*\.[0-9]*\)$/\1/p')
if [ -z "$stable" ]; then
  echo "no stable releases on stdin" >&2
  exit 1
fi
newest=$(printf '%s\n' "$stable" "$version" | sort -V | tail -n 1)
newest_in_major=$(printf '%s\n' "$stable" "$version" | grep "^${major}\." | sort -V | tail -n 1)

# Prints the default image's tag, then each variant's with the given prefix.
print_tags() {
  local tag=$1
  local variant_prefix=$2
  local variant
  echo "${image}:${tag} ${image}:${version}"
  for variant in ${variants[@]+"${variants[@]}"}; do
    echo "${image}:${variant_prefix}${variant} ${image}:${version}-${variant}"
  done
}

if [ "$version" = "$newest_in_major" ]; then
  print_tags "$major" "${major}-"
fi
if [ "$version" = "$newest" ]; then
  print_tags latest ''
fi
