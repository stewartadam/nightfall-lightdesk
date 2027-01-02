// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal, For, Show } from "solid-js";
import {
  Dialog,
  DialogBody,
  DialogCancelButton,
  DialogFooter,
} from "../../../components/ui/dialog";
import { ProgressBar } from "../../../components/ui/progress-bar";
import { Button } from "../../../components/ui/visual-language/button";
import { hasDiskStorage } from "../../../lib/disk-storage";
import { backendAppState } from "../../../lib/engine-runtime";
import { getLogger } from "../../../lib/logger";
import type { OpenShowfileSelection } from "../../../lib/showfile-actions";
import {
  currentShowfileName,
  normalizedShowfileName,
} from "../../../lib/showfile-loading";
import {
  type ShowfileValidation,
  type ShowfileValidationProgress,
  validateShowfile,
} from "../../../lib/showfile-validation";
import { runtimeCapabilities } from "../../../state/appStores";
import { AppState } from "../../../types";
import { diskSpaceLabel } from "../model/showfile-discovery";
import {
  assetProblemLabel,
  assetProblemsTitle,
  MAX_LISTED_ASSET_PROBLEMS,
  unopenableSaveMessage,
  unopenableSaveTitle,
  validationTargetForSelection,
} from "../model/showfile-open-validation";

const log = getLogger(import.meta.url);

/** How long a validation may run before its progress is shown, so quick validations do not flash. */
const PROGRESS_DELAY_MS = 300;

/** A validation that is running, for the progress dialog. */
interface RunningValidation {
  showName: string;
  progress: ShowfileValidationProgress | null;
  /** Stops waiting for the validation: `skip` opens the show without it, `cancel` opens nothing. */
  stop: (how: ValidationStop) => void;
}

/** How the operator ended a running validation before it finished. */
type ValidationStop = "skip" | "cancel";

/** A finding the operator has to answer, with the function that takes the answer. */
interface ValidationQuestion {
  /** What the question is about: a save that cannot be opened, or missing or changed assets. */
  kind: "unopenable" | "assets";
  showName: string;
  validation: ShowfileValidation;
  /** Whether the draft was what the operator chose to open. */
  draftChosen: boolean;
  answer: (answer: ValidationAnswer) => void;
}

/**
 * What the operator picked: open what was validated, open the save before it, open the draft,
 * go back to the show that is open, or cancel to choose something else.
 */
type ValidationAnswer = "open" | "earlier-save" | "draft" | "return" | "cancel";

const [runningValidation, setRunningValidation] =
  createSignal<RunningValidation | null>(null);
const [question, setQuestion] = createSignal<ValidationQuestion | null>(null);

/** Whether a selection is being validated or waits for the operator's answer. */
let confirming = false;

/** Shows a finding and resolves with the operator's answer. */
function ask(
  kind: ValidationQuestion["kind"],
  showName: string,
  validation: ShowfileValidation,
  draftChosen: boolean,
): Promise<ValidationAnswer> {
  return new Promise((resolve) => {
    setQuestion({
      kind,
      showName,
      validation,
      draftChosen,
      answer: (answer) => {
        setQuestion(null);
        resolve(answer);
      },
    });
  });
}

/**
 * Runs one validation with its progress shown once it has taken a moment. Resolves with what
 * was found, with `null` when the selection has nothing to validate, or with how the operator
 * stopped it from the progress dialog.
 */
async function runValidation(
  selection: OpenShowfileSelection,
): Promise<
  { showName: string; validation: ShowfileValidation } | ValidationStop | null
> {
  const target = validationTargetForSelection(selection);
  if (!target || !hasDiskStorage(runtimeCapabilities.get())) return null;
  let latest: ShowfileValidationProgress | null = null;
  let shown = false;
  let stopped: ValidationStop | null = null;
  const request = new AbortController();
  /** Records how the operator stopped the validation and ends its request. */
  const stop = (how: ValidationStop) => {
    stopped = how;
    request.abort();
  };
  const timer = setTimeout(() => {
    shown = true;
    setRunningValidation({ showName: target.name, progress: latest, stop });
  }, PROGRESS_DELAY_MS);
  try {
    const validation = await validateShowfile(
      target,
      (progress) => {
        latest = progress;
        if (shown) {
          setRunningValidation({ showName: target.name, progress, stop });
        }
      },
      request.signal,
    );
    return { showName: target.name, validation };
  } catch (error) {
    if (stopped) return stopped;
    throw error;
  } finally {
    clearTimeout(timer);
    setRunningValidation(null);
  }
}

