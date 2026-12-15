#!/usr/bin/env bash
# Builds, signs, installs Nimbra.app into /Applications, and relaunches it.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

./scripts/bundle-macos.sh
killall nimbra 2>/dev/null || true
sleep 0.3
rm -rf /Applications/Nimbra.app
cp -R target/bundle/Nimbra.app /Applications/Nimbra.app
echo "Installed /Applications/Nimbra.app"
open /Applications/Nimbra.app
