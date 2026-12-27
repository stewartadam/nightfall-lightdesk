// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { getEngineProtocol } from "./api";
import type { EngineRuntimeConfig } from "./engine-runtime-protocol";
import { isE2eBuild } from "./test-mode";

/** Stable identifier for the release-owned browser demo sample. */
export const BROWSER_DEMO_SAMPLE_ID = "nightfall-demo-v1";

const BROWSER_DEMO_SHOWFILE_PATH =
  "nightfall-demo.nightfall-show/showfile.json.gz";

/**
 * Resolve the demo showfile beneath one deployed application base. The file keeps the same
 * path in every build, so the build ID goes in the query string: the embedded runtime caches
 * the showfile without revalidating, and a new build must not reuse the previous one's copy.
 */
export function resolveBrowserDemoShowfileUrl(
  basePath: string,
  documentUrl: string,
  buildId: string,
): string {
  const applicationBaseUrl = new URL(basePath, documentUrl);
  const showfileUrl = new URL(BROWSER_DEMO_SHOWFILE_PATH, applicationBaseUrl);
  showfileUrl.searchParams.set("build", buildId);
  return showfileUrl.href;
}

/** Returns whether the current page explicitly selected the embedded demo runtime. */
export function isEmbeddedDemoRuntime(): boolean {
  if (typeof window === "undefined") return false;
  return (
    import.meta.env.MODE === "browser-demo" ||
    ((import.meta.env.DEV || isE2eBuild) &&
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
        // Read the build define here rather than through app-metadata, so node tests can
        // import this module without the defines that only Vite builds provide.
        __NIGHTFALL_APP_BUILD_ID__,
      ),
    };
  }
  return {
    mode: "remote",
    websocketUrl,
    engineProtocol: getEngineProtocol(),
  };
}
