// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { API_BASE } from "../lib/api-path";
import { expect, type Page, test } from "./playwright-fixtures";
import { routeShowfileDiscovery, waitForDockviewApp } from "./showfile-startup";

type MockCommandResult =
  | { type: "Succeeded"; data: unknown }
  | {
      type: "Failed";
      data: { code: string; message: string; details: null };
    };

const defaultDraftFixture = {
  showfile_name: "default",
  modified_ms: 1_700_000_100_000,
  saved_modified_ms: 1_700_000_000_000,
  validation_status: "unchecked" as const,
};

const tourDraftFixture = {
  showfile_name: "tour",
  modified_ms: 1_700_000_100_000,
  saved_modified_ms: 1_700_000_000_000,
  validation_status: "unchecked" as const,
};

/**
 * Captures WebSocket worker sends so menu actions can be asserted without mutating backend state.
 */
async function captureWorkerSends(
  page: Page,
  options: {
    commandResults?: Record<string, MockCommandResult>;
    deferredCommands?: string[];
  } = {},
) {
  await page.addInitScript((options) => {
    const globalWindow = window as Window & {
      __nightfallWorkerSends?: unknown[];
    };
    globalWindow.__nightfallWorkerSends = [];
    const commandResults = options.commandResults ?? {};
    const deferredCommands = new Set(options.deferredCommands ?? []);
    const postWorkerMessage = (worker: Worker, message: unknown) => {
      worker.onmessage?.(
        new MessageEvent("message", {
          data: {
            type: "message",
            data: message,
            postedAtMs: performance.timeOrigin + performance.now(),
          },
        }),
      );
    };
    const swappedShowfileName = (command?: {
      type?: string;
      data?: unknown;
    }) => {
      switch (command?.type) {
        case "NewNamedShowfile":
          return command.data &&
            typeof command.data === "object" &&
            "name" in command.data
            ? String(command.data.name)
            : "default";
        case "OpenLibraryShow":
          return (command.data as { id: string }).id.slice(3);
        case "NewShowfile":
        case "LoadShowfile":
          return "default";
        default:
          return null;
      }
    };
    const originalPostMessage = Worker.prototype.postMessage;
    Worker.prototype.postMessage = function (
      this: Worker,
      message: unknown,
      transfer?: StructuredSerializeOptions | Transferable[],
    ) {
      const envelope = message as {
        type?: string;
        data?: {
          command_id?: unknown;
          correlation_id?: unknown;
          module?: string;
          command?: { type?: string; data?: unknown };
        };
      };
      if (envelope?.type === "submit") {
        globalWindow.__nightfallWorkerSends?.push(envelope.data);
        const blockedCommands: Record<string, Set<string>> = {
          ShowfileCommand: new Set([
            "DiscardDraftShowfile",
            // Only simulate seeded picker rows. Let the real backend load the startup show.
            ...((
              envelope.data?.command?.data as { id?: string }
            )?.id?.startsWith("id-")
              ? ["OpenLibraryShow"]
              : []),
            "LoadShowfile",
            "NewNamedShowfile",
            "NewShowfile",
          ]),
          EngineCommand: new Set(["Eval"]),
        };
        if (
          envelope.data &&
          blockedCommands[envelope.data.module ?? ""]?.has(
            envelope.data.command?.type ?? "",
          )
        ) {
          if (deferredCommands.has(envelope.data.command?.type ?? "")) {
            return;
          }

          const correlationId =
            envelope.data.command_id ?? envelope.data.correlation_id;
          if (correlationId !== undefined && correlationId !== null) {
            const commandType = envelope.data.command?.type ?? "";
            const result = commandResults[commandType] ?? {
              type: "Succeeded",
              data: {},
            };
            window.setTimeout(() => {
              postWorkerMessage(this, {
                type: "CommandResult",
                data: {
                  command_id: correlationId,
                  outcome: result,
                },
              });
              const showfileName = swappedShowfileName(envelope.data?.command);
              if (result.type === "Succeeded" && showfileName) {
                postWorkerMessage(this, {
                  type: "UiNotification",
                  data: {
                    type: "CurrentShowfileChanged",
                    data: {
                      name: showfileName,
                      id: `id-${showfileName}`,
                      change_id: crypto.randomUUID(),
                    },
                  },
                });
                postWorkerMessage(this, {
                  type: "AppState",
                  data: "Ready",
                });
                postWorkerMessage(this, {
                  type: "ResyncComplete",
                });
              }
              if (
                result.type === "Succeeded" &&
                commandType === "Eval" &&
                envelope.data?.command?.data === "load tour"
              ) {
                postWorkerMessage(this, {
                  type: "UiNotification",
                  data: {
                    type: "CurrentShowfileChanged",
                    data: {
                      name: "tour",
                      id: "id-tour",
                      change_id: crypto.randomUUID(),
                    },
                  },
                });
                postWorkerMessage(this, {
                  type: "AppState",
                  data: "Ready",
                });
                postWorkerMessage(this, {
                  type: "ResyncComplete",
                });
              }
              if (
                result.type === "Succeeded" &&
                commandType === "Eval" &&
                envelope.data?.command?.data === "new show"
              ) {
                postWorkerMessage(this, {
                  type: "UiNotification",
                  data: {
                    type: "CurrentShowfileChanged",
                    data: {
                      name: "command-new",
                      id: "id-command-new",
                      change_id: crypto.randomUUID(),
                    },
                  },
                });
                postWorkerMessage(this, {
                  type: "AppState",
                  data: "Ready",
                });
                postWorkerMessage(this, {
                  type: "ResyncComplete",
                });
              }
            }, 0);
          }
          return;
        }
      }

      return originalPostMessage.call(this, message, transfer as never);
    } as Worker["postMessage"];
  }, options);
}

