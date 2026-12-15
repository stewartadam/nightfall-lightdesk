// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { engineRuntime, getWebSocketUrl } from "../../../lib/engine-runtime";
import { configuredEngineRuntime } from "../../../lib/runtime-config";

/**
 * Replaces the embedded demo world with a freshly seeded deterministic sample, discarding
 * the shows and fixture files saved in the demo's browser storage.
 */
export function resetBrowserDemo(): void {
  const config = configuredEngineRuntime(getWebSocketUrl());
  engineRuntime.stop();
  engineRuntime.start(
    config.mode === "embedded-demo"
      ? { ...config, resetStorage: true }
      : config,
  );
}
