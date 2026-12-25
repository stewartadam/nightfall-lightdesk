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
  checkShowfile,
  type ShowfileCheck,
  type ShowfileCheckProgress,
} from "../../../lib/showfile-check";
import {
  currentShowfileName,
  normalizedShowfileName,
} from "../../../lib/showfile-loading";
import { runtimeCapabilities } from "../../../state/appStores";
import { AppState } from "../../../types";
import { diskSpaceLabel } from "../model/showfile-discovery";
import {
  checkTargetForSelection,
  MAX_LISTED_MEDIA_PROBLEMS,
  mediaProblemLabel,
  mediaProblemsTitle,
  unopenableSaveMessage,
  unopenableSaveTitle,
  unreadableLatestSaveMessage,
} from "../model/showfile-open-check";

const log = getLogger(import.meta.url);

/** How long a check may run before its progress is shown, so quick checks do not flash. */
const PROGRESS_DELAY_MS = 300;

/** A check that is running, for the progress dialog. */
interface RunningCheck {
  showName: string;
  progress: ShowfileCheckProgress | null;
}

/** A finding the operator has to answer, with the function that takes the answer. */
interface CheckQuestion {
  /**
   * What the question is about: a save that cannot be opened, a latest save that cannot be
   * read at all while the save before it can, or media that is missing or changed.
   */
  kind: "unopenable" | "unreadable-latest" | "media";
  showName: string;
  check: ShowfileCheck;
  /** Whether the draft was what the operator chose to open. */
  draftChosen: boolean;
  answer: (answer: CheckAnswer) => void;
}

/**
 * What the operator picked: open what was checked, open the save before it, open the draft,
 * go back to the show that is open, or cancel to choose something else.
 */
type CheckAnswer = "open" | "earlier-save" | "draft" | "return" | "cancel";

const [runningCheck, setRunningCheck] = createSignal<RunningCheck | null>(null);
const [question, setQuestion] = createSignal<CheckQuestion | null>(null);

/** Shows a finding and resolves with the operator's answer. */
function ask(
  kind: CheckQuestion["kind"],
  showName: string,
  check: ShowfileCheck,
  draftChosen: boolean,
): Promise<CheckAnswer> {
  return new Promise((resolve) => {
    setQuestion({
      kind,
      showName,
      check,
      draftChosen,
      answer: (answer) => {
        setQuestion(null);
        resolve(answer);
      },
    });
  });
}

/** Runs one check with its progress shown once it has taken a moment. */
async function runCheck(
  selection: OpenShowfileSelection,
): Promise<{ showName: string; check: ShowfileCheck } | null> {
  const target = checkTargetForSelection(selection);
  if (!target || !hasDiskStorage(runtimeCapabilities.get())) return null;
  let latest: ShowfileCheckProgress | null = null;
  let shown = false;
  const timer = setTimeout(() => {
    shown = true;
    setRunningCheck({ showName: target.name, progress: latest });
  }, PROGRESS_DELAY_MS);
  try {
    const check = await checkShowfile(target, (progress) => {
      latest = progress;
      if (shown) setRunningCheck({ showName: target.name, progress });
    });
    return { showName: target.name, check };
  } finally {
    clearTimeout(timer);
    setRunningCheck(null);
  }
}

/**
 * Checks the stored files of the show a selection is about to open, and asks the operator what
 * to do when the save cannot be opened or media is missing or changed. Resolves with the
 * selection to open, which is another save or the draft when the operator picked one, or with
 * `null` when nothing should open. `onReturnToShow` runs when the operator chose to go back to
 * the show that is open, so the caller can close the list the selection came from.
 *
 * A check that cannot run does not keep a show from opening: opening reports its own errors.
 */