/** Answers the next app show-name prompt with the provided value. */
async function answerShowNamePrompt(page: Page, name: string): Promise<void> {
  const dialog = page.getByRole("dialog", { name: "New Showfile" });
  await expect(dialog).toBeVisible();
  await dialog.getByLabel("Show name").fill(name);
  await dialog.getByRole("button", { name: "Create Show" }).click();
}

/** Disables the global E2E startup auto-open storage state for picker tests. */
async function disableE2eStartupAutoOpen(page: Page): Promise<void> {
  await page.addInitScript(() => {
    window.localStorage.setItem("nightfall.currentShowfileId", "id-default");
    window.localStorage.setItem(
      "nightfall.e2eAutoOpenStartupShowfile",
      "false",
    );
  });
}

/** Connects to the owned backend session without auto-loading a saved seed file. */
async function openShowfileTestApp(page: Page): Promise<void> {
  const startupErrors: string[] = [];
  /** Records failed startup loads instead of accepting the recovered shell as success. */
  const captureStartupError = (error: Error) =>
    startupErrors.push(error.message);
  page.on("pageerror", captureStartupError);
  await disableE2eStartupAutoOpen(page);
  await page.goto("/?e2e=1");
  await waitForDockviewApp(page);
  page.off("pageerror", captureStartupError);
  expect(startupErrors).toEqual([]);
}

