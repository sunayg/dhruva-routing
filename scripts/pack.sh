#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Packs the built routing plugin as <id>-<version>.dhruvaplugin.
#
#   scripts/pack.sh [-o OUT] [-k SECRET_KEY [-p PUBLIC_KEY]]
#
# Needs scripts/build-plugin.sh first (it makes <target>/plugins/routing.wasm).
# The work is done by dhruva-nav's scripts/pack-plugin.sh, taken at the same
# commit as the SDK dependency in crates/plugin/Cargo.toml, so the package
# format always matches the API the plugin was built for. For a local copy of
# dhruva-nav, set DHRUVA_NAV=<path to the checkout>.
# ROUTING_ID=test.routing, set for both scripts, makes a test build that can be
# installed beside the real one.
# -k signs with a minisign secret key (minisign asks for its password on
# standard input). The key is never read or copied by this script. With -k
# and no -p, the package carries dhruva-nav's project public key
# (crates/dhruva-engine/assets/plugin-keys/dhruva-plugins.pub) from the same
# commit, the key the app trusts for the reserved id.
set -euo pipefail
cd "$(dirname "$0")/.."

target="${CARGO_TARGET_DIR:-target}"
wasm="$target/plugins/routing.wasm"
[ -f "$wasm" ] || { echo "no $wasm; run scripts/build-plugin.sh first" >&2; exit 1; }

pack_dir="$target/pack"
mkdir -p "$pack_dir"

if [ -n "${DHRUVA_NAV:-}" ]; then
  nav_file() { cat "$DHRUVA_NAV/$1"; }
  packer="$DHRUVA_NAV/scripts/pack-plugin.sh"
  [ -f "$packer" ] || { echo "no $packer" >&2; exit 1; }
else
  rev="$(sed -n '/^dhruva-plugin-sdk *=/s/.*rev *= *"\([0-9a-f]\{40\}\)".*/\1/p' crates/plugin/Cargo.toml | head -n 1)"
  [ -n "$rev" ] || { echo "no rev for dhruva-plugin-sdk in crates/plugin/Cargo.toml" >&2; exit 1; }
  nav_file() { curl -fsSL "https://raw.githubusercontent.com/sunayg/dhruva-nav/$rev/$1"; }
  packer="$pack_dir/pack-plugin-$rev.sh"
  if [ ! -f "$packer" ]; then
    nav_file scripts/pack-plugin.sh > "$packer.part"
    mv "$packer.part" "$packer"
  fi
fi

# Signing without -p: use the project's public key.
args=("$@"); signing=0; has_p=0
for a in "$@"; do
  [ "$a" = "-k" ] && signing=1
  [ "$a" = "-p" ] && has_p=1
done
if [ "$signing" = 1 ] && [ "$has_p" = 0 ]; then
  nav_file crates/dhruva-engine/assets/plugin-keys/dhruva-plugins.pub > "$pack_dir/dhruva-plugins.pub"
  args+=(-p "$pack_dir/dhruva-plugins.pub")
fi

# plugin.toml has no [files] table here; the packer adds it.
stage="$pack_dir/stage"
rm -rf "$stage"; mkdir -p "$stage"
id="${ROUTING_ID:-org.dhruva.routing}"
sed "s/^id = .*/id = \"$id\"/" plugin.toml > "$stage/plugin.toml"
# the wasm knows its own files in the store by this id
grep -aqF "$id" "$wasm" || { echo "$wasm was not built for $id; run ROUTING_ID=$id scripts/build-plugin.sh" >&2; exit 1; }
cp "$wasm" "$stage/plugin.wasm"

# The packer writes <id>-<version>.dhruvaplugin in the current folder.
exec bash "$packer" "$stage" "${args[@]}"
