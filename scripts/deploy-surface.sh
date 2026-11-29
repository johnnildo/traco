#!/usr/bin/env bash
# Build here and install the binary + launcher on the Surface.
# Target: $SURFACE, or the first line of .deploy-target (git-ignored), e.g. user@host.
set -euo pipefail
cd "$(dirname "$0")/.."
SURFACE=${SURFACE:-$(head -n1 .deploy-target 2>/dev/null || true)}
if [ -z "$SURFACE" ]; then
    echo "set SURFACE=user@host or write it to .deploy-target" >&2
    exit 2
fi
cargo build --release
ssh "$SURFACE" "mkdir -p ~/.local/bin ~/.local/share/applications"
scp target/release/traco "$SURFACE":.local/bin/traco.new
ssh "$SURFACE" "mv ~/.local/bin/traco.new ~/.local/bin/traco"
scp packaging/traco.desktop "$SURFACE":.local/share/applications/traco.desktop
echo "deployed to $SURFACE"