/**
 * Validates the stored files of the show a selection is about to open, and asks the operator what
 * to do when the save cannot be opened or assets are missing or changed. Resolves with the
 * selection to open, which is another save or the draft when the operator picked one, or with
 * `null` when nothing should open. `onReturnToShow` runs when the operator chose to go back to
 * the show that is open, so the caller can close the list the selection came from.
 *
 * A validation that cannot run does not keep a show from opening: opening reports its own errors.
 * The operator can also stop a long validation, to open the show without it or to open nothing.
 * Only one selection is settled at a time: a call made while another is running resolves with
 * `null`.
 */
export async function confirmShowfileOpen(
  selection: OpenShowfileSelection,
  onReturnToShow?: () => void,
): Promise<OpenShowfileSelection | null> {
  // The progress and the questions are shown one at a time, so a second click while one
  // selection is being settled opens nothing.
  if (confirming) return null;
  confirming = true;
  try {
    return await settleSelection(selection, onReturnToShow);
  } finally {
    confirming = false;
  }
}

/**
 * Validates one selection and asks the operator about what was found. When the operator picks
 * the draft or the save before it, that choice is validated the same way.
 */
async function settleSelection(
  selection: OpenShowfileSelection,
  onReturnToShow?: () => void,
): Promise<OpenShowfileSelection | null> {
  let result: Awaited<ReturnType<typeof runValidation>>;
  try {
    result = await runValidation(selection);
  } catch (error) {
    log.warn("could not validate the show before opening it", error);
    return selection;
  }
  if (!result || result === "skip") return selection;
  if (result === "cancel") return null;
  if (selection.type === "new") return selection;
  const { showName, validation } = result;
  const draftChosen = selection.type === "draft";

  /** Returns what opens for an answer that picks something else than the selection. */
  const otherChoice = (
    answer: ValidationAnswer,
  ): Promise<OpenShowfileSelection | null> | null => {
    if (answer === "draft") {
      return settleSelection(
        { id: selection.id, type: "draft", showfileName: showName },
        onReturnToShow,
      );
    }
    if (answer === "earlier-save" && validation.earlier_save) {
      return settleSelection(
        {
          type: "revision",
          id: selection.id,
          showfileName: showName,
          revisionName: validation.earlier_save.revision,
        },
        onReturnToShow,
      );
    }
    if (answer === "return") onReturnToShow?.();
    return null;
  };

  if (validation.save !== "ok") {
    return otherChoice(
      await ask("unopenable", showName, validation, draftChosen),
    );
  }
  if (validation.asset_problems.length > 0) {
    const answer = await ask("assets", showName, validation, draftChosen);
    if (answer !== "open") return null;
  }
  return selection;
}

/** Returns the name of the show the backend has open, if any. */
function openShowName(): string | null {
  if (backendAppState() !== AppState.Ready) return null;
  return normalizedShowfileName(currentShowfileName.get());
}

/**
 * Renders the progress of a running validation and the messages for what a validation found. Mounted
 * once for the whole app, so every way of opening a show shares it.
 */
