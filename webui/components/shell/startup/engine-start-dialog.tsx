// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal, For, Match, Show, Switch } from "solid-js";
import {
  $engineStart,
  type EnginePortProblem,
  forceQuitOtherEngine,
  type QuitFailure,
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
 * Which part of the flow is on screen: the problem itself, the confirmation before another
 * Nightfall is asked to quit, or the choice to force quit one that kept running.
 */
type Step = "problem" | "confirm-quit" | "quit-failed";

/** Explains why the other Nightfall still runs, with the system's reason when there is one. */
function QuitFailureBody(props: { failure: QuitFailure }) {
  /** Returns the reason the other Nightfall or the system gave, if any. */
  const details = () =>
    props.failure.reason === "unresponsive" ? undefined : props.failure.details;
  return (
    <DialogBody class="space-y-3 text-sm text-neutral-300">
      <p>
        <Switch>
          <Match when={props.failure.reason === "unresponsive"}>
            The other instance did not respond. You may have to force quit it,
            which could lose any unsaved changes.
          </Match>
          <Match when={props.failure.reason === "refused"}>
            The other instance did not quit because it could not save its
            changes. You may have to force quit it, which loses any unsaved
            changes.
          </Match>
          <Match when={props.failure.reason === "forceFailed"}>
            Nightfall could not force quit the other instance.
          </Match>
        </Switch>
      </p>
      <Show when={details()}>
        {(text) => (
          <Alert variant="caution" density="compact">
            {text()}
          </Alert>
        )}
      </Show>
    </DialogBody>
  );
}

/**
 * Explains over the startup splash why the desktop app could not start its engine. The operator
 * can try the port again, quit, or ask another Nightfall on the port to quit. When that Nightfall
 * keeps running, a separate step offers to force quit it. The dialog stays open while a try runs,
 * so the outcome appears in place.
 */
export function EngineStartDialog() {
  const status = useStore($engineStart);
  const [problem, setProblem] = createSignal<EnginePortProblem | null>(null);
  const [step, setStep] = createSignal<Step>("problem");

  /**
   * Keeps the last problem on screen while the shell tries again, and clears it once the engine
   * starts. A failed try to quit the other Nightfall opens the force quit step, and any other
   * outcome returns to the problem. The store reuses its objects for the next status, so the
   * problem and its failure are copied.
   */
  createEffect(
    () => {
      const current = status();
      if (current?.phase !== "portUnavailable")
        return current && { ...current };
      return {
        ...current,
        holders: current.holders.map((holder) => ({ ...holder })),
        quitFailure: current.quitFailure && { ...current.quitFailure },
      };
    },
    (current) => {
      if (current?.phase === "portUnavailable") {
        setProblem(current);
        setStep(current.quitFailure ? "quit-failed" : "problem");
      } else if (current?.phase === "started") {
        setProblem(null);
        setStep("problem");
      }
    },
  );

  /** Returns whether the shell is checking the port again. */
  const retrying = () => status()?.phase === "checking";
  /** Returns whether the shell is waiting for the other Nightfall to quit when asked. */
  const quittingOther = () => {
    const current = status();
    return current?.phase === "quittingOther" && !current.forced;
  };
  /** Returns whether the shell is force quitting the other Nightfall. */
  const forcing = () => {
    const current = status();
    return current?.phase === "quittingOther" && current.forced;
  };
  /** Returns whether any try is under way. */
  const busy = () => retrying() || quittingOther() || forcing();

  /** Tries the port again unless a try is already under way. */
  const retry = () => {
    if (!busy()) void retryEngineStart();
  };

  /** Asks the other Nightfall to quit, and shows the wait on the problem step. */
  const quitOther = () => {
    setStep("problem");
    void quitOtherEngine();
  };

  return (
    <Show when={problem()}>
      {(current) => (
        <Switch>
          <Match when={step() === "problem"}>
            <Dialog
              kind="required"
              isOpen
              title={
                current().inUse
                  ? "Port conflict"
                  : "Could not start the Nightfall engine"
              }
              onSubmit={retry}
              class="max-w-md"
            >
              <DialogBody class="space-y-3 text-sm text-neutral-300">
                <Show
                  when={current().inUse}
                  fallback={
                    <>
                      <p>
                        Nightfall failed to start because the requested port (
                        {current().port}) could not be used.
                      </p>
                      <Alert variant="caution" density="compact">
                        {current().details}
                      </Alert>
                    </>
                  }
                >
                  <p>
                    Nightfall failed to start because its port is in use by{" "}
                    {current().byNightfall
                      ? "another instance of Nightfall"
                      : "another application"}
                    . Quit it, then try again.
                  </p>
                  <ul class="list-disc space-y-1 pl-5">
                    <li>Port: {current().port}</li>
                    <Show
                      when={current().byNightfall}
                      fallback={
                        <For each={current().holders}>
                          {(holder) => (
                            <li>
                              Process: {holder.name} (PID {holder.pid})
                            </li>
                          )}
                        </For>
                      }
                    >
                      <Show when={current().showfile}>
                        {(showfile) => <li>Showfile: {showfile()}</li>}
                      </Show>
                    </Show>
                  </ul>
                </Show>
              </DialogBody>
              <DialogFooter>
                <Button
                  type="button"
                  class="mr-auto"
                  onClick={() => void quitDesktopApp()}
                >
                  Quit
                </Button>
                <Show when={current().inUse && current().byNightfall}>
                  <Button
                    type="button"
                    busy={quittingOther()}
                    disabled={busy()}
                    onClick={() => setStep("confirm-quit")}
                  >
                    Quit Other Instance
                  </Button>
                </Show>
                <Button
                  type="button"
                  variant="primary"
                  autofocus
                  busy={retrying()}
                  disabled={busy()}
                  onClick={retry}
                >
                  Try Again
                </Button>
              </DialogFooter>
            </Dialog>
          </Match>
          <Match when={step() === "confirm-quit"}>
            <Dialog
              kind="task"
              isOpen
              title="Quit the other instance?"
              onDismiss={() => setStep("problem")}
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
                <Button type="button" variant="danger" onClick={quitOther}>
                  Quit Other Instance
                </Button>
              </DialogFooter>
            </Dialog>
          </Match>
          <Match when={step() === "quit-failed" && current().quitFailure}>
            {(failure) => (
              <Dialog
                kind="task"
                isOpen
                busy={forcing()}
                title="Port conflict"
                onDismiss={() => setStep("problem")}
                class="max-w-md"
              >
                <QuitFailureBody failure={failure()} />
                <DialogFooter>
                  <DialogCancelButton autofocus />
                  <Button
                    type="button"
                    variant="danger"
                    busy={forcing()}
                    disabled={forcing()}
                    onClick={() => void forceQuitOtherEngine()}
                  >
                    Force Quit
                  </Button>
                </DialogFooter>
              </Dialog>
            )}
          </Match>
        </Switch>
      )}
    </Show>
  );
}
