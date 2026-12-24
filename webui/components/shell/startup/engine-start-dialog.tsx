// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal, Show } from "solid-js";
import {
  $engineStart,
  type EnginePortProblem,
  quitDesktopApp,
  quitOtherEngine,
  retryEngineStart,
} from "../../../lib/desktop-engine-start";
import { createEffect } from "../../../lib/solid-compat";
import { useStore } from "../../../lib/use-nanostore";
import { Alert } from "../../ui/alert";
import {
  Dialog,
  DialogBody,
  DialogCancelButton,
  DialogFooter,
} from "../../ui/dialog";
import { Button } from "../../ui/visual-language/button";

/**
 * Explains over the startup splash why the desktop app could not start its engine, and lets the
 * operator try again, quit, or ask another Nightfall on the port to quit. It stays open while a
 * try runs, so the outcome appears in place.
 */
export function EngineStartDialog() {
  const status = useStore($engineStart);
  const [problem, setProblem] = createSignal<EnginePortProblem | null>(null);
  const [confirmingQuit, setConfirmingQuit] = createSignal(false);

  /**
   * Keeps the last problem on screen while the shell tries again, and clears it once the engine
   * starts. The store reuses its object for the next status, so the problem is copied.
   */
  createEffect(
    () => {
      const current = status();
      return current && { ...current };
    },
    (current) => {
      setConfirmingQuit(false);
      if (current?.phase === "portUnavailable") setProblem(current);
      else if (current?.phase === "started") setProblem(null);
    },
  );

  /** Returns whether the shell is checking the port again. */
  const retrying = () => status()?.phase === "checking";
  /** Returns whether the shell is waiting for the other Nightfall to quit. */
  const quittingOther = () => status()?.phase === "quittingOther";
  /** Returns whether any try is under way. */
  const busy = () => retrying() || quittingOther();

  /** Tries again unless a try is already under way. */
  const retry = () => {
    if (!busy()) void retryEngineStart();
  };

  return (
    <Show when={problem()}>
      {(current) => (
        <Show
          when={confirmingQuit()}
          fallback={
            <Dialog
              kind="required"
              isOpen
              title={
                current().inUse
                  ? `Port ${current().port} is already in use`
                  : `Nightfall can't use port ${current().port}`
              }
              onSubmit={retry}
              class="max-w-md"
            >
              <DialogBody class="space-y-3 text-sm text-neutral-300">
                <Show
                  when={current().inUse}
                  fallback={
                    <Alert variant="caution" density="compact">
                      {current().details}
                    </Alert>
                  }
                >
                  <p>
                    {current().byNightfall
                      ? "Another copy of Nightfall is running on this computer. Quit it, then try again."
                      : "Another program is using it, or a copy of Nightfall that isn't responding. Quit it, then try again."}
                  </p>
                </Show>
                <Show when={current().quitError}>
                  {(quitError) => (
                    <Alert variant="caution" density="compact" role="alert">
                      The other copy didn't quit. {quitError()}
                    </Alert>
                  )}
                </Show>
              </DialogBody>
              <DialogFooter>
                <Button type="button" onClick={() => void quitDesktopApp()}>
                  Quit
                </Button>
                <Show when={current().byNightfall}>
                  <Button
                    type="button"
                    disabled={busy()}
                    onClick={() => setConfirmingQuit(true)}
                  >
                    {quittingOther()
                      ? "Quitting Other Copy…"
                      : "Quit Other Copy"}
                  </Button>
                </Show>
                <Button
                  type="button"
                  variant="primary"
                  autofocus
                  disabled={busy()}
                  onClick={retry}
                >
                  {retrying() ? "Trying Again…" : "Try Again"}
                </Button>
              </DialogFooter>
            </Dialog>
          }
        >
          <Dialog
            kind="task"
            isOpen
            title="Quit the other copy?"
            onDismiss={() => setConfirmingQuit(false)}
            class="max-w-md"
          >
            <DialogBody class="text-sm text-neutral-300">
              <p>
                If it is running a show, its lighting output stops. Unsaved
                changes are kept as a draft.
              </p>
            </DialogBody>
            <DialogFooter>
              <DialogCancelButton autofocus />
              <Button
                type="button"
                variant="danger"
                onClick={() => void quitOtherEngine()}
              >
                Quit Other Copy
              </Button>
            </DialogFooter>
          </Dialog>
        </Show>
      )}
    </Show>
  );
}
