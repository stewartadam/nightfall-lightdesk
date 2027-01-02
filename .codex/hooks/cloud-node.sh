#!/bin/bash
# SPDX-License-Identifier: MPL-2.0
#
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# pnpm can prepend directories to PATH. Skip every copy of this launcher
# without changing the PATH inherited by Node and its children.
set -euo pipefail
mapfile -t candidates <<< "$(type -ap node)"
for node in "${candidates[@]}"; do
  [[ "$node" -ef "$0" ]] && continue

  # tail never collects orphan exit statuses. Supervise the entire test
  # runner so its workers can still observe their children's exit signals.
  if [[ ${1:-} == --test && $(</proc/1/comm) == tail ]]; then
    exec /workspace/.sysroot/usr/bin/tini -s -- "$node" "$@"
  fi
  exec "$node" "$@"
done

echo "No Node executable found beyond the cloud launcher. Cannot run Node." >&2
exit 127
