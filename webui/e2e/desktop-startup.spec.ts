// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { expect, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

/** Desktop HTTP requests bypass Vite and complete discovery, draft saves, and ranged reads. */
test("desktop startup can access a backend on another origin", async ({
  page,
  request,
  backendSlot,
}, testInfo) => {
  const backendUrl = `http://localhost:${backendSlot.backendPort}`;
  await page.addInitScript((port) => {
    window.localStorage.setItem(
      "nightfall.e2eAutoOpenStartupShowfile",
      "false",
    );
    const desktop = window as Window & {
      __TAURI_INTERNALS__?: unknown;
      __TAURI_EVENT_PLUGIN_INTERNALS__?: unknown;
      __NIGHTFALL_BACKEND_PORT__?: number;
    };
    desktop.__NIGHTFALL_BACKEND_PORT__ = port;
    desktop.__TAURI_INTERNALS__ = {
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main" },
      },
      /** Supplies the callback handle required by native menu registration. */
      transformCallback() {
        return 1;
      },
      /** Acknowledges native event listeners while HTTP and WebSocket use the real backend. */
      async invoke(command: string) {
        if (command === "plugin:event|listen") return 1;
        if (command === "plugin:event|unlisten") return;
        if (command === "engine_start_status") return { phase: "started" };
        throw new Error(`Unexpected native command: ${command}`);
      },
    };
    desktop.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      /** Releases mock native subscriptions when the test page disposes its shell. */
      unregisterListener() {},
    };
  }, backendSlot.backendPort);

  const discovery = page.waitForResponse(`${backendUrl}/api/showfiles`);
  await page.goto("/?e2e=1");
  expect((await discovery).status()).toBe(200);
  const picker = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(picker).toBeVisible();
  await expect(picker.getByText("Loading showfiles...")).toBeHidden();
  await expect(picker.getByRole("button", { name: "Retry" })).toHaveCount(0);
  await page.screenshot({
    path: testInfo.outputPath("desktop-showfile-picker.png"),
  });
  await waitForDockviewApp(page, { createIfMissing: true });
  await expect(page.getByTestId("startup-splash")).toBeHidden();

  const results = await page.evaluate(async (baseUrl) => {
    const draft = await fetch(`${baseUrl}/api/showfiles/default/draft`);
    const draftBody = await draft.json();
    // The snapshot is decoded from gzip and always returned whole, so ranged
    // reads target a plain file that every saved showfile carries.
    const resource = await fetch(
      `${baseUrl}/api/showfiles/current/showfile-manifest.json`,
      {
        headers: { Range: "bytes=0-31" },
      },
    );
    const missing = await fetch(
      `${baseUrl}/api/showfiles/current/missing-resource`,
    );
    return {
      draftStatus: draft.status,
      hasDraftMetadata: "draft" in draftBody,
      resourceStatus: resource.status,
      contentRange: resource.headers.get("Content-Range"),
      resourceLength: (await resource.arrayBuffer()).byteLength,
      missingStatus: missing.status,
    };
  }, backendUrl);
  expect(results).toEqual({
    draftStatus: 200,
    hasDraftMetadata: true,
    resourceStatus: 206,
    contentRange: expect.stringMatching(/^bytes 0-31\/\d+$/),
    resourceLength: 32,
    missingStatus: 404,
  });

  for (const origin of [
    "http://localhost:3031",
    "tauri://localhost",
    "http://tauri.localhost",
  ]) {
    const response = await request.get(`${backendUrl}/api/showfiles`, {
      headers: { Origin: origin },
    });
    expect(response.status()).toBe(200);
    expect(response.headers()["access-control-allow-origin"]).toBe(origin);
  }
  await page.screenshot({
    path: testInfo.outputPath("desktop-startup-complete.png"),
  });
});

/**
 * A desktop window launched with its own engine refuses another engine on the port. The test
 * backend has no desktop identity, so the window must keep waiting instead of showing its shows.
 */
