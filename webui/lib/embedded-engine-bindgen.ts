// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import init, {
  BrowserEngine,
} from "../assets/browser-runtime/nightfall_browser_runtime.js";
import type {
  EmbeddedBrowserEngine,
  EmbeddedModule,
} from "./engine-runtime-embedded";
import { fetchGzippedWasm } from "./gzip-bounded";

/** Initialize the default demo module before the worker checks its generation. */
export async function loadEngine(): Promise<EmbeddedModule> {
  const url = new URL(
    "../assets/browser-runtime/nightfall_browser_runtime_bg.wasm.gz",
    import.meta.url,
  );
  const { memory } = await init({ module_or_path: fetchGzippedWasm(url) });
  return {
    memory,
    /** Construct the engine only for a generation that is still current. */
    create(sampleId: string, json: string): EmbeddedBrowserEngine {
      return new BrowserEngine(
        sampleId,
        json,
      ) as unknown as EmbeddedBrowserEngine;
    },
  };
}
