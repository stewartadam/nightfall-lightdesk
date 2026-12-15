// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type { EngineRuntimeConfig } from "./engine-runtime-protocol";
import { isE2eBuild } from "./test-mode";

/** Stable identifier for the release-owned browser demo sample. */
export const BROWSER_DEMO_SAMPLE_ID = "nightfall-demo-v1";

const BROWSER_DEMO_SHOWFILE_PATH =
  "nightfall-demo.nightfall-show/showfile.json.gz";

/** Resolve the immutable demo showfile beneath one deployed application base. */
export function resolveBrowserDemoShowfileUrl(
  basePath: string,
  documentUrl: string,
): string {
  const applicationBaseUrl = new URL(basePath, documentUrl);
  return new URL(BROWSER_DEMO_SHOWFILE_PATH, applicationBaseUrl).href;
}

/** Returns whether the current page explicitly selected the embedded demo runtime. */
export function isEmbeddedDemoRuntime(): boolean {
  if (typeof window === "undefined") return false;
  const env = import.meta.env ?? {};
  return (
    env.MODE === "browser-demo" ||
    ((env.DEV || isE2eBuild) &&
      new URLSearchParams(window.location.search).get("engine") ===
        "embedded-demo")
  );
}

/** Builds the runtime configuration selected by the current page URL. */
export function configuredEngineRuntime(
  websocketUrl: string,
): EngineRuntimeConfig {
  if (isEmbeddedDemoRuntime()) {
    return {
      mode: "embedded-demo",
      sampleId: BROWSER_DEMO_SAMPLE_ID,
      showfileUrl: resolveBrowserDemoShowfileUrl(
        import.meta.env.BASE_URL,
        window.location.href,
      ),
    };
  }
  return { mode: "remote", websocketUrl };
}

/**
 * Path segment under the application base where the demo's service worker answers the
 * requests a native backend would serve under `/api/`.
 */
export const DEMO_API_SEGMENT = "demo-engine";

/**
 * Returns the base URL the embedded demo serves backend routes from: a path under the
 * application base that its service worker answers from the engine, on the page's own origin.
 */
export function demoBackendUrl(basePath: string, documentUrl: string): string {
  return new URL(DEMO_API_SEGMENT, new URL(basePath, documentUrl)).href;
}