/** Verifies showfile menu grouping and import controls in the connected test session. */
test("shows grouped showfile actions in the status bar menu", async ({
  page,
}) => {
  await openShowfileTestApp(page);

  const menuButton = page.locator("button[title='Menu']");
  await expect(menuButton).toBeVisible();

  await menuButton.click();
  await expect(
    page.getByRole("button", { name: "New Showfile" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Open Showfile" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Import Showfile" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Save Showfile" }),
  ).toBeVisible();
  await expect(page.locator("hr")).toHaveCount(2);
  await page.screenshot({ path: test.info().outputPath("showfile-menu.png") });

  await page.getByRole("button", { name: "Import Showfile" }).click();
  const dialog = page.getByRole("dialog", { name: "Import Showfile" });
  await expect(dialog).toBeVisible();
  const showfilePathDropZone = dialog.getByLabel("Showfile Path");
  await expect(showfilePathDropZone).toBeVisible();
  await expect(showfilePathDropZone).toContainText(
    "Drop a .nightfall-show folder here or click to browse",
  );
  const fileChooserPromise = page.waitForEvent("filechooser");
  await showfilePathDropZone.click();
  const fileChooser = await fileChooserPromise;
  expect(fileChooser.isMultiple()).toBe(false);
  // Select the compressed snapshot even when folder enumeration puts other files first.
  await dialog.locator('input[type="file"]').evaluate((input) => {
    const transfer = new DataTransfer();
    for (const name of [
      "manifest.json",
      "asset.bin",
      "showfile.json",
      "showfile.json.gz",
    ]) {
      const file = new File(["test"], name);
      Object.defineProperty(file, "webkitRelativePath", {
        value: `Tour.nightfall-show/${name}`,
      });
      transfer.items.add(file);
    }
    (input as HTMLInputElement).files = transfer.files;
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await expect(showfilePathDropZone).toContainText(
    "Tour.nightfall-show/showfile.json.gz",
  );
  await expect(dialog.getByLabel("Timelines import policy")).toHaveValue(
    "Skip",
  );
  await expect(dialog.getByLabel("Cues import policy")).toHaveValue("Merge");
  await expect(dialog.getByLabel("FX Modules import policy")).toHaveValue(
    "Overwrite",
  );
  await expect(
    dialog.getByLabel("FX Modules import policy").locator("option"),
  ).toHaveText(["Skip", "Overwrite"]);
  await expect(
    dialog.getByLabel("Cues import policy").locator("option"),
  ).toHaveText(["Skip", "Merge", "Replace", "Overwrite"]);

  await dialog.getByLabel("Bulk import policy").selectOption("Replace");
  await dialog
    .getByRole("button", { name: "Apply to all applicable rows" })
    .click();
  await expect(dialog.getByLabel("Fixtures / Patch import policy")).toHaveValue(
    "Replace",
  );
  await expect(dialog.getByLabel("Cues import policy")).toHaveValue("Replace");
  await expect(dialog.getByLabel("Settings import policy")).toHaveValue("Skip");
  await expect(dialog.getByLabel("DMX Routes import policy")).toHaveValue(
    "Merge",
  );
  await expect(dialog.getByLabel("FX Modules import policy")).toHaveValue(
    "Overwrite",
  );

  await dialog.getByLabel("Bulk import policy").selectOption("Overwrite");
  await dialog
    .getByRole("button", { name: "Apply to all applicable rows" })
    .click();
  await expect(dialog.getByLabel("Settings import policy")).toHaveValue(
    "Overwrite",
  );
  await expect(dialog.getByLabel("DMX Routes import policy")).toHaveValue(
    "Overwrite",
  );
  await expect(dialog.getByLabel("FX Modules import policy")).toHaveValue(
    "Overwrite",
  );

  await dialog.screenshot({
    path: test.info().outputPath("showfile-import.png"),
  });
  await dialog
    .getByRole("button", { name: "Close import showfile dialog" })
    .click();
  await expect(dialog).toBeHidden();
});

/** Verifies disabling draft recovery still waits for a startup showfile selection. */
test("skips draft recovery and prompts for a startup showfile", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-default",
              name: "default",
              path: "/tmp/default.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "default",
                name: "default.nightfall-show",
                path: "/tmp/default.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    defaultDraftFixture,
  );

  await page.goto("/?e2e=1&startup:bypassBackendReadiness=1");

  await expect(page.getByTestId("startup-splash")).toHaveCount(0);
  await expect(
    page.getByRole("dialog", {
      name: "Resume your work on default?",
    }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("dialog", { name: "Open Showfile" }),
  ).toBeVisible();
  await expect(page.locator("button[title='Menu']")).toHaveCount(0);
});

/** Verifies startup prompts for a newer draft without loading it before acceptance. */
test("prompts to load a newer startup draft", async ({ page }) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-default",
              name: "default",
              path: "/tmp/default.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "default",
                name: "default.nightfall-show",
                path: "/tmp/default.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    defaultDraftFixture,
  );

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  const dialog = page.getByRole("dialog", {
    name: "Resume your work on default?",
  });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Close" })).toHaveCount(0);
  const timestamps = await page.evaluate(
    /** Format fixture timestamps using the browser's locale and time zone. */
    () => {
      const format = new Intl.DateTimeFormat(undefined, {
        dateStyle: "medium",
        timeStyle: "short",
      });
      return {
        draft: format.format(new Date(1_700_000_100_000)),
        saved: format.format(new Date(1_700_000_000_000)),
      };
    },
  );
  const draftLabel = dialog.locator("dt").filter({ hasText: /^Draft$/ });
  const savedLabel = dialog
    .locator("dt")
    .filter({ hasText: /^Saved version$/ });
  await expect(draftLabel).toBeVisible();
  await expect(draftLabel.locator("+ dd")).toHaveText(timestamps.draft);
  await expect(savedLabel).toBeVisible();
  await expect(savedLabel.locator("+ dd")).toHaveText(timestamps.saved);
  await page.screenshot({
    path: test.info().outputPath("shared-startup-recovery.png"),
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(
    dialog.getByRole("button", { name: "Load Draft" }),
  ).toBeInViewport();
  await page.screenshot({
    path: test.info().outputPath("shared-startup-recovery-narrow.png"),
  });

  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  const draftLoadCount = async () =>
    page.evaluate(() => {
      const sends =
        (window as Window & { __nightfallWorkerSends?: any[] })
          .__nightfallWorkerSends ?? [];
      return sends.filter(
        (send) =>
          send?.module === "ShowfileCommand" &&
          send?.command?.type === "OpenLibraryShow" &&
          send?.command?.data?.draft &&
          send?.command?.data?.id === "id-default",
      ).length;
    });
  expect(await draftLoadCount()).toBe(0);

  await expect(
    dialog.getByRole("button", { name: "Load Draft" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
  await expect.poll(draftLoadCount).toBe(1);
  // At phone width the app menu lives in the compact header's logo menu.
  await expect(page.locator("button[title='Main menu']")).toBeVisible();
});

/** Verifies accepting a draft sends one load command and waits for it. */
test("load draft sends one startup draft load", async ({ page }) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page, {
    deferredCommands: ["OpenLibraryShow"],
  });
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-default",
              name: "default",
              path: "/tmp/default.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "default",
                name: "default.nightfall-show",
                path: "/tmp/default.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    defaultDraftFixture,
  );

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  const dialog = page.getByRole("dialog", {
    name: "Resume your work on default?",
  });
  await expect(dialog).toBeVisible();
  const draftLoadCount = async () =>
    page.evaluate(() => {
      const sends =
        (window as Window & { __nightfallWorkerSends?: any[] })
          .__nightfallWorkerSends ?? [];
      return sends.filter(
        (send) =>
          send?.module === "ShowfileCommand" &&
          send?.command?.type === "OpenLibraryShow" &&
          send?.command?.data?.draft &&
          send?.command?.data?.id === "id-default",
      ).length;
    });
  expect(await draftLoadCount()).toBe(0);

  await dialog.getByRole("button", { name: "Load Draft" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId("startup-splash")).toBeVisible();
  await expect.poll(draftLoadCount).toBe(1);
});

/** Verifies startup recovery can hand off to the normal showfile picker. */
test("opens another showfile from the startup draft prompt", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-default",
              name: "default",
              path: "/tmp/default.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "default",
                name: "default.nightfall-show",
                path: "/tmp/default.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
            {
              id: "id-tour",
              name: "tour",
              path: "/tmp/tour.nightfall-show",
              modified_ms: 1_700_000_050_000,
              revisions: [],
            },
          ],
        }),
      });
    },
    defaultDraftFixture,
  );

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  const recoveryDialog = page.getByRole("dialog", {
    name: "Resume your work on default?",
  });
  await expect(recoveryDialog).toBeVisible();

  await recoveryDialog
    .getByRole("button", { name: "Manage showfiles" })
    .click();
  await expect(recoveryDialog).toBeHidden();

  const pickerDialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(pickerDialog).toBeVisible();
  await expect(page.locator("button[title='Menu']")).toHaveCount(0);
  await pickerDialog
    .getByRole("button", { name: "Show revisions for tour" })
    .click();
  await pickerDialog
    .getByRole("button", { name: "Open saved showfile tour" })
    .click();
  await expect(pickerDialog).toBeHidden();
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends =
          (window as Window & { __nightfallWorkerSends?: any[] })
            .__nightfallWorkerSends ?? [];
        return sends.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "OpenLibraryShow" &&
            !send?.command?.data?.draft &&
            send?.command?.data?.id === "id-tour",
        );
      }),
    )
    .toBe(true);
  await expect(page.getByTestId("status-showfile-name")).toContainText("tour");
});

