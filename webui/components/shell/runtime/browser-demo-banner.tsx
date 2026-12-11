// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { Show } from "solid-js";
import { engineRuntime, getWebSocketUrl } from "../../../lib/engine-runtime";
import {
  configuredEngineRuntime,
  isEmbeddedDemoRuntime,
} from "../../../lib/runtime-config";
import { Button } from "../../ui/visual-language/button";

/**
 * Replaces the embedded demo world with a freshly seeded deterministic sample, discarding
 * the shows saved in the demo's browser storage.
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

/** Keeps the demo reset action available in the application toolbar. */
export default function BrowserDemoBanner() {
  return (
    <Show when={isEmbeddedDemoRuntime()}>
      <aside
        class="nf-browser-demo-banner flex shrink-0 items-center gap-3"
        data-testid="browser-demo-banner"
      >
        <Button
          size="inline"
          variant="primary"
          type="button"
          data-testid="browser-demo-reset"
          onClick={resetBrowserDemo}
        >
          Reset demo
        </Button>
      </aside>
    </Show>
  );
}
