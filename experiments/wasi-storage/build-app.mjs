// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { copyFile } from "node:fs/promises";
import { join } from "node:path";
import { build as bundle } from "esbuild";
import { build } from "vite";

const baseline = process.env.WASI_BASELINE;
if (!baseline) throw Error("Set WASI_BASELINE to the matched demo package");
const output = "webui/dist/probe";

// Run from the repository root. Keep the production worker scheduler,
// decoder, renderer and UI. Substitute only the engine factory in this build.
await build({
  mode: "browser-demo",
  base: "/demo/app/probe/",
  build: { outDir: "dist/probe", emptyOutDir: true, sourcemap: false },
  worker: {
    /** Apply the instrumentation only to the disposable demo worker. */
    plugins: () => [
      {
        name: "probe-embedded-engine",
        enforce: "pre",
        /** Preserve the production tick loop and record its wall-clock intervals. */
        transform(code, id) {
          if (!id.endsWith("/engine-runtime-embedded.ts")) return;
          const start = code.indexOf('stage = "showfile fetch";');
          const end = code.indexOf("embeddedInitMs = performance.now()");
          const tick = "embeddedTickCount++;";
          if (start < 0 || end <= start || !code.includes(tick))
            throw Error("Embedded worker source changed");
          return (
            code.slice(0, start) +
            `stage = "probe boot";
            const host = self.name;
            const stored = host === "p1-sync";
            const json = stored ? undefined : await fetchEmbeddedShowfile(config.showfileUrl);
            const script = new URL("../" + (stored || host === "p1-json" ? "app-p1" : "bindgen") + ".js", self.location.href);
            const module = await import(/* @vite-ignore */ script.href);
            const wasm = new URL(script.href + ".wasm.gz");
            const initialized = await module.default({ module_or_path: fetchGzippedWasm(wasm) });
            embeddedEngine = await module.create(config.sampleId, json);
            if (!isCurrent(generation)) return;
            self.probe = {host, ticks: [], memory: initialized.memory, init: performance.now() - initStartMs};
            ` +
            code.slice(end)
          ).replace(
            tick,
            tick +
              " self.probe.ticks.push([performance.timeOrigin + now, tickMs]);",
          );
        },
      },
    ],
  },
});

const pkg = join(baseline, "nightfall_browser_runtime");
const here = import.meta.dirname;
await copyFile(`${pkg}.js`, join(output, "base.js"));
await copyFile(`${pkg}_bg.wasm.gz`, join(output, "bindgen.js.wasm.gz"));
await copyFile(join(here, "app-bindgen.js"), join(output, "bindgen.js"));
await copyFile(
  join(here, "out/engine/app-p1.wasm.gz"),
  join(output, "app-p1.js.wasm.gz"),
);
await bundle({
  entryPoints: [join(here, "app-p1.js")],
  bundle: true,
  format: "esm",
  platform: "browser",
  outfile: join(output, "app-p1.js"),
});
