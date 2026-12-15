#!/usr/bin/env bash
# Keep space for cache extraction, Rust artifacts and the linker's temporary output.
set -euo pipefail

directories=(/usr/share/dotnet /usr/local/lib/android /opt/ghc)
minimum_free_gib=50
while (( $# > 0 )); do
  case "$1" in
    --extended)
      directories+=(/opt/hostedtoolcache/CodeQL /usr/local/share/powershell
        /usr/local/share/chromium /usr/local/lib/node_modules)
      shift
      ;;
    --min-free-gib)
      # Keep the existing baseline as the floor and reject arithmetic input.
      if (( $# < 2 )) || [[ ! "$2" =~ ^[1-9][0-9]{1,2}$ ]] \
        || (( $2 < 50 || $2 > 200 )); then
        echo '--min-free-gib requires an integer from 50 through 200' >&2
        exit 1
      fi
      minimum_free_gib="$2"
      shift 2
      ;;
    *) echo 'usage: ci-prepare-disk.sh [--extended] [--min-free-gib 50..200]' >&2; exit 1 ;;
  esac
done

available_kib="$(LC_ALL=C df -Pk . | awk 'NR == 2 { print $4 }')"
if [[ ! "$available_kib" =~ ^[0-9]+$ ]]; then
  echo 'Cannot determine available build disk space' >&2
  exit 1
fi
df -h .
# Hosted images can already have >80 GiB free. Deleting Android there costs
# over a minute without helping smaller builds. Broad foundation tests request
# more headroom for a restored cache plus their complete selected target graph.
if (( available_kib >= minimum_free_gib * 1024 * 1024 )); then
  echo "Skipping SDK cleanup: at least $minimum_free_gib GiB already available"
else
  for directory in "${directories[@]}"; do
    start=$SECONDS
    sudo rm -rf "$directory"
    echo "Cleanup $directory: $((SECONDS - start))s"
    df -h .
  done
fi
