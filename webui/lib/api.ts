// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/**
 * API URL helpers for backend HTTP endpoints.
 */

import {
  ArchiveProblemCode,
  AssetProblemCode,
  BeatModelProblemCode,
  DiagnosticProblemCode,
  FailoverProblemCode,
  GdtfShareProblemCode,
  HttpProblemCode,
  MvrExportProblemCode,
  MvrImportProblemCode,
  OriginProblemCode,
  PairingProblemCode,
  ShowfileProblemCode,
} from "../types";
import { API_BASE } from "./api-path";
import { isTauriRuntime } from "./tauri";
import { isE2eBuild } from "./test-mode";

const DEFAULT_BACKEND_PORT = 3030;

/** Resolve a feature path against the same backend as native media and downloads. */
export function apiUrl(path: `/${string}`): string {
  return `${getBackendUrl()}${API_BASE}${path}`;
}

/** The engine owns the wire values. Only recognize codes exported through Typeshare. */
const problemCodes = [
  ...Object.values(ShowfileProblemCode),
  ...Object.values(AssetProblemCode),
  ...Object.values(ArchiveProblemCode),
  ...Object.values(GdtfShareProblemCode),
  ...Object.values(MvrImportProblemCode),
  ...Object.values(MvrExportProblemCode),
  ...Object.values(DiagnosticProblemCode),
  ...Object.values(BeatModelProblemCode),
  ...Object.values(FailoverProblemCode),
  ...Object.values(HttpProblemCode),
  ...Object.values(OriginProblemCode),
  ...Object.values(PairingProblemCode),
];

/** Clients branch on code and status. Detail is safe to show to the operator. */
export type ApiProblem = {
  status: number;
  code: (typeof problemCodes)[number];
  title: string;
  detail?: string;
};

/** Decode only typed failures. A proxy error or missing route cannot prove availability. */
export async function decodeApiProblem(
  response: Response,
): Promise<ApiProblem | undefined> {
  const media = response.headers.get("content-type")?.split(";")[0];
  if (
    response.status < 400 ||
    media?.trim().toLowerCase() !== "application/problem+json"
  ) {
    return undefined;
  }
  const value: unknown = await response.json().catch(() => undefined);
  if (
    !value ||
    typeof value !== "object" ||
    !("status" in value) ||
    value.status !== response.status ||
    !("code" in value) ||
    typeof value.code !== "string" ||
    !value.code ||
    !("title" in value) ||
    typeof value.title !== "string"
  ) {
    return undefined;
  }
  const code = problemCodes.find((candidate) => candidate === value.code);
  if (!code) return undefined;
  const detail = "detail" in value ? value.detail : undefined;
  if (detail !== undefined && typeof detail !== "string") return undefined;
  return {
    status: response.status,
    code,
    title: value.title,
    detail,
  };
}

declare global {
  interface Window {
    /** Backend port injected by the desktop shell before application scripts run. */
    __NIGHTFALL_BACKEND_PORT__?: number;
    /** Identity of the engine the desktop shell starts, injected with its port. */
    __NIGHTFALL_ENGINE_ID__?: string;
  }
}

// Use a narrowed Location shape here so tests can pass plain objects instead of DOM Location instances.
type RuntimeLocation = {
  host?: string;
  hostname?: string;
  origin?: string;
  protocol?: string;
};

type BackendUrlOptions = {
  backendPort: number;
  /**
   * Whether the web server that served the page proxies `/api` and `/ws` to
   * the backend: the Vite dev server, and the preview server of an e2e build.
   */
  sameOrigin: boolean;
  runtimeLocation?: RuntimeLocation;
  tauriRuntime: boolean;
};

type WebSocketUrlOptions = BackendUrlOptions & {
  viteProxyEnabled: boolean;
};

/**
 * Returns the backend port expected by the UI runtime.
 *
 * The desktop shell injects the port of the backend it launched. A production
 * bundle opened in a browser was served by the backend itself, so the page's
 * own port is the backend port. Vite dev reads `NIGHTFALL_PORT`.
 */
export function resolveBackendPort(
  isDev: boolean,
  envPort?: string,
  desktopPort?: number,
  pagePort?: string,
): number {
  if (desktopPort !== undefined) return desktopPort;
  if (!isDev) {
    const served = pagePort ? Number.parseInt(pagePort, 10) : Number.NaN;
    return Number.isFinite(served) ? served : DEFAULT_BACKEND_PORT;
  }

  if (!envPort) {
    return DEFAULT_BACKEND_PORT;
  }

  const parsed = Number.parseInt(envPort, 10);
  return Number.isFinite(parsed) ? parsed : DEFAULT_BACKEND_PORT;
}

