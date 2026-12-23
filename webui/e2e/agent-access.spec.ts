// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { expect, type Page, test } from "./playwright-fixtures";
import { waitForDockviewApp } from "./showfile-startup";

/** Opens a new show and the transport panel through the public navigation flow. */
async function openTransports(page: Page): Promise<void> {
  await page.setViewportSize({ width: 2200, height: 1000 });
  await page.addInitScript(() => {
    if (window.sessionStorage.getItem("e2e-storage-cleared")) return;
    window.sessionStorage.setItem("e2e-storage-cleared", "true");
    window.localStorage.clear();
  });
  await page.goto("/?startup:draftRecovery=false&e2e=1");
  const openDialog = page.getByRole("dialog", { name: "Open Showfile" });
  await expect(openDialog).toBeVisible();
  await openDialog.getByRole("button", { name: "New showfile" }).click();
  const newDialog = page.getByRole("dialog", { name: "New Showfile" });
  await newDialog.getByLabel("Show name").fill(`agent-access-${Date.now()}`);
  await newDialog.getByRole("button", { name: "Create Show" }).click();
  await expect(newDialog).not.toBeVisible({ timeout: 10_000 });
  await waitForDockviewApp(page);
  await page.getByRole("button", { name: "Open command palette" }).click();
  await page
    .getByPlaceholder("Type a command or search...")
    .fill("Open I/O Transports");
  await page.keyboard.press("Enter");
}

/** One JSON-RPC exchange with the agent endpoint: the HTTP status and the parsed reply. */
interface McpReply {
  status: number;
  body: { result?: Record<string, unknown> } | string;
  session?: string;
}

/** Posts one JSON-RPC message to the agent endpoint with a bearer token. */
async function mcpPost(
  page: Page,
  url: string,
  token: string,
  message: Record<string, unknown>,
  session?: string,
): Promise<McpReply> {
  const response = await page.request.post(url, {
    headers: {
      Authorization: `Bearer ${token}`,
      Accept: "application/json, text/event-stream",
      "Content-Type": "application/json",
      ...(session ? { "Mcp-Session-Id": session } : {}),
    },
    data: message,
  });
  const text = await response.text();
  let body: McpReply["body"] = text;
  const events = text
    .split("\n")
    .filter((line) => line.startsWith("data:") && line.trim().length > 5)
    .map((line) => line.slice(5).trim());
  for (const candidate of events.length > 0 ? events : [text]) {
    try {
      const parsed = JSON.parse(candidate);
      if ("result" in parsed || "error" in parsed) {
        body = parsed;
      }
    } catch {
      // Refusals and SSE priming events are not JSON-RPC replies.
    }
  }
  return {
    status: response.status(),
    body,
    session: response.headers()["mcp-session-id"] ?? session,
  };
}

/** Opens an MCP session and calls one tool, returning the tool's text output. */
async function callTool(
  page: Page,
  url: string,
  token: string,
  name: string,
  args: Record<string, unknown>,
): Promise<string> {
  const init = await mcpPost(page, url, token, {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "e2e", version: "1" },
    },
  });
  expect(init.status).toBe(200);
  await mcpPost(
    page,
    url,
    token,
    { jsonrpc: "2.0", method: "notifications/initialized" },
    init.session,
  );
  const reply = await mcpPost(
    page,
    url,
    token,
    {
      jsonrpc: "2.0",
      id: 2,
      method: "tools/call",
      params: { name, arguments: args },
    },
    init.session,
  );
  const result = (reply.body as { result?: { content: { text: string }[] } })
    .result;
  if (!result) {
    throw new Error(
      `${name} failed (${reply.status}): ${JSON.stringify(reply.body)}`,
    );
  }
  return result.content.map((entry) => entry.text).join("");
}

/**
 * Verifies an operator can let agents in with tokens, that an agent whose token allows
 * changes drives the desk over MCP while a read-only one can only look, and that revoking a
 * token turns its agent away.
 */
