// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { packageDesignLab } from "./package-design-lab.mjs";

const commit = "a".repeat(40);

/** Creates a stand-in for the lab's Vite output, removed when the test ends. */
function builtLab(t, pages = ["design-lab.html", "design-lab-popout.html"]) {
  const root = mkdtempSync(join(tmpdir(), "nightfall-design-lab-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const directory = join(root, "dist");
  mkdirSync(join(directory, "notices"), { recursive: true });
  for (const page of pages) writeFileSync(join(directory, page), page);
  writeFileSync(join(directory, "notices/frontend.json"), "[]");
  const logo = join(root, "logo.svg");
  writeFileSync(logo, "<svg/>");
  return { directory, logo };
}

/** The packaged folder serves the lab as its index, with its logo and source commit beside it. */
test("packages the built design lab as a self-contained folder", (t) => {
  const { directory, logo } = builtLab(t);
  packageDesignLab(directory, logo, commit);
  assert.deepEqual(readdirSync(directory).sort(), [
    "design-lab-build.json",
    "design-lab-popout.html",
    "index.html",
    "logo.svg",
    "notices",
  ]);
  assert.equal(
    readFileSync(join(directory, "index.html"), "utf8"),
    "design-lab.html",
  );
  assert.deepEqual(readdirSync(join(directory, "notices")), []);
  assert.deepEqual(
    JSON.parse(readFileSync(join(directory, "design-lab-build.json"), "utf8")),
    { applicationCommit: commit },
  );
});

/** An incomplete build or an abbreviated commit fails instead of publishing a broken lab. */
test("refuses an incomplete build or commit", (t) => {
  const { directory, logo } = builtLab(t, ["design-lab.html"]);
  assert.throws(
    () => packageDesignLab(directory, logo, commit),
    /design-lab-popout\.html is missing/,
  );
  assert.throws(
    () => packageDesignLab(directory, logo, "abc123"),
    /full commit SHA/,
  );
});

/** Each demo the Developer Guide links by id exists in the lab, so a renamed demo can't leave a dead link. */
test("the UI design principles link demos that the lab has", () => {
  const repo = new URL("../", import.meta.url);
  const page = readFileSync(
    new URL("docs/internal/src/contributing/ui-design-principles.md", repo),
    "utf8",
  );
  const lab = readFileSync(new URL("webui/design-lab/main.tsx", repo), "utf8");
  const linked = [...page.matchAll(/\?component=([\w-]+)/g)].map(
    ([, id]) => id,
  );
  assert.ok(linked.length > 0);
  for (const id of linked) {
    assert.ok(lab.includes(`id: "${id}"`), `The lab has no "${id}" demo`);
  }
});
