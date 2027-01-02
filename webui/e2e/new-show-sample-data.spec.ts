// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  libraryShowSync,
  readShowfileJsonSync,
  savedShowfileAssetPathSync,
} from "../../scripts/showfile-storage.mjs";
import { API_BASE } from "../lib/api-path";
import { expect, test } from "./playwright-fixtures";

test.setTimeout(60_000);

/** Creates sample data from startup, checks its draft, and verifies the next new show defaults empty. */
test("new show optionally includes standalone sample data", async ({
  page,
  backendSlot,
}, testInfo) => {
  await page.addInitScript(() => {
    window.localStorage.removeItem("nightfall.e2eAutoOpenStartupShowfile");
  });
  await page.goto("/?startup:draftRecovery=false&e2e=1");
  const picker = page.getByRole("dialog", {
    name: "Open Showfile",
    exact: true,
  });
  await expect(picker).toBeVisible();
  await picker.getByRole("button", { name: "New showfile" }).click();
  const dialog = page.getByRole("dialog", {
    name: "New Showfile",
    exact: true,
  });
  const samples = dialog.getByRole("checkbox", { name: "Include sample data" });
  await expect(samples).not.toBeChecked();
  await dialog.getByLabel("Show name").fill("Sample Tour");
  await samples.check();
  await page.screenshot({ path: testInfo.outputPath("new-show-samples.png") });
  await dialog.getByRole("button", { name: "Create Show" }).click();
  await expect(dialog).not.toBeVisible();
  await expect(picker).not.toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(
        () => Object.keys((window as any).appStores.fixtures.get()).length,
      ),
    )
    .toBeGreaterThan(0);
  const snapshot = JSON.parse(
    readShowfileJsonSync(
      join(
        libraryShowSync(backendSlot.dataDir, "Sample Tour"),
        "draft",
        "showfile.json",
      ),
    ),
  );
  expect(snapshot.fixtures.patch).toHaveLength(56);
  expect(snapshot.scene_objects).toHaveLength(3);
  expect(snapshot.routes.output).toHaveLength(15);
  expect(
    snapshot.routes.output.every(
      (route: any) => route.target.type === "Console",
    ),
  ).toBe(true);
  expect(snapshot.routes.disabled).toEqual([]);
  expect(
    snapshot.scene_objects.every(
      (object: any) =>
        object.properties.type === "StageElement" &&
        !object.properties.data.model_path,
    ),
  ).toBe(true);
  expect(snapshot.timelines.length).toBeGreaterThan(0);
  for (const timeline of snapshot.timelines) {
    expect(timeline.audio_enabled).toBe(true);
    expect(timeline.use_beat_grid).toBe(true);
    expect(timeline.bpm).toBe(timeline.identifiers.id === 1 ? 108 : 168);
    const audioPath = timeline.audio_path as string;
    expect(audioPath).toMatch(/^timeline-audio\/[a-f0-9]+\/(lofi|rap)\.mp3$/);
    const bundledAudio = readFileSync(
      join(
        "crates/app-runtime/assets/sample-audio",
        audioPath.split("/").at(-1)!,
      ),
    );
    const show = libraryShowSync(backendSlot.dataDir, "Sample Tour");
    const { assets: draftFiles } = JSON.parse(
      readFileSync(join(show, "draft/manifest.json"), "utf8"),
    );
    const installedAudio = readFileSync(
      join(show, "assets", draftFiles[audioPath].file),
    );
    expect(installedAudio.equals(bundledAudio)).toBe(true);
    const response = await page.request.get(
      `${API_BASE}/showfiles/current/assets/${createHash("sha256").update(bundledAudio).digest("hex")}`,
    );
    expect(response.ok()).toBe(true);
    expect((await response.body()).equals(bundledAudio)).toBe(true);
  }
  expect(
    snapshot.fixtures.types.every(
      (fixtureType: any) => !fixtureType.library_asset_etag,
    ),
  ).toBe(true);
  expect(snapshot.fx_module).toEqual([]);
  for (const id of [4, 5, 29]) {
    expect(snapshot.clips.some((clip: any) => clip.identifiers.id === id)).toBe(
      false,
    );
  }
  expect(
    snapshot.fx.some((fx: any) => [1, 2].includes(fx.identifiers.id)),
  ).toBe(false);
  expect(
    snapshot.sequences.some((sequence: any) => sequence.identifiers.id === 29),
  ).toBe(false);

  await expect
    .poll(() =>
      page.evaluate(() =>
        localStorage.getItem("nightfall.currentShowfileName"),
      ),
    )
    .toBe("Sample Tour");

  const identityBeforeResync = await page.evaluate(async () => {
    const showfile = (await window.__nightfallHarness.load("app"))
      .showfileLoading;
    const runtime = window.__nightfallTest.runtime;
    const revision = showfile.currentShowfileRevision.get();
    const generation = runtime.resyncGeneration();
    localStorage.removeItem("nightfall.currentShowfileName");
    (window as any).appStores.send({
      module: "EngineCommand",
      command: { type: "ResyncState" },
    });
    return { revision, generation };
  });
  await expect
    .poll(async () =>
      page.evaluate(async () => {
        const runtime = window.__nightfallTest.runtime;
        return runtime.resyncGeneration();
      }),
    )
    .toBeGreaterThan(identityBeforeResync.generation);
  await expect
    .poll(() =>
      page.evaluate(() =>
        localStorage.getItem("nightfall.currentShowfileName"),
      ),
    )
    .toBe("Sample Tour");
  expect(
    await page.evaluate(async () => {
      const showfile = (await window.__nightfallHarness.load("app"))
        .showfileLoading;
      return showfile.currentShowfileRevision.get();
    }),
  ).toBe(identityBeforeResync.revision);

  await page.getByRole("button", { name: "Open command palette" }).click();
  await page.getByPlaceholder("Type a command or search...").fill("Open Patch");
  await page.keyboard.press("Enter");
  const patch = page.locator('[data-panel-kind="patch"]:visible');
  await expect(
    patch.getByRole("button", { name: "Add fixture", exact: true }),
  ).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("sample-show-patch.png"),
    animations: "disabled",
  });

  await page.getByRole("button", { name: "Open command palette" }).click();
  await page
    .getByPlaceholder("Type a command or search...")
    .fill("Open Visualizer");
  await page.keyboard.press("Enter");
  const visualizer = page.locator('[data-panel-id="panel-Visualizer"]');
  await expect(visualizer).toBeVisible();
  await expect(visualizer.locator("canvas")).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(
        () => Object.keys((window as any).appStores.sceneObjects.get()).length,
      ),
    )
    .toBe(3);
  await page.screenshot({
    path: testInfo.outputPath("sample-show-arrangement.png"),
    animations: "disabled",
  });

  for (const timeline of snapshot.timelines) {
    await page.evaluate((uid) => {
      const stores = (window as any).appStores;
      const timeline = stores.timelines.get()[uid];
      const api = stores.dockApi.get();
      const panelId = `sample-timeline-${uid}`;
      api.addPanel({
        id: panelId,
        component: "Timeline",
        title: timeline.identifiers.label,
        params: { initialTimelineUid: uid },
        position: { referencePanel: "panel-Visualizer", direction: "within" },
      });
      // Keep the beatgrid controls visible outside the compact toolbar's overflow menu.
      api.getPanel(panelId)?.api.maximize();
      api.getPanel(panelId)?.focus();
      // The narrow split moves BPM controls into the toolbar overflow.
      api.getPanel(panelId)?.api.maximize();
    }, timeline.identifiers.uid);
    await expect(
      page.getByRole("switch", { name: "Use beatgrid" }),
    ).toBeChecked();
    await page
      .getByRole("button", { name: "BPM controls", exact: true })
      .click();
    await expect(
      page.getByRole("textbox", { name: "Beatgrid BPM", exact: true }),
    ).toHaveValue(String(timeline.bpm));
    await page.screenshot({
      path: testInfo.outputPath(
        `sample-timeline-${timeline.identifiers.id}.png`,
      ),
      animations: "disabled",
    });
    await page.keyboard.press("Escape");
  }

  const saveResult = await page.evaluate(() =>
    (window as any).appStores.sendAndAwait({
      module: "ShowfileCommand",
      command: { type: "SaveShowfile" },
    }),
  );
  expect(saveResult.outcome.type).toBe("Succeeded");
  // The open draft reads its assets from the saved show's stored files.
  const savedShow = libraryShowSync(backendSlot.dataDir, "Sample Tour");
  for (const timeline of snapshot.timelines) {
    const savedAudio = readFileSync(
      savedShowfileAssetPathSync(savedShow, timeline.audio_path),
    );
    const response = await page.request.get(
      `${API_BASE}/showfiles/current/assets/${createHash("sha256").update(savedAudio).digest("hex")}`,
    );
    expect(savedAudio.length).toBeGreaterThan(0);
    expect((await response.body()).equals(savedAudio)).toBe(true);
  }

  await page.getByTitle("Menu", { exact: true }).click();
  await page.getByRole("button", { name: /New Showfile/ }).click();
  await expect(samples).not.toBeChecked();
  await samples.check();
  await page.screenshot({
    path: testInfo.outputPath("new-show-menu.png"),
    animations: "disabled",
  });
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.getByTitle("Menu", { exact: true }).click();
  await page.getByRole("button", { name: /New Showfile/ }).click();
  await expect(samples).not.toBeChecked();
  const originalDraft = readShowfileJsonSync(
    join(
      libraryShowSync(backendSlot.dataDir, "Sample Tour"),
      "draft",
      "showfile.json",
    ),
  );
  await dialog.getByLabel("Show name").fill(" sample tour ");
  await dialog.getByRole("button", { name: "Create Show" }).click();
  await expect(dialog.getByRole("document").getByRole("alert")).toContainText(
    "already exists",
  );
  await page.screenshot({
    path: testInfo.outputPath("duplicate-show-name.png"),
  });
  const duplicateResult = await page.evaluate(() =>
    (window as any).appStores.sendAndAwait({
      module: "ShowfileCommand",
      command: {
        type: "NewNamedShowfile",
        data: { name: "Sample Tour", include_sample_data: false },
      },
    }),
  );
  expect(duplicateResult.outcome.type).toBe("Failed");
  expect(
    readShowfileJsonSync(
      join(
        libraryShowSync(backendSlot.dataDir, "Sample Tour"),
        "draft",
        "showfile.json",
      ),
    ),
  ).toEqual(originalDraft);
  await dialog.getByLabel("Show name").fill("Empty Tour");
  await dialog.getByRole("button", { name: "Create Show" }).click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        localStorage.getItem("nightfall.currentShowfileName"),
      ),
    )
    .toBe("Empty Tour");
  await expect
    .poll(() =>
      page.evaluate(
        () => Object.keys((window as any).appStores.fixtures.get()).length,
      ),
    )
    .toBe(0);
  const empty = JSON.parse(
    readShowfileJsonSync(
      join(
        libraryShowSync(backendSlot.dataDir, "Empty Tour"),
        "draft",
        "showfile.json",
      ),
    ),
  );
  expect(empty.fixtures).toEqual({ types: [], patch: [] });
  expect(empty.timelines).toEqual([]);
  await page.screenshot({ path: testInfo.outputPath("new-show-empty.png") });
});
