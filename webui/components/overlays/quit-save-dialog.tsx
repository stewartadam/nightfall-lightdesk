// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal } from "solid-js";
import { commandClient } from "../../lib/engine-commands";
import { getLogger } from "../../lib/logger";
import { useStore } from "../../lib/use-nanostore";
import { $draftSaveStatus } from "../../state/draft-save-status";
import { type EngineCommand, QuitDecision } from "../../types";
import { Dialog, DialogBody, DialogFooter } from "../ui/dialog";
import { Button } from "../ui/visual-language/button";

const log = getLogger(import.meta.url);

/** Lets the operator resolve a failed quit on a headless engine, including after reconnecting. */
export function QuitSaveDialog() {
  const status = useStore($draftSaveStatus);
  const [busy, setBusy] = createSignal(false);

  /** Sends the choice for this write only. Only a new engine snapshot can dismiss the prompt. */
  const answer = async (decision: QuitDecision) => {
    const attempt = status().quit_attempt;
    if (!attempt || busy()) return;
    setBusy(true);
    try {
      await commandClient.invoke("EngineCommand", {
        type: "ResolveQuit",
        data: { attempt, decision },
      } satisfies EngineCommand);
    } catch (error) {
      log.warn(
        "Could not confirm the quit decision. Waiting for the engine.",
        error,
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      kind="required"
      isOpen={Boolean(status().quit_attempt)}
      title="Couldn't save the draft"
      busy={busy()}
      onSubmit={() => void answer(QuitDecision.Retry)}
      class="max-w-lg"
    >
      <DialogBody class="space-y-3 text-sm text-neutral-300">
        <p>
          DMX output is paused. Retry saving, or cancel to keep editing and
          resume output. Discard quits and loses edits since the last successful
          save.
        </p>
        <p class="break-words">{status().error}</p>
      </DialogBody>
      <DialogFooter>
        <Button
          type="button"
          variant="danger"
          disabled={busy()}
          onClick={() => void answer(QuitDecision.Discard)}
        >
          Discard
        </Button>
        <Button
          type="button"
          disabled={busy()}
          onClick={() => void answer(QuitDecision.Cancel)}
        >
          Cancel
        </Button>
        <Button
          type="button"
          variant="primary"
          disabled={busy()}
          onClick={() => void answer(QuitDecision.Retry)}
        >
          Retry
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
