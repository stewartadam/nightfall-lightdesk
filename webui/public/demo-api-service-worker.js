// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/*
 * Answers the browser demo's backend requests from its engine.
 *
 * The demo has no web server, so the page points backend requests at `demo-engine/api/...`
 * under the application base. This worker catches those requests and passes each one to the
 * page that made it, which hands it to its engine worker; the engine's answer comes back on a
 * message port and becomes the response. Every other request goes to the network untouched.
 */

/** Path segment under the scope whose requests the engine answers. */
const DEMO_API_SEGMENT = "demo-engine";

/** Longest wait for the engine's answer before the request fails. */
const ANSWER_TIMEOUT_MS = 30_000;

/** Message type the page listens for. */
const REQUEST_MESSAGE = "nightfall-demo-api";

/** Folder of the show bundled with the demo, under the scope. */
const BUNDLED_SHOW_FOLDER = "nightfall-demo.nightfall-show/";

/** Route prefix for files of the open show. */
const CURRENT_SHOW_ROUTE = "api/showfiles/current/";

/** Statuses whose responses must not carry a body. */
const NULL_BODY_STATUSES = new Set([101, 204, 205, 304]);

/** Take over at once, so a new demo build never waits for old tabs to close. */
self.addEventListener("install", () => {
  self.skipWaiting();
});

/** Control the pages already open, so the first visit's requests reach the engine too. */
self.addEventListener("activate", (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener("fetch", (event) => {
  const prefix = new URL(`${DEMO_API_SEGMENT}/`, self.registration.scope);
  if (!event.request.url.startsWith(prefix.href)) return;
  event.respondWith(
    answerFromEngine(event, prefix).catch((error) =>
      errorResponse(500, `The demo engine request failed: ${error}`),
    ),
  );
});

/**
 * Builds a plain-text error response for a request the engine could not answer.
 * @param {number} status
 * @param {string} message
 * @returns {Response}
 */
function errorResponse(status, message) {
  return new Response(message, {
    status,
    headers: { "content-type": "text/plain; charset=utf-8" },
  });
}

/**
 * Finds the page that made a request, falling back to any open demo page for requests that
 * name none.
 * @param {string} clientId
 * @returns {Promise<Client | undefined>}
 */
async function requestingClient(clientId) {
  if (clientId) {
    const client = await self.clients.get(clientId);
    if (client) return client;
  }
  const clients = await self.clients.matchAll({ type: "window" });
  return clients[0];
}

/**
 * Reads a request's body as the engine expects it: the uploaded file's bytes for a form upload,
 * otherwise the raw body. Requests without a body send an empty buffer.
 * @param {Request} request
 * @returns {Promise<ArrayBuffer>}
 */
async function requestBody(request) {
  if (request.method === "GET" || request.method === "HEAD") {
    return new ArrayBuffer(0);
  }
  const contentType = request.headers.get("content-type") ?? "";
  if (contentType.startsWith("multipart/form-data")) {
    const file = (await request.formData()).get("file");
    if (file instanceof Blob) return file.arrayBuffer();
    return new ArrayBuffer(0);
  }
  return request.arrayBuffer();
}

/**
 * Splits a request URL under `prefix` into the route path the engine matches, with each
 * segment percent-decoded as a web server would, and its query parameters.
 * @param {string} url
 * @param {URL} prefix
 * @returns {{ path: string, query: Record<string, string> }}
 */
function engineRoute(url, prefix) {
  const parsed = new URL(url);
  const relative = parsed.pathname.slice(prefix.pathname.length);
  const path = `/${relative.split("/").map(decodeURIComponent).join("/")}`;
  return { path, query: Object.fromEntries(parsed.searchParams) };
}

/**
 * Fetches a file of the open show from the show bundled with the demo, for files the engine's
 * storage does not hold. Browser storage starts with the bundled show's snapshot only, so its
 * audio and other files load from the bundle until the show is saved with copies of them.
 * Returns `null` when the request is not for a show file or the bundle lacks it too.
 * @param {Request} request
 * @param {URL} prefix
 * @returns {Promise<Response | null>}
 */
async function bundledShowFile(request, prefix) {
  const relative = request.url.slice(prefix.href.length);
  if (request.method !== "GET" || !relative.startsWith(CURRENT_SHOW_ROUTE)) {
    return null;
  }
  const file = new URL(
    BUNDLED_SHOW_FOLDER + relative.slice(CURRENT_SHOW_ROUTE.length),
    self.registration.scope,
  );
  const range = request.headers.get("range");
  const response = await fetch(file, {
    headers: range ? { range } : {},
  }).catch(() => null);
  return response?.ok ? response : null;
}

/**
 * Passes one request to the page's engine and turns its answer into a response.
 * @param {FetchEvent} event
 * @param {URL} prefix
 * @returns {Promise<Response>}
 */
async function answerFromEngine(event, prefix) {
  const client = await requestingClient(event.clientId);
  if (!client) return errorResponse(503, "The demo engine is not running");

  let route;
  try {
    route = engineRoute(event.request.url, prefix);
  } catch {
    return errorResponse(400, "Invalid request path");
  }
  const body = await requestBody(event.request);
  const head = {
    method: event.request.method,
    path: route.path,
    query: route.query,
    range: event.request.headers.get("range"),
  };

  const channel = new MessageChannel();
  /** @type {Promise<{ status: number, headers: [string, string][], body: ArrayBuffer } | null>} */
  const answer = new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), ANSWER_TIMEOUT_MS);
    channel.port1.onmessage = (message) => {
      clearTimeout(timer);
      resolve(message.data);
    };
  });
  client.postMessage({ type: REQUEST_MESSAGE, head, body }, [
    channel.port2,
    body,
  ]);
  const result = await answer;
  channel.port1.close();
  if (!result) return errorResponse(504, "The demo engine did not answer");
  if (result.status === 404) {
    const bundled = await bundledShowFile(event.request, prefix);
    if (bundled) return bundled;
  }
  return new Response(
    NULL_BODY_STATUSES.has(result.status) ? null : result.body,
    { status: result.status, headers: result.headers },
  );
}
