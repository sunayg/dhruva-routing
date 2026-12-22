#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Fetch the classic weather_routing_pi code (pinned) and the OpenCPN
# support libraries it was built with (opencpn-libs, pinned by the
# upstream repo's own submodule entry).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
UP_URL=https://github.com/rgleason/weather_routing_pi
UP_COMMIT=ed07e567c22e5c65d1711f7a4ded654101912043        # tag v1.15.45.7
LIBS_URL=https://github.com/OpenCPN/opencpn-libs
LIBS_COMMIT=823c5d8bbb31546f3aee3d75a70568a46ff4cb04      # submodule of the commit above
scratch="${DHRUVA_SCRATCH:-$HOME/.cache/dhruva-scratch}/routing-ref"
mkdir -p "$scratch"

if [ ! -d "$here/upstream/.git" ]; then
  git clone --quiet "$UP_URL" "$here/upstream"
fi
git -C "$here/upstream" checkout --quiet "$UP_COMMIT"
got=$(git -C "$here/upstream" rev-parse HEAD)
[ "$got" = "$UP_COMMIT" ] || { echo "upstream hash mismatch: $got" >&2; exit 1; }
sub=$(git -C "$here/upstream" ls-tree HEAD opencpn-libs | awk '{print $3}')
[ "$sub" = "$LIBS_COMMIT" ] || { echo "submodule pin changed: $sub" >&2; exit 1; }
echo "upstream OK: $got"

if [ ! -d "$scratch/opencpn-libs/.git" ]; then
  git clone --quiet "$LIBS_URL" "$scratch/opencpn-libs"
fi
git -C "$scratch/opencpn-libs" checkout --quiet "$LIBS_COMMIT"
got=$(git -C "$scratch/opencpn-libs" rev-parse HEAD)
[ "$got" = "$LIBS_COMMIT" ] || { echo "opencpn-libs hash mismatch: $got" >&2; exit 1; }
echo "opencpn-libs OK: $got"
# The build reads the libs from here:
ln -sfn "$scratch/opencpn-libs" "$here/opencpn-libs"
