// SPDX-License-Identifier: MPL-2.0

export default {
  testDir: ".",
  testMatch: "engine.spec.mjs",
  use: { browserName: "chromium" },
  workers: 1,
  timeout: 600000,
};
