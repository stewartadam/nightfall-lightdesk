// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import config from "../../playwright.config.ts";

export default {
  ...config,
  testDir: ".",
  testMatch: "app.spec.mjs",
  timeout: 360000,
  workers: 1,
  retries: 0,
  reporter: "list",
  use: {
    ...config.use,
    channel: undefined,
    video: "off",
    viewport: { width: 1100, height: 720 },
    launchOptions: { args: ["--mute-audio", "--enable-unsafe-swiftshader"] },
  },
};
