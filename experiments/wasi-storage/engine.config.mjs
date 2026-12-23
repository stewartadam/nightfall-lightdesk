// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

const browserName =
  process.env.WASI_BROWSER ??
  process.env.NIGHTFALL_PLAYWRIGHT_BROWSER ??
  "chromium";
if (!["chromium", "firefox", "webkit"].includes(browserName))
  throw Error("Unknown WASI browser");
if (browserName !== "chromium" && process.env.WASI_PROFILE === "1")
  throw Error("CDP profiling requires Chromium");

export default {
  testDir: ".",
  testMatch: "engine.spec.mjs",
  use: { browserName },
  workers: 1,
  timeout: 600000,
};
