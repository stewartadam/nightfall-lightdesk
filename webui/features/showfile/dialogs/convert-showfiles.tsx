// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal, For, Show } from "solid-js";
import { Alert } from "../../../components/ui/alert";
import {
  Dialog,
  DialogBody,
  DialogCancelButton,
  DialogFooter,
} from "../../../components/ui/dialog";
import { Button } from "../../../components/ui/visual-language/button";
import { getLogger } from "../../../lib/logger";
import {
  convertOldShowfilesAndAwait,
  quitAppAndAwait,
} from "../../../lib/showfile-actions";
import { pushToast } from "../../../state/appStores";
import type { PendingShowfileConversion } from "../model/showfile-discovery";

const log = getLogger(import.meta.url);

/** Returns "1 show" or "N shows". */
function showCountLabel(shows: number): string {
  return shows === 1 ? "1 show" : `${shows} shows`;
}

/**
 * Prompt for shows that an earlier version stored. Those shows cannot be listed or opened
 * until they are converted.
 *
 * At startup the only ways out are to convert them or to quit. When some shows could not be
 * converted, the operator may also go on without them; they stay where they were and the
 * prompt returns at the next start. Opened from the list of shows, with `onCancel`, the prompt
 * can simply be closed.
 */
export function ConvertShowfilesDialog(props: {
  /** What waits to be converted, or `null` to hide the dialog. */
  conversion: PendingShowfileConversion | null;
  /** Runs once the shows are converted or the operator goes on without the failed ones. */
  onDone: () => void;
  /** Closes the prompt without converting. Without it, the prompt offers to quit instead. */
  onCancel?: () => void;
}) {
  const [converting, setConverting] = createSignal(false);
  const [failures, setFailures] = createSignal<string[]>([]);
  /** Returns whether the last attempt left something unconverted. */
  const failed = () => failures().length > 0;

  /** Converts the shows, then tells the operator where the originals went. */
  const convert = async () => {
    const conversion = props.conversion;
    if (!conversion || converting()) return;
    setConverting(true);
    setFailures([]);
    try {
      const outcome = await convertOldShowfilesAndAwait();
      if (outcome.converted > 0) {
        pushToast(
          "success",
          `Converted ${showCountLabel(outcome.converted)}. The originals are in Recently deleted for 7 days.`,
        );
      }
      if (outcome.failed.length > 0) setFailures(outcome.failed);
      else props.onDone();
    } catch (error) {
      log.warn("failed to convert shows of an earlier version", error);
      setFailures([
        error instanceof Error ? error.message : "The conversion did not run.",
      ]);
    } finally {
      setConverting(false);
    }
  };

  /** Quits the app and leaves every show as it is. */
  const quit = () => {
    void quitAppAndAwait().catch((error) =>
      log.warn("failed to quit from the conversion prompt", error),
    );
  };

  return (
    <Dialog
      kind={props.onCancel ? "task" : "required"}
      isOpen={props.conversion !== null}
      title="Convert your shows"
      busy={converting()}
      onDismiss={props.onCancel}
      onSubmit={() => void convert()}
      class="max-w-[520px]"
    >
      <DialogBody
        class="space-y-3 text-sm text-neutral-300"
        data-testid="convert-showfiles"
      >
        <Show when={props.conversion}>
          {(conversion) => (
            <>
              <p>
                This version of Nightfall stores shows in a new way.{" "}
                {showCountLabel(conversion().shows)} from an earlier version{" "}
                {conversion().shows === 1 ? "needs" : "need"} to be converted
                before you can open {conversion().shows === 1 ? "it" : "them"}.
              </p>
              <ul class="list-disc space-y-1 pl-5">
                <li>
                  Earlier saves and drafts are kept. The originals move to
                  Recently deleted, where they stay for 7 days.
                </li>
                <li>
                  Earlier versions of Nightfall cannot open converted shows.
                </li>
              </ul>
            </>
          )}
        </Show>
        <Show when={failed()}>
          <Alert
            variant="caution"
            density="compact"
            role="alert"
            data-testid="convert-showfiles-error"
          >
            <p>
              Some shows could not be converted. They are unchanged, and you can
              try again or continue without them.
            </p>
            <ul class="mt-1 list-disc space-y-1 pl-5 break-words">
              <For each={failures()}>{(failure) => <li>{failure}</li>}</For>
            </ul>
          </Alert>
        </Show>
      </DialogBody>
      <DialogFooter>
        <Show
          when={props.onCancel}
          fallback={
            <Button type="button" disabled={converting()} onClick={quit}>
              Quit
            </Button>
          }
        >
          <DialogCancelButton disabled={converting()} />
        </Show>
        <Show when={failed() && !props.onCancel}>
          <Button
            type="button"
            disabled={converting()}
            onClick={() => props.onDone()}
          >
            Continue without them
          </Button>
        </Show>
        <Button
          type="button"
          variant="primary"
          disabled={converting()}
          onClick={() => void convert()}
        >
          {converting() ? "Converting…" : failed() ? "Try again" : "Convert"}
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
