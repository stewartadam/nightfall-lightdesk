// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";

import { HttpProblemCode, PairingProblemCode } from "../types";
import {
  apiUrl,
  decodeApiProblem,
  getBackendUrl,
  getEngineProtocol,
  getWebSocketUrl,
  resolveBackendPort,
  resolveBackendUrl,
  resolveShareablePort,
  resolveWebSocketUrl,
  scopedWebsocketUrl,
} from "./api";

/** Only a matching typed response can identify a missing resource. */
test("problem decoding checks the media type, body and HTTP status", async () => {
  const problem = {
    status: 404,
    title: "Not Found",
    code: HttpProblemCode.RouteNotFound,
    detail: "No such item",
  };
  const headers = { "Content-Type": "application/problem+json; charset=utf-8" };
  const body = JSON.stringify(problem);
  assert.deepEqual(
    await decodeApiProblem(new Response(body, { status: 404, headers })),
    problem,
  );
  for (const response of [
    new Response(JSON.stringify({ ...problem, code: "unknown" }), {
      status: 404,
      headers,
    }),
    new Response(body, { status: 404 }),
    new Response(body, { status: 500, headers }),
    new Response("{", { status: 404, headers }),
    new Response("{}", { status: 404, headers }),
    new Response("<html>", { status: 404 }),
  ]) {
    assert.equal(await decodeApiProblem(response), undefined);
  }
});

/** Only an explicit pairing refusal should prompt for the device PIN. */
test("a generic 401 and a pairing refusal have distinct codes", async () => {
  for (const code of [
    HttpProblemCode.Unauthorized,
    PairingProblemCode.Required,
  ]) {
    const response = new Response(
      JSON.stringify({ status: 401, title: "Unauthorized", code }),
      {
        status: 401,
        headers: { "Content-Type": "application/problem+json" },
      },
    );
    assert.equal((await decodeApiProblem(response))?.code, code);
  }
});

/** Success payloads stay available to download, stream and empty-response callers. */
test("problem decoding leaves successful bodies alone", async () => {
  for (const response of [
    new Response(null, { status: 204 }),
    new Response(new Uint8Array([0, 255])),
    new Response('{"done":true}\n'),
  ]) {
    assert.equal(await decodeApiProblem(response), undefined);
    assert.equal(response.bodyUsed, false);
  }
});

/** Built frontend HTTP and worker websocket settings share the desktop-injected port. */
test("desktop runtime port reaches public URL helpers without Vite env", () => {
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: {
      __TAURI_INTERNALS__: {},
      __NIGHTFALL_BACKEND_PORT__: 3891,
      __NIGHTFALL_ENGINE_ID__: "a1b2",
    },
  });
  try {
    assert.equal(getBackendUrl(), "http://localhost:3891");
    assert.equal(
      apiUrl("/items/a%20b"),
      "http://localhost:3891/api/v1/items/a%20b",
    );
    assert.equal(getWebSocketUrl(), "ws://localhost:3891/ws");
    assert.equal(getEngineProtocol(), "nightfall.engine.a1b2");
  } finally {
    if (originalWindow)
      Object.defineProperty(globalThis, "window", originalWindow);
    else Reflect.deleteProperty(globalThis, "window");
  }
});

/** Desktop startup configuration overrides both bundled defaults and Vite environment values. */
test("resolveBackendPort uses the launched desktop backend port", () => {
  assert.equal(resolveBackendPort(false, "5172", 3891), 3891);
  assert.equal(resolveBackendPort(true, "5172", 3891), 3891);
});

test("resolveBackendPort ignores baked NIGHTFALL_PORT outside dev", () => {
  assert.equal(resolveBackendPort(false, "5172"), 3030);
});

/** A production bundle loaded from the backend reaches it on the page's own port. */
test("resolveBackendPort uses the serving port for production browser pages", () => {
  assert.equal(resolveBackendPort(false, "5172", undefined, "4000"), 4000);
  assert.equal(resolveBackendPort(false, undefined, undefined, ""), 3030);
  assert.equal(resolveBackendPort(false, undefined, 3891, "4000"), 3891);
  assert.equal(resolveBackendPort(true, "5172", undefined, "3031"), 5172);
});

