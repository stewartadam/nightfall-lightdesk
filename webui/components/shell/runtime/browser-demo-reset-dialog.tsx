// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { atom } from "nanostores";
import { createSignal, Show } from "solid-js";
import {
  type DemoStorageSummary,
  describeDemoStorage,
  downloadDemoStorage,
  fetchDemoStorageSummary,
} from "../../../lib/demo-storage";
import { hasDiskStorage } from "../../../lib/disk-storage";
import { getLogger } from "../../../lib/logger";
import { createEffect } from "../../../lib/solid-compat";
import { useStore } from "../../../lib/use-nanostore";
import { runtimeCapabilities } from "../../../state/appStores";
import { Button } from "../../ui/visual-language/button";
import DeleteConfirmModal from "../../widgets/delete-confirm-dialog";
import { resetBrowserDemo } from "./browser-demo-reset";

const log = getLogger(import.meta.url);

/** Whether the Reset demo dialog is open. */
const resetDialogOpen = atom(false);

/**
 * Starts Reset demo: a demo with browser storage first asks, offering its files as a
 * download, since resetting deletes them. A demo without storage has nothing to lose and
 * resets at once.
 */
export function requestBrowserDemoReset(): void {
  if (hasDiskStorage(runtimeCapabilities.get())) {
    resetDialogOpen.set(true);
  } else {
    resetBrowserDemo();
  }
}

/** Asks before Reset demo deletes the demo's stored shows and fixture files. */
export default function BrowserDemoResetDialog() {
  const isOpen = useStore(resetDialogOpen);
  const [downloading, setDownloading] = createSignal(false);
  const [downloadError, setDownloadError] = createSignal<string>();

  const [summary, setSummary] = createSignal<DemoStorageSummary>();

  /** Reads what is stored each time the dialog opens, so the message counts today's files. */
  createEffect(isOpen, (open) => {
    setSummary(undefined);
    if (!open) return;
    fetchDemoStorageSummary()
      .then(setSummary)
      .catch((error: unknown) => {
        log.warn("Unable to summarize demo storage", { error });
      });
  });

  /** Closes the dialog and clears the last download error. */
  const close = () => {
    setDownloadError(undefined);
    resetDialogOpen.set(false);
  };

  /** Downloads the stored files, keeping the dialog open so Reset demo can follow. */
  const download = async () => {
    setDownloading(true);
    setDownloadError(undefined);
    try {
      await downloadDemoStorage();
    } catch (error) {
      setDownloadError(error instanceof Error ? error.message : String(error));
    } finally {
      setDownloading(false);
    }
  };

  return (
    <DeleteConfirmModal
      isOpen={isOpen()}
      title="Reset demo?"
      confirmLabel="Reset demo"
      focusCancel
      onCancel={close}
      onConfirm={() => {
        close();
        resetBrowserDemo();
      }}
      message={
        <div
          class="flex flex-col gap-3"
          data-testid="browser-demo-reset-dialog"
        >
          <p>
            {summary()
              ? `This deletes the ${describeDemoStorage(summary() as DemoStorageSummary)} saved in this browser, then opens the demo show again.`
              : "This deletes the shows and fixture files saved in this browser, then opens the demo show again."}
          </p>
          <p>Download them first to keep a copy.</p>
          <div>
            <Button
              type="button"
              disabled={downloading()}
              onClick={() => void download()}
            >
              {downloading() ? "Downloading…" : "Download files"}
            </Button>
          </div>
          <Show when={downloadError()}>
            <p class="text-red-400" role="alert">
              {downloadError()}
            </p>
          </Show>
        </div>
      }
    />
  );
}
