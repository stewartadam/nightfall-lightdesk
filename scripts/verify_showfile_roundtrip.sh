#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

set -euo pipefail

if ! command -v jq >/dev/null 2>&1; then
  echo "error: jq is required to compare normalized showfile JSON" >&2
  exit 1
fi

if [[ $# -gt 2 ]]; then
  echo "usage: $0 [show_folder | showfile_json showfile_backup_json]" >&2
  exit 1
fi

showfile_json=""
showfile_backup_json=""

if [[ $# -eq 2 ]]; then
  showfile_json="$1"
  showfile_backup_json="$2"
  for path in showfile_json showfile_backup_json; do
    if [[ -f "${!path}.gz" ]]; then
      printf -v "$path" '%s' "${!path}.gz"
    fi
  done
else
  show_dir="${1:-}"
  if [[ -z "$show_dir" ]]; then
    if [[ -n "${NIGHTFALL_DATA_DIR:-}" ]]; then
      data_dir="${NIGHTFALL_DATA_DIR}"
    else
      case "$(uname -s)" in
        Darwin)
          data_dir="${HOME}/Library/Application Support/live.nightfall.lightdesk"
          ;;
        Linux)
          data_dir="${XDG_DATA_HOME:-${HOME}/.local/share}/nightfall"
          ;;
        *)
          echo "error: unsupported platform for default data-dir lookup; provide paths explicitly" >&2
          exit 1
          ;;
      esac
    fi
    library="${NIGHTFALL_SHOWFILES_DIR:-}"
    if [[ -z "$library" ]]; then
      if [[ -f "${data_dir}/showfile-folder.json" ]]; then
        library=$(jq -er 'select(type == "string" and length > 0)' "${data_dir}/showfile-folder.json")
      elif [[ "$(uname -s)" == Linux ]] && command -v xdg-user-dir >/dev/null; then
        library="$(xdg-user-dir DOCUMENTS)/Nightfall"
      else
        library="${HOME}/Documents/Nightfall"
      fi
    fi
    show_dir="${library}/default.nightfall-show"
  fi

  # Compare the newest save with the one before it. Each save is a folder in revisions/ whose
  # manifest records its position in the save order.
  saves=()
  while IFS=$'\t' read -r _ save_dir; do
    saves+=("$save_dir")
  done < <(
    for manifest in "${show_dir}"/revisions/*/manifest.json; do
      [[ -f "$manifest" ]] || continue
      printf '%s\t%s\n' "$(jq -r '.sequence' "$manifest")" "$(dirname "$manifest")"
    done | sort -n
  )
  if [[ ${#saves[@]} -lt 2 ]]; then
    echo "error: fewer than two saves found in ${show_dir}" >&2
    exit 1
  fi
  showfile_json="${saves[${#saves[@]} - 1]}/showfile.json.gz"
  showfile_backup_json="${saves[${#saves[@]} - 2]}/showfile.json.gz"
fi

if [[ ! -f "$showfile_json" ]]; then
  echo "error: missing showfile JSON: $showfile_json" >&2
  exit 1
fi

if [[ ! -f "$showfile_backup_json" ]]; then
  echo "error: missing showfile backup JSON: $showfile_backup_json" >&2
  exit 1
fi

tmp_a="$(mktemp)"
tmp_b="$(mktemp)"
trap 'rm -f "$tmp_a" "$tmp_b"' EXIT

# Decode gzip snapshots while preserving plain JSON interchange support.
read_snapshot_json() {
  gzip -dcf "$1"
}

read_snapshot_json "$showfile_json" | jq -S . > "$tmp_a"
read_snapshot_json "$showfile_backup_json" | jq -S . > "$tmp_b"

if diff -u "$tmp_b" "$tmp_a"; then
  echo "ok: normalized showfile JSON matches backup snapshot"
else
  echo "error: normalized showfile JSON differs from backup snapshot" >&2
  exit 1
fi