/** Verifies the startup draft prompt can reach a new show through Manage showfiles before revealing the app. */
test("creates a new show from the startup draft prompt", async ({
  page,
}, testInfo) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-default",
              name: "default",
              path: "/tmp/default.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "default",
                name: "default.nightfall-show",
                path: "/tmp/default.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    defaultDraftFixture,
  );

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  const recoveryDialog = page.getByRole("dialog", {
    name: "Resume your work on default?",
  });
  await expect(recoveryDialog).toBeVisible();

  const recoveryAction = recoveryDialog.getByRole("button", {
    name: "Load Draft",
  });
  await expect(recoveryAction).toHaveCSS("height", "28px");
  await recoveryDialog.screenshot({
    path: testInfo.outputPath("recovery-dialog.png"),
  });
  await recoveryDialog
    .getByRole("button", { name: "Manage showfiles" })
    .click();
  await page
    .getByRole("dialog", { name: "Open Showfile" })
    .getByRole("button", { name: "New showfile" })
    .click();
  const nameDialog = page.getByRole("dialog", {
    name: "New Showfile",
    exact: true,
  });
  await expect(nameDialog).toBeVisible();
  for (const control of [
    nameDialog.getByRole("textbox", { name: "Show name" }),
    nameDialog.getByRole("button", { name: "Cancel", exact: true }),
    nameDialog.getByRole("button", { name: "Create Show" }),
    nameDialog.getByRole("button", { name: "Close new showfile dialog" }),
  ]) {
    await expect(control).toHaveCSS("height", "28px");
  }
  await nameDialog.screenshot({
    path: testInfo.outputPath("new-showfile-dialog.png"),
  });
  await nameDialog
    .getByRole("textbox", { name: "Show name" })
    .fill("recovered-new");
  await nameDialog.getByRole("button", { name: "Create Show" }).click();
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends =
          (window as Window & { __nightfallWorkerSends?: any[] })
            .__nightfallWorkerSends ?? [];
        return sends.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "NewNamedShowfile" &&
            send?.command?.data?.name === "recovered-new",
        );
      }),
    )
    .toBe(true);
});

/**
 * Verifies Enter in the show name field, reached from the startup draft prompt,
 * submits the new show instead of triggering the prompt's Load Draft default.
 */
test("enter in the new show name over the startup draft prompt creates the show", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-default",
              name: "default",
              path: "/tmp/default.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "default",
                name: "default.nightfall-show",
                path: "/tmp/default.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    defaultDraftFixture,
  );

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  const recoveryDialog = page.getByRole("dialog", {
    name: "Resume your work on default?",
  });
  await expect(recoveryDialog).toBeVisible();
  await recoveryDialog
    .getByRole("button", { name: "Manage showfiles" })
    .click();
  await page
    .getByRole("dialog", { name: "Open Showfile" })
    .getByRole("button", { name: "New showfile" })
    .click();
  const nameDialog = page.getByRole("dialog", {
    name: "New Showfile",
    exact: true,
  });
  const nameInput = nameDialog.getByRole("textbox", { name: "Show name" });
  await expect(nameInput).toBeFocused();
  await nameInput.fill("recovered-enter");
  await nameInput.press("Enter");

  /** Counts showfile commands of one type captured from the worker bridge. */
  const deskCommandCount = (type: string) =>
    page.evaluate((type) => {
      const sends =
        (window as Window & { __nightfallWorkerSends?: any[] })
          .__nightfallWorkerSends ?? [];
      return sends.filter(
        (send) =>
          send?.module === "ShowfileCommand" &&
          send?.command?.type === type &&
          (type !== "NewNamedShowfile" ||
            send?.command?.data?.name === "recovered-enter"),
      ).length;
    }, type);
  await expect.poll(() => deskCommandCount("NewNamedShowfile")).toBe(1);
  await expect(nameDialog).toBeHidden();
  expect(await deskCommandCount("OpenLibraryShow")).toBe(0);
  expect(await deskCommandCount("LoadShowfile")).toBe(0);
});

/** Verifies startup stays hidden until a picked showfile finishes loading. */
test("keeps startup shell hidden while another showfile load is pending", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page, {
    deferredCommands: ["OpenLibraryShow"],
  });
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-default",
              name: "default",
              path: "/tmp/default.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "default",
                name: "default.nightfall-show",
                path: "/tmp/default.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
            {
              id: "id-tour",
              name: "tour",
              path: "/tmp/tour.nightfall-show",
              modified_ms: 1_700_000_050_000,
              revisions: [],
            },
          ],
        }),
      });
    },
    defaultDraftFixture,
  );

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  await page
    .getByRole("dialog", {
      name: "Resume your work on default?",
    })
    .getByRole("button", { name: "Manage showfiles" })
    .click();

  const pickerDialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(pickerDialog).toBeVisible();
  await pickerDialog
    .getByRole("button", { name: "Show revisions for tour" })
    .click();
  await pickerDialog
    .getByRole("button", { name: "Open saved showfile tour" })
    .click();

  await expect(pickerDialog).toBeHidden();
  await expect(page.getByTestId("startup-splash")).toBeVisible();
  await expect(page.locator("button[title='Menu']")).toHaveCount(0);
});

