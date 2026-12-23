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
  retryEngineStart,
} from "../../../lib/desktop-engine-start";
import { createEffect } from "../../../lib/solid-compat";
import { useStore } from "../../../lib/use-nanostore";
import { Alert } from "../../ui/alert";
import { Dialog, DialogBody, DialogFooter } from "../../ui/dialog";
import { Button } from "../../ui/visual-language/button";

/**
 * Explains over the startup splash why the desktop app could not start its engine, and lets the
 * operator try again or quit. It stays open while a retry runs, so the outcome appears in place.
 */
export function EngineStartDialog() {
  const status = useStore($engineStart);
  const [problem, setProblem] = createSignal<EnginePortProblem | null>(null);

  /**
   * Keeps the last problem on screen through a retry, and clears it once the engine starts. The
   * store reuses its object for the next status, so the problem is copied.
   */
  createEffect(
    () => {
      const current = status();
      return current && { ...current };
    },
    (current) => {
      if (current?.phase === "portUnavailable") setProblem(current);
      else if (current?.phase === "started") setProblem(null);
    },
  );

  /** Returns whether the shell is checking the port again. */
  const retrying = () => status()?.phase === "checking";

  /** Tries again unless a try is already under way. */
  const retry = () => {
    if (!retrying()) void retryEngineStart();
  };

  return (
    <Show when={problem()}>
      {(current) => (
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
                Another copy of Nightfall may be running. Quit it, then try
                again.
              </p>
            </Show>
          </DialogBody>
          <DialogFooter>
            <Button type="button" onClick={() => void quitDesktopApp()}>
              Quit
            </Button>
            <Button
              type="button"
              variant="primary"
              autofocus
              disabled={retrying()}
              onClick={retry}
            >
              {retrying() ? "Trying Again…" : "Try Again"}
            </Button>
          </DialogFooter>
        </Dialog>
      )}
    </Show>
  );
}
