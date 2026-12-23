#!/usr/bin/env bash
# Builds, signs, installs Nimbra.app into /Applications, cleans debug build cache, and relaunches it.
# Flags:
#   --fast      Build with `dev-fast` profile (no LTO, 16 codegen units — much faster local rebuilds).
#   --clean     Remove the entire target/ directory after installing (saves maximum disk space).
#   --no-build  Install existing target/bundle/Nimbra.app without rebuilding.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

CLEAN_ALL=0
DO_BUILD=1
for arg in "$@"; do
  case "$arg" in
    --fast) export NIMBRA_CARGO_PROFILE="dev-fast" ;;
    --clean) CLEAN_ALL=1 ;;
    --no-build) DO_BUILD=0 ;;
    *) echo "Unknown option: $arg" >&2; exit 1 ;;
  esac
done

if [ "$DO_BUILD" -eq 1 ]; then
  ./scripts/bundle-macos.sh
fi

if [ ! -d target/bundle/Nimbra.app ]; then
  echo "target/bundle/Nimbra.app not found; run without --no-build first." >&2
  exit 1
fi

killall nimbra 2>/dev/null || true
sleep 0.3
rm -rf /Applications/Nimbra.app
cp -R target/bundle/Nimbra.app /Applications/Nimbra.app
# Remove the duplicate bundle in target/bundle so macOS LaunchServices maps
# notification/calendar permissions unambiguously to /Applications/Nimbra.app.
rm -rf target/bundle/Nimbra.app
echo "Installed /Applications/Nimbra.app"

if [ "$CLEAN_ALL" -eq 1 ]; then
  rm -rf target
  echo "Cleaned entire target/ directory"
elif [ -d target/debug ]; then
  rm -rf target/debug
  echo "Cleaned target/debug cache"
fi

open /Applications/Nimbra.app