/** Verifies initialized startup waits for an explicit saved showfile selection. */
test("prompts for a saved showfile when no startup draft is newer", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({
        showfiles: [
          {
            id: "id-tour",
            name: "tour",
            path: "/tmp/tour.nightfall-show",
            modified_ms: 1_700_000_000_000,
            revisions: [],
          },
        ],
      }),
    });
  });
  await page.addInitScript(() => {
    localStorage.setItem("nightfall.currentShowfileName", "tour");
    localStorage.setItem("nightfall.currentShowfileId", "id-tour");
  });

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );

  await expect(page.getByTestId("startup-splash")).toBeHidden();
  const pickerDialog = page.getByRole("dialog", {
    name: "Resume your work on tour?",
  });
  await expect(pickerDialog).toBeVisible();
  await expect(page.locator("button[title='Menu']")).toHaveCount(0);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends =
          (window as Window & { __nightfallWorkerSends?: any[] })
            .__nightfallWorkerSends ?? [];
        return sends.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "OpenLibraryShow",
        );
      }),
    )
    .toBe(false);

  await expect(
    pickerDialog.getByRole("button", { name: "Load Draft" }),
  ).toBeDisabled();
  await pickerDialog.getByRole("button", { name: "Keep Saved" }).click();
  await expect(pickerDialog).toBeHidden();
  await expect(page.locator("button[title='Menu']")).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends =
          (window as Window & { __nightfallWorkerSends?: any[] })
            .__nightfallWorkerSends ?? [];
        return sends.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "OpenLibraryShow" &&
            !send?.command?.data?.draft &&
            send?.command?.data?.id === "id-tour",
        );
      }),
    )
    .toBe(true);
});

/** Verifies initialized startup can create a new show when no showfiles exist. */
test("creates a new startup show when no showfiles are available", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({ showfiles: [] }),
    });
  });
  await page.addInitScript(() => {
    localStorage.setItem("nightfall.currentShowfileName", "tour");
    localStorage.setItem("nightfall.currentShowfileId", "id-tour");
  });

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );

  await expect(page.getByTestId("startup-splash")).toBeHidden();
  const pickerDialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(pickerDialog).toBeVisible();
  await expect(pickerDialog.getByText("No showfiles found.")).toBeVisible();
  await expect(page.locator("button[title='Menu']")).toHaveCount(0);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends =
          (window as Window & { __nightfallWorkerSends?: any[] })
            .__nightfallWorkerSends ?? [];
        return sends.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            (send?.command?.type === "OpenLibraryShow" ||
              send?.command?.type === "LoadShowfile" ||
              send?.command?.type === "NewNamedShowfile" ||
              send?.command?.type === "NewShowfile"),
        );
      }),
    )
    .toBe(false);

  const prompt = answerShowNamePrompt(page, "startup-new");
  await pickerDialog.getByRole("button", { name: "New showfile" }).click();
  await prompt;
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends =
          (window as Window & { __nightfallWorkerSends?: any[] })
            .__nightfallWorkerSends ?? [];
        return sends.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "NewNamedShowfile" &&
            send?.command?.data?.name === "startup-new",
        );
      }),
    )
    .toBe(true);
});

/** Verifies command-line showfile loads update the remembered startup name. */
test("remembers showfile loaded from the command line", async ({ page }) => {
  await captureWorkerSends(page);
  await openShowfileTestApp(page);
  await expect(page.locator("button[title='Menu']")).toBeVisible();

  const commandLine = page.locator("#header-cmdline");
  await commandLine.fill("load tour");
  await commandLine.press("Enter");

  await expect
    .poll(() =>
      page.evaluate(() =>
        localStorage.getItem("nightfall.currentShowfileName"),
      ),
    )
    .toBe("tour");
  await expect(page.getByTestId("status-showfile-name")).toContainText("tour");
});

/** Verifies connection status chrome does not flash when draft recovery unlocks the shell. */
test("does not show connection overlay immediately after startup draft recovery", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-default",
              name: "default",
              path: "/tmp/default.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "default",
                name: "default.nightfall-show",
                path: "/tmp/default.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    defaultDraftFixture,
  );

  await page.goto(
    "/?startup:draftRecovery=true&startup:bypassBackendReadiness=1",
  );
  const dialog = page.getByRole("dialog", {
    name: "Resume your work on default?",
  });
  await expect(dialog).toBeVisible();

  await dialog.getByRole("button", { name: "Load Draft" }).click();
  await expect(dialog).toBeHidden();
  expect(
    await page.locator('[data-overlay-kind="connection"]').isVisible(),
  ).toBe(false);
});

/** Verifies keeping the saved startup showfile discards the draft and reloads saved data. */
test("keeps saved startup showfile by discarding draft and loading saved copy", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-tour",
              name: "tour",
              path: "/tmp/tour.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "tour",
                name: "tour.nightfall-show",
                path: "/tmp/tour.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    tourDraftFixture,
  );
  await page.addInitScript(() => {
    localStorage.setItem("nightfall.currentShowfileName", "tour");
    localStorage.setItem("nightfall.currentShowfileId", "id-tour");
  });

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  const dialog = page.getByRole("dialog", {
    name: "Resume your work on tour?",
  });
  await expect(dialog).toBeVisible();

  await dialog.getByRole("button", { name: "Keep Saved" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId("startup-splash")).toBeHidden();
  await expect(page.locator("button[title='Menu']")).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends =
          (window as Window & { __nightfallWorkerSends?: any[] })
            .__nightfallWorkerSends ?? [];
        const discardIndex = sends.findIndex(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "DiscardDraftShowfile" &&
            send?.command?.data === "id-tour",
        );
        const loadIndex = sends.findIndex(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "OpenLibraryShow" &&
            !send?.command?.data?.draft &&
            send?.command?.data?.id === "id-tour",
        );
        return discardIndex >= 0 && loadIndex > discardIndex;
      }),
    )
    .toBe(true);
});