/** Share links point at the server that served this page, or the backend for the desktop protocol. */
test("resolveShareablePort follows the page's server", () => {
  assert.equal(resolveShareablePort(3030, "http:", "3031"), 3031);
  assert.equal(resolveShareablePort(3030, "http:", "3030"), 3030);
  assert.equal(resolveShareablePort(3891, "tauri:", ""), 3891);
  assert.equal(resolveShareablePort(3891, "http:", ""), 3891);
  assert.equal(resolveShareablePort(3030), 3030);
});

test("resolveBackendUrl uses same-origin backend in browser Vite dev", () => {
  assert.equal(
    resolveBackendUrl({
      backendPort: 3030,
      sameOrigin: true,
      runtimeLocation: { origin: "http://localhost:3031" },
      tauriRuntime: false,
    }),
    "http://localhost:3031",
  );
});

test("resolveBackendUrl bypasses same-origin backend in Tauri dev", () => {
  assert.equal(
    resolveBackendUrl({
      backendPort: 3030,
      sameOrigin: true,
      runtimeLocation: { origin: "http://localhost:3031" },
      tauriRuntime: true,
    }),
    "http://localhost:3030",
  );
});

test("resolveWebSocketUrl uses same-origin proxy in browser Vite dev when enabled", () => {
  assert.equal(
    resolveWebSocketUrl({
      backendPort: 3030,
      sameOrigin: true,
      runtimeLocation: { protocol: "https:", host: "localhost:3031" },
      tauriRuntime: false,
      viteProxyEnabled: true,
    }),
    "wss://localhost:3031/ws",
  );
});

/** A phone loading Vite dev over the LAN must reach the dev machine's backend, not its own loopback. */
test("resolveWebSocketUrl targets the page's host in browser Vite dev without the proxy", () => {
  assert.equal(
    resolveWebSocketUrl({
      backendPort: 3030,
      sameOrigin: true,
      runtimeLocation: {
        protocol: "http:",
        host: "192.168.1.20:3031",
        hostname: "192.168.1.20",
      },
      tauriRuntime: false,
      viteProxyEnabled: false,
    }),
    "ws://192.168.1.20:3030/ws",
  );
});

/** Built browser bundles served to another device reach the backend on the serving machine. */
test("resolveWebSocketUrl targets the page's host for built browser bundles", () => {
  assert.equal(
    resolveWebSocketUrl({
      backendPort: 3030,
      sameOrigin: false,
      runtimeLocation: { host: "192.168.1.20:3031", hostname: "192.168.1.20" },
      tauriRuntime: false,
      viteProxyEnabled: false,
    }),
    "ws://192.168.1.20:3030/ws",
  );
});

/** The desktop shell always talks to the backend it launched on loopback. */
test("resolveBackendUrl keeps loopback in built Tauri bundles", () => {
  assert.equal(
    resolveBackendUrl({
      backendPort: 3891,
      sameOrigin: false,
      runtimeLocation: { origin: "tauri://localhost", hostname: "tauri.local" },
      tauriRuntime: true,
    }),
    "http://localhost:3891",
  );
});

test("resolveWebSocketUrl bypasses same-origin proxy in Tauri dev", () => {
  assert.equal(
    resolveWebSocketUrl({
      backendPort: 3030,
      sameOrigin: true,
      runtimeLocation: { protocol: "https:", host: "localhost:3031" },
      tauriRuntime: true,
      viteProxyEnabled: true,
    }),
    "ws://localhost:3030/ws",
  );
});

/** A scoped client's websocket URL lists the message types it handles and keeps its other parameters. */
test("scopedWebsocketUrl adds the message type allow-list", () => {
  const url = new URL(
    scopedWebsocketUrl("ws://localhost:3891/ws?token=abc", [
      "CommandResult",
      "WorldReplaced",
    ]),
  );
  assert.equal(url.searchParams.get("token"), "abc");
  assert.equal(url.searchParams.get("types"), "CommandResult,WorldReplaced");
  assert.equal(url.pathname, "/ws");
});