export async function confirmShowfileOpen(
  selection: OpenShowfileSelection,
  onReturnToShow?: () => void,
): Promise<OpenShowfileSelection | null> {
  let result: Awaited<ReturnType<typeof runCheck>>;
  try {
    result = await runCheck(selection);
  } catch (error) {
    log.warn("could not check the show before opening it", error);
    return selection;
  }
  if (!result) return selection;
  const { showName, check } = result;
  const draftChosen = selection.type === "draft";

  /** Returns what opens for an answer that picks something else than the selection. */
  const otherChoice = (
    answer: CheckAnswer,
  ): Promise<OpenShowfileSelection | null> | null => {
    if (answer === "draft") {
      return confirmShowfileOpen(
        { type: "draft", showfileName: showName },
        onReturnToShow,
      );
    }
    if (answer === "earlier-save" && check.earlierSave) {
      return confirmShowfileOpen(
        {
          type: "revision",
          showfileName: showName,
          revisionName: check.earlierSave.revision,
        },
        onReturnToShow,
      );
    }
    if (answer === "return") onReturnToShow?.();
    return null;
  };

  if (check.save !== "ok") {
    return otherChoice(await ask("unopenable", showName, check, draftChosen));
  }
  // The save that was checked is the newest one that can be read. When a later save exists
  // that cannot, the operator has to know before that older state opens.
  if (check.unreadableNewerSave && selection.type === "showfile") {
    const answer = await ask("unreadable-latest", showName, check, false);
    if (answer !== "open") return otherChoice(answer);
  }
  if (check.media.length > 0) {
    const answer = await ask("media", showName, check, draftChosen);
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
 * Renders the progress of a running check and the messages for what a check found. Mounted
 * once for the whole app, so every way of opening a show shares it.
 */
export function ShowfileOpenCheckHost() {
  /** The open question when its save cannot be opened. */
  const unopenable = () => {
    const current = question();
    return current && current.kind !== "media" ? current : null;
  };
  /**
   * The answer that opens the save the open question offers instead: the checked save itself
   * when only a later one is unreadable, and the save before it otherwise.
   */
  const priorSaveAnswer = (): CheckAnswer | null => {
    const current = unopenable();
    if (!current) return null;
    if (current.kind === "unreadable-latest") return "open";
    return current.check.earlierSave ? "earlier-save" : null;
  };
  /** The open question when the save opens but media is missing or changed. */
  const mediaProblems = () => {
    const current = question();
    return current?.kind === "media" ? current : null;
  };

  return (
    <>
      <Dialog
        kind="required"
        isOpen={runningCheck() !== null}
        title={`Checking ${runningCheck()?.showName ?? "the show"}`}
        class="max-w-[420px]"
      >
        <DialogBody
          class="space-y-2 text-sm text-neutral-300"
          data-testid="showfile-check-progress"
        >
          <p>Checking the show's media before it opens.</p>
          <ProgressBar
            label="Media check progress"
            value={runningCheck()?.progress?.bytesDone}
            max={runningCheck()?.progress?.bytesTotal || null}
          />
          <Show when={runningCheck()?.progress}>
            {(progress) => (
              <p class="text-xs text-neutral-400">
                {diskSpaceLabel(progress().bytesDone)} of{" "}
                {diskSpaceLabel(progress().bytesTotal)}
              </p>
            )}
          </Show>
        </DialogBody>
      </Dialog>

      <Dialog
        kind="task"
        isOpen={unopenable() !== null}
        title={(() => {
          const current = unopenable();
          return current
            ? unopenableSaveTitle(current.showName, current.check)
            : "";
        })()}
        onDismiss={() => unopenable()?.answer("cancel")}
        class="max-w-[560px]"
        blockBackgroundKeys
      >
        <DialogBody
          class="text-sm text-neutral-200"
          data-testid="showfile-check-unopenable"
        >
          <Show when={unopenable()}>
            {(current) => (
              <p>
                {(current().kind === "unreadable-latest"
                  ? unreadableLatestSaveMessage
                  : unopenableSaveMessage)(
                  current().showName,
                  current().check,
                  openShowName(),
                  Date.now(),
                )}
              </p>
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
            when={unopenable()?.check.hasDraft && !unopenable()?.draftChosen}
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
        isOpen={mediaProblems() !== null}
        title={(() => {
          const current = mediaProblems();
          return current
            ? mediaProblemsTitle(current.showName, current.check.media.length)
            : "";
        })()}
        onDismiss={() => mediaProblems()?.answer("cancel")}
        onSubmit={() => mediaProblems()?.answer("open")}
        class="max-w-[560px]"
        blockBackgroundKeys
      >
        <DialogBody
          class="space-y-3 text-sm text-neutral-200"
          data-testid="showfile-check-media"
        >
          <Show when={mediaProblems()}>
            {(current) => (
              <>
                <ul class="list-disc space-y-1 pl-5 break-all">
                  <For
                    each={current().check.media.slice(
                      0,
                      MAX_LISTED_MEDIA_PROBLEMS,
                    )}
                  >
                    {(problem) => <li>{mediaProblemLabel(problem)}</li>}
                  </For>
                  <Show
                    when={
                      current().check.media.length > MAX_LISTED_MEDIA_PROBLEMS
                    }
                  >
                    <li>
                      and{" "}
                      {current().check.media.length - MAX_LISTED_MEDIA_PROBLEMS}{" "}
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
            onClick={() => mediaProblems()?.answer("open")}
          >
            Open anyway
          </Button>
        </DialogFooter>
      </Dialog>
    </>
  );
}