/** Shows the backend size-limit reason when a selected gzip snapshot cannot be loaded. */
test("explains the 1 GiB limit when opening an oversized showfile", async ({
  page,
}, testInfo) => {
  const message =
    "Showfile /tmp/oversized.nightfall-show/showfile.json.gz is too large. The maximum uncompressed snapshot size is 1 GiB.";
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page, {
    commandResults: {
      OpenLibraryShow: {
        type: "Failed",
        data: { code: "showfile.world_swap_failed", message, details: null },
      },
    },
  });
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({
        showfiles: [
          {
            id: "id-oversized",
            name: "oversized",
            path: "/tmp/oversized.nightfall-show",
            has_saved_snapshot: true,
            modified_ms: 1_700_000_000_000,
            revisions: [],
          },
        ],
      }),
    });
  });
  await page.goto("/?e2e=1&startup:bypassBackendReadiness=1");
  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  await dialog
    .getByRole("button", { name: "Show revisions for oversized" })
    .click();
  await dialog
    .getByRole("button", { name: "Open saved showfile oversized" })
    .click();
  await expect(dialog.getByRole("document").getByRole("alert")).toHaveText(
    `${message}Retry`,
  );
  await expect(
    dialog.getByRole("button", { name: "Retry", exact: true }),
  ).toBeVisible();
  await dialog.screenshot({
    path: testInfo.outputPath("oversized-showfile-error.png"),
  });
});

/** Verifies saved startup recovery restores the prompt when backend commands fail. */
test("shows an error when keeping the saved startup showfile fails", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page, {
    commandResults: {
      DiscardDraftShowfile: {
        type: "Failed",
        data: {
          code: "showfile.discard_failed",
          message: "failed to discard draft",
          details: null,
        },
      },
    },
  });
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-tour",
              name: "tour",
              path: "/tmp/tour.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "tour",
                name: "tour.nightfall-show",
                path: "/tmp/tour.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    tourDraftFixture,
  );
  await page.addInitScript(() => {
    localStorage.setItem("nightfall.currentShowfileName", "tour");
    localStorage.setItem("nightfall.currentShowfileId", "id-tour");
  });

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  const dialog = page.getByRole("dialog", {
    name: "Resume your work on tour?",
  });
  await expect(dialog).toBeVisible();

  await dialog.getByRole("button", { name: "Keep Saved" }).click();
  await expect(dialog).toBeVisible();
  // The dialog's surface holds its inline alert; the matching error toast floats beside it.
  await expect(dialog.getByRole("document").getByRole("alert")).toContainText(
    "failed to discard draft",
  );
  await expect(page.locator("button[title='Menu']")).toHaveCount(0);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends =
          (window as Window & { __nightfallWorkerSends?: any[] })
            .__nightfallWorkerSends ?? [];
        return sends.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "OpenLibraryShow",
        );
      }),
    )
    .toBe(false);
});

/** Verifies choosing the saved startup showfile returns to the splash while work is pending. */
test("shows startup splash while keeping saved showfile is pending", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page, {
    deferredCommands: ["DiscardDraftShowfile"],
  });
  await routeShowfileDiscovery(
    page,
    async (route) => {
      await route.fulfill({
        contentType: "application/json",
        body: JSON.stringify({
          showfiles: [
            {
              id: "id-tour",
              name: "tour",
              path: "/tmp/tour.nightfall-show",
              modified_ms: 1_700_000_000_000,
              draft: {
                showfile_name: "tour",
                name: "tour.nightfall-show",
                path: "/tmp/tour.nightfall-show/draft",
                modified_ms: 1_700_000_100_000,
                saved_modified_ms: 1_700_000_000_000,
              },
              revisions: [],
            },
          ],
        }),
      });
    },
    tourDraftFixture,
  );
  await page.addInitScript(() => {
    localStorage.setItem("nightfall.currentShowfileName", "tour");
    localStorage.setItem("nightfall.currentShowfileId", "id-tour");
  });

  await page.goto(
    "/?startup:draftRecovery=true&e2e=1&startup:bypassBackendReadiness=1",
  );
  const dialog = page.getByRole("dialog", {
    name: "Resume your work on tour?",
  });
  await expect(dialog).toBeVisible();

  await dialog.getByRole("button", { name: "Keep Saved" }).click();
  await expect(dialog).toBeHidden();
  const splash = page.getByTestId("startup-splash");
  await expect(splash).toBeVisible();
  await expect(splash.getByText(/Loading saved showfile/)).toBeVisible();
});