/** Returns the backend port expected by the UI runtime. */
export function getBackendPort(): number {
  const env = import.meta.env ?? {};
  return resolveBackendPort(
    Boolean(env.DEV),
    env.NIGHTFALL_PORT,
    isTauriRuntime() ? window.__NIGHTFALL_BACKEND_PORT__ : undefined,
    globalThis.location?.port,
  );
}

/**
 * Returns the port another device should open to load this UI.
 *
 * The UI is served from wherever this page came from: Vite in development
 * (browser or `tauri:dev`), the backend for a built bundle in a browser. The
 * packaged desktop app loads its pages through the webview's own protocol,
 * which has no usable port, and the backend serves the same files over HTTP.
 */
export function resolveShareablePort(
  backendPort: number,
  pageProtocol?: string,
  pagePort?: string,
): number {
  if (pageProtocol === "http:" || pageProtocol === "https:") {
    const served = pagePort ? Number.parseInt(pagePort, 10) : Number.NaN;
    if (Number.isFinite(served)) return served;
  }
  return backendPort;
}

/** Returns the port another device should open to load this UI. */
export function getShareablePort(): number {
  return resolveShareablePort(
    getBackendPort(),
    globalThis.location?.protocol,
    globalThis.location?.port,
  );
}

/**
 * Returns the host that runs the backend when the UI connects to it directly.
 * The web server that served the UI runs beside the backend, so a browser
 * reaches the backend through the page's own hostname and a phone on the LAN
 * targets that machine rather than itself. The desktop shell keeps the
 * loopback backend it launched.
 */
function directBackendHost({
  runtimeLocation,
  tauriRuntime,
}: Pick<BackendUrlOptions, "runtimeLocation" | "tauriRuntime">): string {
  if (!tauriRuntime && runtimeLocation?.hostname) {
    return runtimeLocation.hostname;
  }
  return "localhost";
}

/** Resolves the base backend HTTP URL from runtime state. */
export function resolveBackendUrl({
  backendPort,
  sameOrigin,
  runtimeLocation,
  tauriRuntime,
}: BackendUrlOptions): string {
  if (sameOrigin && runtimeLocation?.origin && !tauriRuntime) {
    return runtimeLocation.origin;
  }

  return `http://${directBackendHost({ runtimeLocation, tauriRuntime })}:${backendPort}`;
}

/** Returns the base backend HTTP URL. */
export function getBackendUrl(): string {
  const env = import.meta.env ?? {};
  return resolveBackendUrl({
    backendPort: getBackendPort(),
    sameOrigin: Boolean(env.DEV) || isE2eBuild,
    runtimeLocation: globalThis.location,
    tauriRuntime: isTauriRuntime(),
  });
}

/** Resolves the backend WebSocket URL from runtime state. */
export function resolveWebSocketUrl({
  backendPort,
  sameOrigin,
  runtimeLocation,
  tauriRuntime,
  viteProxyEnabled,
}: WebSocketUrlOptions): string {
  if (
    sameOrigin &&
    runtimeLocation?.host &&
    viteProxyEnabled &&
    !tauriRuntime
  ) {
    const wsProtocol = runtimeLocation.protocol === "https:" ? "wss" : "ws";
    return `${wsProtocol}://${runtimeLocation.host}/ws`;
  }

  return `ws://${directBackendHost({ runtimeLocation, tauriRuntime })}:${backendPort}/ws`;
}

/** Returns the backend WebSocket URL. */
export function getWebSocketUrl(): string {
  const env = import.meta.env ?? {};
  return resolveWebSocketUrl({
    backendPort: getBackendPort(),
    sameOrigin: Boolean(env.DEV) || isE2eBuild,
    runtimeLocation: globalThis.location,
    tauriRuntime: isTauriRuntime(),
    // e2e builds always proxy the WebSocket so Playwright's cookie routes it.
    viteProxyEnabled: env.NIGHTFALL_VITE_PROXY === "1" || isE2eBuild,
  });
}

/**
 * Returns the WebSocket subprotocol that only the engine this desktop window belongs to accepts,
 * so the window never uses another engine that answers on the same port. Browsers have none and
 * use whichever engine they were pointed at. `engine_protocol` in crates/websocket builds the
 * same name.
 */
export function getEngineProtocol(): string | undefined {
  const engineId = isTauriRuntime()
    ? window.__NIGHTFALL_ENGINE_ID__
    : undefined;
  return engineId === undefined ? undefined : `nightfall.engine.${engineId}`;
}

/**
 * Adds the message types a scoped client handles to its websocket URL, so the engine sends
 * that client no other messages.
 */
export function scopedWebsocketUrl(
  websocketUrl: string,
  messageTypes: readonly string[],
): string {
  const url = new URL(websocketUrl);
  url.searchParams.set("types", messageTypes.join(","));
  return url.toString();
}
