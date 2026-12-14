// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type {
  DemoApiRequestHead,
  EngineRuntimeWorkerRequest,
} from "./engine-runtime-protocol";
import { getLogger } from "./logger";

const log = getLogger(import.meta.url);

/** Service worker script, served from the application base (see webui/public). */
const SERVICE_WORKER_FILE = "demo-api-service-worker.js";

/** Message type the service worker sends for each request. */
const REQUEST_MESSAGE = "nightfall-demo-api";

/** A request the service worker hands to the page. */
interface ServiceWorkerApiRequest {
  type: typeof REQUEST_MESSAGE;
  head: DemoApiRequestHead;
  body: ArrayBuffer;
}

/** Narrow a service worker message to a backend request. */
function isApiRequest(data: unknown): data is ServiceWorkerApiRequest {
  return (
    typeof data === "object" &&
    data !== null &&
    (data as { type?: unknown }).type === REQUEST_MESSAGE
  );
}

/**
 * Route the demo's backend requests to its engine: register the service worker that catches
 * them and forward each one it passes to this page on to the engine worker, whose answer goes
 * straight back to the service worker on the request's port. Returns a function that stops
 * forwarding.
 *
 * Without service workers, as in some private browsing modes, backend requests fail as they
 * would against an unreachable server.
 */
export function startDemoApiBridge(
  postToEngine: (
    request: EngineRuntimeWorkerRequest,
    transfer: Transferable[],
  ) => void,
): () => void {
  const container = globalThis.navigator?.serviceWorker;
  if (!container) {
    log.warn("Service workers are unavailable; showfile requests will fail");
    return () => {};
  }

  /** Forward one request from the service worker to the engine worker. */
  const onMessage = (event: MessageEvent) => {
    if (!isApiRequest(event.data)) return;
    const [port] = event.ports;
    if (!port) return;
    postToEngine(
      {
        type: "apiRequest",
        head: event.data.head,
        body: event.data.body,
        port,
      },
      [port, event.data.body],
    );
  };
  container.addEventListener("message", onMessage);
  // Messages queue until the page opts in, so requests sent during startup still arrive.
  container.startMessages();

  const base = new URL(import.meta.env.BASE_URL, globalThis.location.href);
  void container
    .register(new URL(SERVICE_WORKER_FILE, base), { scope: base.pathname })
    .catch((error: unknown) => {
      log.warn("Unable to register the demo's service worker", { error });
    });

  return () => container.removeEventListener("message", onMessage);
}