test("opens a selected available showfile from the status bar menu", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({
        showfiles: [
          {
            id: "id-default",
            name: "default",
            path: "/tmp/default.nightfall-show",
            modified_ms: 1_700_000_000_000,
            revisions: [],
          },
          {
            id: "id-tour",
            name: "tour",
            path: "/tmp/tour.nightfall-show",
            modified_ms: 1_700_000_600_000,
            revisions: [
              {
                name: "tour-20260520-010203.nightfall-show",
                path: "/tmp/tour.nightfall-show/revisions/20260520T010203Z-0a1b2c3d",
                modified_ms: 1_700_000_500_000,
              },
            ],
          },
        ],
      }),
    });
  });
  await page.goto("/?e2e=1&startup:bypassBackendReadiness=1");

  const startupDialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(startupDialog).toBeVisible();
  const prompt = answerShowNamePrompt(page, "startup-picker-new");
  await startupDialog.getByRole("button", { name: "New showfile" }).click();
  await prompt;
  await expect(startupDialog).toBeHidden();
  await expect(page.locator("button[title='Menu']")).toBeVisible();

  await page.locator("button[title='Menu']").click();
  await page.getByRole("button", { name: "Open Showfile" }).click();

  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(dialog).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Show revisions for default" }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Show revisions for tour" }),
  ).toBeVisible();
  await expect(dialog.getByText("Unknown")).toHaveCount(0);

  await dialog.getByRole("button", { name: "Show revisions for tour" }).click();
  await dialog
    .getByRole("button", { name: "Open saved showfile tour" })
    .click();
  await expect(dialog).toBeHidden();
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends = (window as Window & { __nightfallWorkerSends?: any[] })
          .__nightfallWorkerSends;
        return sends?.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "OpenLibraryShow" &&
            !send?.command?.data?.draft &&
            send?.command?.data?.id === "id-tour",
        );
      }),
    )
    .toBe(true);
  await expect(page.getByTestId("status-showfile-name")).toContainText("tour");
});

/** Verifies malformed showfiles remain visible and cannot dispatch load commands. */
test("badges and disables a showfile that failed to parse", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({
        showfiles: [
          {
            id: "id-default",
            name: "default",
            path: "/tmp/default.nightfall-show",
            has_saved_snapshot: true,
            modified_ms: 1_700_000_000_000,
            revisions: [],
          },
          {
            id: "id-broken",
            name: "broken",
            path: "/tmp/broken.nightfall-show",
            has_saved_snapshot: true,
            modified_ms: 1_700_000_100_000,
            load_error:
              "failed to parse showfile /tmp/broken.nightfall-show/showfile.json",
            revisions: [],
          },
        ],
      }),
    });
  });
  await page.goto("/?e2e=1&startup:bypassBackendReadiness=1");

  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  const brokenGroup = dialog.getByRole("button", {
    name: "Show revisions for broken",
  });
  await expect(brokenGroup).toBeVisible();
  const errorBadge = dialog.getByRole("button", {
    name: "Copy showfile error: failed to parse showfile /tmp/broken.nightfall-show/showfile.json",
    exact: true,
  });
  await expect(errorBadge).toBeVisible();
  await expect(errorBadge).not.toHaveAttribute("title");
  await errorBadge.hover();

  const tooltip = page.getByRole("tooltip");
  await expect(tooltip).toContainText(
    "failed to parse showfile /tmp/broken.nightfall-show/showfile.json",
  );
  await expect(tooltip).toHaveCSS("pointer-events", "auto");
  await errorBadge.focus();
  await expect(errorBadge).toBeFocused();
  await errorBadge.press("Enter");
  await expect
    .poll(() => page.evaluate(() => navigator.clipboard.readText()))
    .toBe("failed to parse showfile /tmp/broken.nightfall-show/showfile.json");
  await page.evaluate(() => navigator.clipboard.writeText(""));
  await tooltip
    .getByRole("button", { name: "Copy showfile error", exact: true })
    .click();
  await expect
    .poll(() => page.evaluate(() => navigator.clipboard.readText()))
    .toBe("failed to parse showfile /tmp/broken.nightfall-show/showfile.json");
  await brokenGroup.click();

  const brokenShowfile = dialog.getByRole("button", {
    name: "Open saved showfile broken",
  });
  await expect(brokenShowfile).toBeDisabled();
  await expect(brokenShowfile).not.toHaveAttribute("title");
  await expect(
    dialog.getByRole("button", { name: "Show revisions for default" }),
  ).toBeVisible();
  expect(
    await page.evaluate(() => {
      const sends = (window as Window & { __nightfallWorkerSends?: any[] })
        .__nightfallWorkerSends;
      return sends?.some(
        (send) =>
          send?.module === "ShowfileCommand" &&
          send?.command?.type === "OpenLibraryShow" &&
          !send?.command?.data?.draft &&
          send?.command?.data?.id === "id-broken",
      );
    }),
  ).toBe(false);
});

/** Verifies shared revision rows remain readable in narrow dialogs and dispatch the selected backup. */
test("expands a showfile and opens a backup revision", async ({ page }) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({
        showfiles: [
          {
            id: "id-tour",
            name: "tour",
            path: "/tmp/tour.nightfall-show",
            modified_ms: 1_700_000_600_000,
            revisions: [
              {
                name: "tour-20260520-010203.nightfall-show",
                path: "/tmp/tour.nightfall-show/revisions/20260520T010203Z-0a1b2c3d",
                modified_ms: 1_700_000_500_000,
              },
            ],
          },
        ],
      }),
    });
  });
  await page.goto("/?e2e=1&startup:bypassBackendReadiness=1");

  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(dialog).toBeVisible();
  await dialog.getByText("tour", { exact: true }).click();
  await expect(
    dialog.getByRole("button", { name: "Open saved showfile tour" }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", {
      name: "Load backup tour-20260520-010203.nightfall-show for tour",
    }),
  ).toBeVisible();
  await expect(
    dialog.getByText("tour-20260520-010203.nightfall-show", { exact: true }),
  ).toBeVisible();
  await expect(dialog.getByText("Unknown")).toHaveCount(0);
  await page.screenshot({
    path: test.info().outputPath("shared-showfile-revisions.png"),
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await expect
    .poll(() =>
      dialog
        .getByRole("button", { name: "Hide revisions for tour" })
        .evaluate((row) => row.scrollWidth <= row.clientWidth),
    )
    .toBe(true);

  await page.screenshot({
    path: test.info().outputPath("shared-showfile-revisions-narrow.png"),
  });

  await dialog
    .getByRole("button", {
      name: "Load backup tour-20260520-010203.nightfall-show for tour",
    })
    .click();
  await expect(dialog).toBeHidden();
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends = (window as Window & { __nightfallWorkerSends?: any[] })
          .__nightfallWorkerSends;
        return sends?.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "OpenLibraryShow" &&
            send?.command?.data?.id === "id-tour" &&
            send?.command?.data?.revision ===
              "tour-20260520-010203.nightfall-show",
        );
      }),
    )
    .toBe(true);
});