test("desktop window refuses an engine its app did not start", async ({
  page,
  backendSlot,
}, testInfo) => {
  await page.addInitScript((port) => {
    Object.assign(window, {
      __NIGHTFALL_BACKEND_PORT__: port,
      __NIGHTFALL_ENGINE_ID__: "another-app",
      __TAURI_INTERNALS__: {
        metadata: {
          currentWindow: { label: "main" },
          currentWebview: { label: "main" },
        },
        /** Supplies the callback handle required by native menu registration. */
        transformCallback: () => 1,
        /** Reports a started engine and acknowledges every other native call. */
        invoke: async (command: string) =>
          command === "engine_start_status" ? { phase: "started" } : 1,
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: {
        /** Releases mock native subscriptions when the test page closes. */
        unregisterListener() {},
      },
    });
  }, backendSlot.backendPort);

  // The second socket is a retry, so the first one was refused.
  const sockets: string[] = [];
  page.on("websocket", (socket) => {
    if (socket.url().endsWith(`:${backendSlot.backendPort}/ws`)) {
      sockets.push(socket.url());
    }
  });
  await page.goto("/?e2e=1");
  await expect.poll(() => sockets.length).toBeGreaterThan(1);

  await expect(page.getByTestId("startup-splash")).toBeVisible();
  await expect(page.getByRole("dialog", { name: "Open Showfile" })).toHaveCount(
    0,
  );
  await page.screenshot({
    path: testInfo.outputPath("desktop-foreign-engine.png"),
  });
});

/**
 * When another program holds the port, the window opens to its splash and explains why, without
 * reaching the other program. A failed retry keeps the dialog, another Nightfall quits only after a
 * confirmation and can refuse, Quit reaches the shell, and startup continues in the same window once
 * the engine starts.
 */
test("desktop window explains a taken port and continues once it is free", async ({
  page,
  backendSlot,
}, testInfo) => {
  const taken = {
    phase: "portUnavailable",
    port: backendSlot.backendPort,
    inUse: true,
    details: "another program is already using the port",
    byNightfall: true,
    quitError: null,
  };
  await page.addInitScript(
    ({ port, status }) => {
      window.localStorage.setItem(
        "nightfall.e2eAutoOpenStartupShowfile",
        "false",
      );
      const callbacks = new Map<number, (event: unknown) => void>();
      const listeners: { event: string; handler: number }[] = [];
      const calls: string[] = [];
      let current: unknown = status;
      let nextId = 1;
      Object.assign(window, {
        __NIGHTFALL_BACKEND_PORT__: port,
        shellCalls: calls,
        /** Moves the stand-in shell to `next` and tells the page, as the real one does. */
        emitEngineStart(next: unknown) {
          current = next;
          for (const { event, handler } of listeners) {
            if (event !== "nightfall:engine-start") continue;
            callbacks.get(handler)?.({ event, id: handler, payload: next });
          }
        },
        __TAURI_INTERNALS__: {
          metadata: {
            currentWindow: { label: "main" },
            currentWebview: { label: "main" },
          },
          /** Registers the page callback a native event subscription delivers to. */
          transformCallback(callback: (event: unknown) => void) {
            const id = nextId++;
            callbacks.set(id, callback);
            return id;
          },
          /** Answers the start status and records what the dialog asks of the shell. */
          async invoke(command: string, args: Record<string, any>) {
            if (command === "plugin:event|listen") {
              listeners.push({ event: args.event, handler: args.handler });
              return nextId++;
            }
            if (command === "engine_start_status") return current;
            if (command === "retry_engine_start") calls.push("retry");
            if (command === "quit_other_engine") calls.push("quit-other");
            if (command === "perform_menu_action") calls.push(args.actionId);
          },
        },
        __TAURI_EVENT_PLUGIN_INTERNALS__: {
          /** Releases mock native subscriptions when the test page closes. */
          unregisterListener() {},
        },
      });
    },
    { port: backendSlot.backendPort, status: taken },
  );
  /** Sends one start status to the page through the stand-in shell. */
  const emit = (status: unknown) =>
    page.evaluate((next) => (window as any).emitEngineStart(next), status);
  /** Returns what the page asked of the stand-in shell so far. */
  const shellCalls = () => page.evaluate(() => (window as any).shellCalls);
  const backendTraffic: string[] = [];
  const isBackend = (url: string) =>
    new URL(url).port === String(backendSlot.backendPort);
  page.on("websocket", (socket) => {
    if (isBackend(socket.url())) backendTraffic.push(socket.url());
  });
  page.on("request", (request) => {
    if (isBackend(request.url())) backendTraffic.push(request.url());
  });

  await page.goto("/?e2e=1");
  const dialog = page.getByRole("dialog", {
    name: `Port ${backendSlot.backendPort} is already in use`,
  });
  await expect(dialog).toBeVisible();
  await expect(page.getByTestId("startup-splash")).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("port-taken.png") });

  await dialog.getByRole("button", { name: "Try Again" }).click();
  await expect.poll(shellCalls).toEqual(["retry"]);
  await emit({ phase: "checking" });
  await expect(
    dialog.getByRole("button", { name: "Trying Again…" }),
  ).toBeDisabled();
  await page.screenshot({ path: testInfo.outputPath("port-retrying.png") });
  await emit(taken);
  await expect(dialog.getByRole("button", { name: "Try Again" })).toBeEnabled();

  const quitOther = dialog.getByRole("button", { name: "Quit Other Copy" });
  const confirmation = page.getByRole("dialog", {
    name: "Quit the other copy?",
  });
  await quitOther.click();
  await expect(dialog).toHaveCount(0);
  await page.screenshot({ path: testInfo.outputPath("quit-confirm.png") });
  await confirmation.getByRole("button", { name: "Cancel" }).click();
  await expect(confirmation).toHaveCount(0);
  await expect.poll(shellCalls).toEqual(["retry"]);
  await quitOther.click();
  await confirmation.getByRole("button", { name: "Quit Other Copy" }).click();
  await expect.poll(shellCalls).toEqual(["retry", "quit-other"]);
  await emit({ phase: "quittingOther" });
  await expect(
    dialog.getByRole("button", { name: "Quitting Other Copy…" }),
  ).toBeDisabled();
  await expect(dialog).toBeFocused();
  await emit({ ...taken, quitError: "Its draft can't be saved." });
  await expect(dialog.getByRole("alert")).toContainText(
    "The other copy didn't quit. Its draft can't be saved.",
  );
  await page.screenshot({ path: testInfo.outputPath("quit-refused.png") });

  await emit({ ...taken, byNightfall: false });
  await expect(dialog).toContainText("Another program is using it");
  await expect(quitOther).toHaveCount(0);

  await dialog.getByRole("button", { name: "Quit" }).click();
  await expect.poll(shellCalls).toEqual(["retry", "quit-other", "app.quit"]);
  expect(backendTraffic).toEqual([]);

  await emit({ phase: "started" });
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByRole("dialog", { name: "Open Showfile" }),
  ).toBeVisible();
});
