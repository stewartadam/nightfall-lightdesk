#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Store the launch switches beside the Chromium build they apply to. Each
# Playwright upgrade gets its own settings, even across separate shells.
set -eu
webgl="--use-angle=gl-egl --ignore-gpu-blocklist"
browser=$(node -p 'require("@playwright/test").chromium.executablePath()')
dir=$(dirname "$browser")
library="$dir/libvk_swiftshader.so"
original="$dir/libvk_swiftshader_original.so"

# Codex Cloud prepares signed Debian package lists without root access.
# Keep the driver private to this Chromium build via the shim's run path.
install_lavapipe() (
  set -e
  [[ -f "$library" ]]
  exec 9>"$dir/.nightfall-lavapipe.lock"
  flock 9
  packages=(libvulkan-dev mesa-vulkan-drivers)
  rpath='$ORIGIN'
  if ! dpkg -s "${packages[@]}" >/dev/null 2>&1; then
    if (( EUID == 0 )); then
      apt-get update -qq
      DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${packages[@]}"
    else
      local_root="$dir/nightfall-mesa"
      arch=$(dpkg-architecture -qDEB_HOST_MULTIARCH)
      if [[ ! -d "$local_root" ]]; then
        tmp=$(mktemp -d "$dir/.mesa.XXXXXXXX")
        trap 'rm -rf "$tmp"' EXIT
        (
          cd "$tmp"
          apt-get -o Dir::Etc::sourcelist=/workspace/nightfall-debian.sources \
            -o Dir::Etc::sourceparts=- -o Dir::State::lists=/workspace/.apt/lists \
            download "${packages[@]}"
          for package in *.deb; do dpkg-deb -x "$package" mesa; done
          mv mesa "$local_root"
        )
      fi
      export CPATH="$local_root/usr/include${CPATH:+:$CPATH}"
      rpath+=":\$ORIGIN/nightfall-mesa/usr/lib/$arch"
    fi
  fi
  cc -shared -fPIC -O2 -fvisibility=hidden -Wl,-rpath,"$rpath" \
    -o "$library.new" scripts/lavapipe-swiftshader.c
  # A hard link preserves the original across atomic replacement and lets
  # the flags check below detect an interrupted first install.
  if [[ ! -f "$original" ]]; then ln "$library" "$original"; fi
  mv "$library.new" "$library"
)

# An if condition on the function itself would disable errexit inside it.
set +e
install_lavapipe >&2
status=$?
set -e
if (( status == 0 )); then
  # Developer features expose the adapter name to the @gpu gate.
  args="$webgl --enable-unsafe-webgpu --use-webgpu-adapter=swiftshader --enable-webgpu-developer-features"
else
  echo "Lavapipe setup failed, falling back to WebGL" >&2
  args="$webgl"
fi
printf '%s\n' "$args" >"$dir/.nightfall-chromium-args"