test("shows a saved revision when its timestamp is unknown", async ({
  page,
}) => {
  await disableE2eStartupAutoOpen(page);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({
        showfiles: [
          {
            id: "id-tour",
            name: "tour",
            path: "/tmp/tour.nightfall-show",
            has_saved_snapshot: true,
            modified_ms: null,
            revisions: [],
          },
        ],
      }),
    });
  });
  await page.goto("/?e2e=1&startup:bypassBackendReadiness=1");

  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Show revisions for tour" }).click();
  await expect(
    dialog.getByRole("button", { name: "Open saved showfile tour" }),
  ).toBeVisible();
  await expect(
    dialog.getByText("tour.nightfall-show", { exact: true }),
  ).toBeVisible();
  await expect(dialog.getByText("Unknown")).toHaveCount(2);
});

/** Verifies the showfile picker badges the group with the latest update. */
test("badges the most recently updated showfile group", async ({ page }) => {
  await disableE2eStartupAutoOpen(page);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({
        showfiles: [
          {
            id: "id-default",
            name: "default",
            path: "/tmp/default.nightfall-show",
            modified_ms: 1_700_000_600_000,
            revisions: [],
          },
          {
            id: "id-tour",
            name: "tour",
            path: "/tmp/tour.nightfall-show",
            modified_ms: 1_700_000_500_000,
            draft: {
              showfile_name: "tour",
              name: "tour.nightfall-show",
              path: "/tmp/tour.nightfall-show/draft",
              modified_ms: 1_700_000_700_000,
              saved_modified_ms: 1_700_000_500_000,
            },
            revisions: [],
          },
        ],
      }),
    });
  });
  await page.goto("/?e2e=1&startup:bypassBackendReadiness=1");

  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByText("Most recent")).toHaveCount(1);
  await expect(
    dialog
      .getByRole("button", { name: "Show revisions for tour" })
      .getByText("Most recent", { exact: true }),
  ).toBeVisible();
  await expect(
    dialog
      .getByRole("button", { name: "Show revisions for default" })
      .getByText("Most recent"),
  ).toHaveCount(0);
});

test("expands a showfile and opens a draft", async ({ page }) => {
  await disableE2eStartupAutoOpen(page);
  await captureWorkerSends(page);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({
        showfiles: [
          {
            id: "id-tour",
            name: "tour",
            path: "/tmp/tour.nightfall-show",
            modified_ms: 1_700_000_600_000,
            draft: {
              showfile_name: "tour",
              name: "tour.nightfall-show",
              path: "/tmp/tour.nightfall-show/draft",
              modified_ms: 1_700_000_700_000,
              saved_modified_ms: 1_700_000_600_000,
            },
            revisions: [],
          },
        ],
      }),
    });
  });
  await page.goto("/?e2e=1&startup:bypassBackendReadiness=1");

  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Show revisions for tour" }).click();
  await expect(
    dialog.getByRole("button", { name: "Load draft for tour" }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Revert to saved showfile tour" }),
  ).toBeVisible();
  await expect(
    dialog.getByText("tour.nightfall-show/draft", { exact: true }),
  ).toBeVisible();
  await expect(
    dialog.getByText("tour.nightfall-show", { exact: true }),
  ).toBeVisible();
  await expect(dialog.getByText("Newer")).toHaveCount(0);

  await dialog.getByRole("button", { name: "Load draft for tour" }).click();
  await expect
    .poll(() =>
      page.evaluate(() => {
        const sends = (window as Window & { __nightfallWorkerSends?: any[] })
          .__nightfallWorkerSends;
        return sends?.some(
          (send) =>
            send?.module === "ShowfileCommand" &&
            send?.command?.type === "OpenLibraryShow" &&
            send?.command?.data?.draft &&
            send?.command?.data?.id === "id-tour",
        );
      }),
    )
    .toBe(true);
});

/** Verifies picker discovery failures independently of startup auto-open selection. */
test("shows empty and error states for available showfiles", async ({
  page,
}) => {
  await openShowfileTestApp(page);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({
      contentType: "application/json",
      body: JSON.stringify({ showfiles: [] }),
    });
  });

  await page.locator("button[title='Menu']").click();
  await page.getByRole("button", { name: "Open Showfile" }).click();
  const dialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(dialog.getByText("No showfiles found.")).toBeVisible();
  await dialog.screenshot({
    path: test.info().outputPath("showfile-picker-empty.png"),
  });

  await page.unroute(`**${API_BASE}/showfiles`);
  await routeShowfileDiscovery(page, async (route) => {
    await route.fulfill({ status: 500, body: "broken" });
  });
  await dialog
    .getByRole("button", { name: "Close open showfile dialog" })
    .click();
  await page.locator("button[title='Menu']").click();
  await page.getByRole("button", { name: "Open Showfile" }).click();
  await expect(dialog.getByText("Could not load showfiles.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Retry" })).toBeVisible();
  await dialog.screenshot({
    path: test.info().outputPath("showfile-picker-error.png"),
  });
});