test("AI agent tokens let agents drive the desk until revoked", async ({
  page,
  backendSlot,
}, testInfo) => {
  await openTransports(page);
  const section = page.getByRole("region", { name: "AI agents", exact: true });
  const toggle = section.getByRole("switch", { name: "Allow AI agents" });
  await expect(toggle).not.toBeChecked();
  await toggle.setChecked(true);
  await expect(toggle).toBeChecked();

  const dialog = page.getByRole("dialog", { name: "New agent token" });
  /** Creates a token through the dialog and returns the secret it shows once. */
  const createToken = async (name: string, allowChanges: boolean) => {
    await section.getByRole("button", { name: "New token…" }).click();
    const slug = name.toLowerCase().replaceAll(" ", "-");
    await dialog.getByLabel("Token name").fill(name);
    const allow = dialog.getByRole("checkbox", { name: "Allow changes" });
    await expect(allow).toBeChecked();
    await allow.setChecked(allowChanges);
    await dialog.screenshot({
      animations: "disabled",
      path: testInfo.outputPath(`agent-token-dialog-${slug}.png`),
    });
    await dialog.getByRole("button", { name: "Create token" }).click();
    const shown = dialog.getByRole("textbox", { name: "New token" });
    await expect(shown).toHaveValue(/^nf_/);
    const secret = await shown.inputValue();
    await dialog.screenshot({
      animations: "disabled",
      path: testInfo.outputPath(`agent-token-created-${slug}.png`),
    });
    await dialog.getByRole("button", { name: "Done" }).click();
    await expect(dialog).not.toBeVisible();
    return secret;
  };
  const token = await createToken("Claude on this computer", true);
  const readOnlyToken = await createToken("Show monitor", false);

  const tokens = section.getByRole("list", { name: "Agent tokens" });
  await expect(
    tokens.getByRole("listitem").filter({ hasText: "Claude on this computer" }),
  ).toContainText("Can change the show");
  await expect(
    tokens.getByRole("listitem").filter({ hasText: "Show monitor" }),
  ).toContainText("Read only");
  await section.screenshot({
    animations: "disabled",
    path: testInfo.outputPath("agent-access-settings.png"),
  });

  const savedText = await readFile(
    join(backendSlot.dataDir, "agent-access.json"),
    "utf8",
  );
  // The secret is shown once and never saved, only a hash of it.
  expect(savedText).not.toContain(token);
  const saved = JSON.parse(savedText);
  expect(saved.enabled).toBe(true);
  expect(
    saved.tokens.map((entry: { can_write: boolean }) => entry.can_write),
  ).toEqual([true, false]);
  // Connected clients never receive a token's secret.
  const published = await page.evaluate(() =>
    JSON.stringify((window as any).appStores.agentAccessState.get()),
  );
  expect(published).not.toContain(token);
  const url = `http://127.0.0.1:${backendSlot.backendPort}/mcp`;

  // The agent fires an action, and the desk shows the result.
  const invoked = await callTool(page, url, token, "invoke_action", {
    id: "tempo.set",
    arguments: { bpm: 137 },
  });
  expect(invoked).toContain("Invoked tempo.set");
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as any).appStores.showTempo.get()?.snapshot.target_bpm ??
          null,
      ),
    )
    .toBeCloseTo(137, 0);

  // Objects are listed and addressed by the IDs the desk shows, never by UID.
  const listMasters = async () => {
    const text = await callTool(page, url, token, "list_masters", {});
    expect(text).not.toContain("uid");
    return JSON.parse(text).masters as {
      id: number;
      level_percent: number;
    }[];
  };
  const [master] = await listMasters();
  await callTool(page, url, token, "invoke_action", {
    id: "master.level",
    arguments: { master: master.id },
    level: 0.4,
  });
  await expect
    .poll(async () => (await listMasters())[0].level_percent)
    .toBeCloseTo(40, 0);
  const missing = await callTool(page, url, token, "invoke_action", {
    id: "clip.go",
    arguments: { clip: 9999 },
  });
  expect(missing).toContain("Clip 9999 does not exist");

  // A read-only token reads the show but is refused any change.
  const read = await callTool(page, url, readOnlyToken, "list_masters", {});
  expect(JSON.parse(read).masters).toHaveLength((await listMasters()).length);
  const refused = await callTool(page, url, readOnlyToken, "invoke_action", {
    id: "tempo.set",
    arguments: { bpm: 90 },
  });
  expect(refused).toContain("read-only");
  expect(
    await page.evaluate(
      () => (window as any).appStores.showTempo.get()?.snapshot.target_bpm,
    ),
  ).toBeCloseTo(137, 0);

  await tokens
    .getByRole("button", { name: "Revoke token for Claude on this computer" })
    .click();
  await expect(tokens).not.toContainText("Claude on this computer");
  const afterRevoke = await mcpPost(page, url, token, {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {},
  });
  expect(afterRevoke.status).toBe(401);
});
