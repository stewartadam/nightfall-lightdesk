// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { type Accessor, createMemo, createSignal } from "solid-js";
import { getLogger } from "../../lib/logger";
import { createEffect } from "../../lib/solid-compat";
import { useStore } from "../../lib/use-nanostore";
import { fixtureLibrary } from "../../state/appStores";
import { activeShellDialog } from "../../state/shell-dialog";
import type {
  GdtfShareFixture,
  GdtfShareUpdate,
  GdtfShareUpdates,
} from "../../types";
import { requestGdtfShare } from "./request";

const log = getLogger(import.meta.url);

/** Path of the update check on the backend. */
const UPDATES_PATH = "/gdtf-share/fixtures/updates";

/** Pause after the library last changes before checking, so a rescan sends one request. */
const CHECK_DELAY_MS = 500;

/** What GDTF Share says about the fixture library's files, each keyed by file fingerprint. */
export interface GdtfShareLibraryStatus {
  /** Newer revisions of library files. */
  updates: ReadonlyMap<string, GdtfShareUpdate>;
  /** The GDTF Share revision each library file is, for files GDTF Share still lists. */
  listed: ReadonlyMap<string, GdtfShareFixture>;
}

/** Status before a check answers, or while checks are off. */
const UNKNOWN_STATUS: GdtfShareLibraryStatus = {
  updates: new Map(),
  listed: new Map(),
};

/**
 * Tracks which GDTF Share revision each of the fixture library's files is, and newer
 * revisions of them, while `enabled` holds.
 *
 * Checks again shortly after the library changes, and whenever a shell dialog such as
 * Settings closes, so signing in shows updates without reopening the panel. A failed check
 * keeps the last answer and is logged.
 */
export function createGdtfShareUpdates(
  enabled: Accessor<boolean>,
): Accessor<GdtfShareLibraryStatus> {
  const $fixtureLibrary = useStore(fixtureLibrary);
  const $shellDialog = useStore(activeShellDialog);
  const [status, setStatus] =
    createSignal<GdtfShareLibraryStatus>(UNKNOWN_STATUS);

  /** Rescan and dialog changes trigger a fresh read of the engine's own inventory. */
  const checkedKey = createMemo(() =>
    $fixtureLibrary()
      .filter((entry) => entry.gdtf_fixture_type_id)
      .map((entry) => entry.asset_etag)
      .sort()
      .join("\n"),
  );

  /** Checks the library once enabled, again after its files or the open dialog change, cancelling a check still in flight. */
  createEffect(
    () => [enabled(), checkedKey(), $shellDialog() === null] as const,
    ([active, key, noDialog]) => {
      if (!active) {
        setStatus(UNKNOWN_STATUS);
        return;
      }
      if (!noDialog) return;
      if (!key) {
        setStatus(UNKNOWN_STATUS);
        return;
      }
      const abort = new AbortController();
      const timer = setTimeout(async () => {
        try {
          const found = await requestGdtfShare<GdtfShareUpdates>(UPDATES_PATH, {
            signal: abort.signal,
          });
          if (abort.signal.aborted) return;
          setStatus({
            updates: new Map(
              found.updates.map((update) => [update.asset_etag, update]),
            ),
            listed: new Map(
              found.listed.map((listing) => [
                listing.asset_etag,
                listing.fixture,
              ]),
            ),
          });
        } catch (failure) {
          if (!abort.signal.aborted) {
            log.warn(
              "Could not check GDTF Share for updates, keeping previous results",
              failure,
            );
          }
        }
      }, CHECK_DELAY_MS);
      return () => {
        clearTimeout(timer);
        abort.abort();
      };
    },
  );

  return status;
}