export function ShowfileOpenValidationHost() {
  /** The open question when its save cannot be opened. */
  const unopenable = () => {
    const current = question();
    return current && current.kind !== "assets" ? current : null;
  };
  /**
   * The answer that opens the save before the one that cannot be opened, when there is one.
   */
  const priorSaveAnswer = (): ValidationAnswer | null => {
    const current = unopenable();
    if (!current) return null;
    return current.validation.earlier_save ? "earlier-save" : null;
  };
  /** The open question when the save opens but assets are missing or changed. */
  const assetProblems = () => {
    const current = question();
    return current?.kind === "assets" ? current : null;
  };

  return (
    <>
      <Dialog
        kind="required"
        isOpen={runningValidation() !== null}
        title={`Validating ${runningValidation()?.showName ?? "the show"}`}
        class="max-w-[420px]"
      >
        <DialogBody
          class="space-y-2 text-sm text-neutral-300"
          data-testid="showfile-validation-progress"
        >
          <p>Validating the show's files before it opens.</p>
          <ProgressBar
            label="File validation progress"
            value={runningValidation()?.progress?.bytes_done}
            max={runningValidation()?.progress?.bytes_total || null}
          />
          <Show when={runningValidation()?.progress}>
            {(progress) => (
              <p class="text-xs text-neutral-400">
                {diskSpaceLabel(progress().bytes_done)} of{" "}
                {diskSpaceLabel(progress().bytes_total)}
              </p>
            )}
          </Show>
        </DialogBody>
        <DialogFooter>
          <Button
            type="button"
            onClick={() => runningValidation()?.stop("cancel")}
          >
            Cancel
          </Button>
          <Button
            type="button"
            onClick={() => runningValidation()?.stop("skip")}
          >
            Open anyway
          </Button>
        </DialogFooter>
      </Dialog>

      <Dialog
        kind="task"
        isOpen={unopenable() !== null}
        title={(() => {
          const current = unopenable();
          return current
            ? unopenableSaveTitle(current.showName, current.validation)
            : "";
        })()}
        onDismiss={() => unopenable()?.answer("cancel")}
        class="max-w-[560px]"
        blockBackgroundKeys
      >
        <DialogBody
          class="space-y-3 text-sm text-neutral-200"
          data-testid="showfile-validation-unopenable"
        >
          <Show when={unopenable()}>
            {(current) => (
              <For
                each={unopenableSaveMessage(
                  current().showName,
                  current().validation,
                  openShowName(),
                  Date.now(),
                )}
              >
                {(paragraph) => <p>{paragraph}</p>}
              </For>
            )}
          </Show>
        </DialogBody>
        <DialogFooter>
          <Show when={openShowName() !== null}>
            <Button
              type="button"
              class="mr-auto"
              onClick={() => unopenable()?.answer("return")}
            >
              Return to current show
            </Button>
          </Show>
          <Button type="button" onClick={() => unopenable()?.answer("cancel")}>
            Choose another
          </Button>
          <Show
            when={
              unopenable()?.validation.has_draft && !unopenable()?.draftChosen
            }
          >
            <Button type="button" onClick={() => unopenable()?.answer("draft")}>
              Open draft
            </Button>
          </Show>
          <Show when={priorSaveAnswer()}>
            {(answer) => (
              <Button
                type="button"
                variant="primary"
                onClick={() => unopenable()?.answer(answer())}
              >
                Open prior save
              </Button>
            )}
          </Show>
        </DialogFooter>
      </Dialog>

      <Dialog
        kind="task"
        isOpen={assetProblems() !== null}
        title={(() => {
          const current = assetProblems();
          return current
            ? assetProblemsTitle(
                current.showName,
                current.validation.asset_problems.length,
              )
            : "";
        })()}
        onDismiss={() => assetProblems()?.answer("cancel")}
        onSubmit={() => assetProblems()?.answer("open")}
        class="max-w-[560px]"
        blockBackgroundKeys
      >
        <DialogBody
          class="space-y-3 text-sm text-neutral-200"
          data-testid="showfile-validation-assets"
        >
          <Show when={assetProblems()}>
            {(current) => (
              <>
                <ul class="list-disc space-y-1 pl-5 break-all">
                  <For
                    each={current().validation.asset_problems.slice(
                      0,
                      MAX_LISTED_ASSET_PROBLEMS,
                    )}
                  >
                    {(problem) => <li>{assetProblemLabel(problem)}</li>}
                  </For>
                  <Show
                    when={
                      current().validation.asset_problems.length >
                      MAX_LISTED_ASSET_PROBLEMS
                    }
                  >
                    <li>
                      and{" "}
                      {current().validation.asset_problems.length -
                        MAX_LISTED_ASSET_PROBLEMS}{" "}
                      more
                    </li>
                  </Show>
                </ul>
                <p class="text-neutral-300">
                  You can open the show anyway and replace these files. What
                  uses them will not work until you do.
                </p>
              </>
            )}
          </Show>
        </DialogBody>
        <DialogFooter>
          <DialogCancelButton />
          <Button
            type="button"
            variant="primary"
            onClick={() => assetProblems()?.answer("open")}
          >
            Open anyway
          </Button>
        </DialogFooter>
      </Dialog>
    </>
  );
}
