#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# pack_hashes_and_signature_verify: packs the built plugin with a throwaway
# minisign key, then checks that every [files] sha256 in the package matches
# its file and that `minisign -V` verifies plugin.toml against the throwaway
# public key (and fails once plugin.toml is changed). Also checks that
# plugin.wasm is the shipped component, not the probe build.
#
# Needs scripts/build-plugin.sh first, and minisign, zip and unzip.
# Local runs: DHRUVA_NAV=<dhruva-nav checkout> scripts/test-pack.sh
set -euo pipefail
cd "$(dirname "$0")/.."

for tool in minisign zip unzip sha256sum; do
  command -v "$tool" >/dev/null || { echo "needs $tool" >&2; exit 1; }
done

target="${CARGO_TARGET_DIR:-target}"
work="$target/pack-test"
rm -rf "$work"; mkdir -p "$work"

pack_hashes_and_signature_verify() {
  # A throwaway key, never kept: -W gives it no password.
  minisign -G -W -f -p "$work/throwaway.pub" -s "$work/throwaway.key" >/dev/null
  scripts/pack.sh -k "$work/throwaway.key" -p "$work/throwaway.pub" -o "$work/test.dhruvaplugin" >/dev/null

  mkdir "$work/unpacked"
  unzip -q "$work/test.dhruvaplugin" -d "$work/unpacked"
  local u="$work/unpacked"
  for f in plugin.toml plugin.wasm plugin.toml.minisig plugin.toml.pub; do
    [ -f "$u/$f" ] || { echo "FAIL: package has no $f" >&2; return 1; }
  done

  # The package holds the shipped component, never routing-probe.wasm.
  cmp -s "$target/plugins/routing.wasm" "$u/plugin.wasm" \
    || { echo "FAIL: plugin.wasm is not $target/plugins/routing.wasm" >&2; return 1; }

  # Every [files] entry matches its file, and no file is left out.
  local n=0 name hash
  while IFS='"' read -r _ name _ hash _; do
    [ "$(sha256sum "$u/$name" | cut -d' ' -f1)" = "$hash" ] \
      || { echo "FAIL: sha256 of $name does not match" >&2; return 1; }
    n=$((n + 1))
  done < <(sed -n '/^\[files\]/,$p' "$u/plugin.toml" | grep '^"')
  local on_disk
  on_disk="$(cd "$u" && find . -type f ! -name plugin.toml ! -name 'plugin.toml.*' | wc -l)"
  [ "$n" -ge 1 ] && [ "$n" -eq "$on_disk" ] \
    || { echo "FAIL: [files] lists $n files, package has $on_disk" >&2; return 1; }

  # The signature verifies against the throwaway public key ...
  minisign -V -q -p "$work/throwaway.pub" -m "$u/plugin.toml" -x "$u/plugin.toml.minisig" \
    || { echo "FAIL: signature does not verify" >&2; return 1; }
  cmp -s "$work/throwaway.pub" "$u/plugin.toml.pub" \
    || { echo "FAIL: package holds a different public key" >&2; return 1; }
  # ... and not once plugin.toml has changed.
  echo "# changed" >> "$u/plugin.toml"
  if minisign -V -q -p "$work/throwaway.pub" -m "$u/plugin.toml" -x "$u/plugin.toml.minisig" 2>/dev/null; then
    echo "FAIL: a changed plugin.toml still verifies" >&2; return 1
  fi
  echo "ok: pack_hashes_and_signature_verify ($n files hashed, signature verified)"
}

pack_hashes_and_signature_verify
rm -rf "$work"
