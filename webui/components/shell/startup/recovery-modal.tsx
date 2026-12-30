// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { FolderOpenIcon } from "@squidlab/phosphor-solid/folder-open";
import { Show } from "solid-js";
import type { StartupDraftRecovery } from "../../../lib/showfile-startup";
import { createEffect } from "../../../lib/solid-compat";
import { Alert } from "../../ui/alert";
import { Dialog, DialogBody, DialogFooter } from "../../ui/dialog";
import { Button } from "../../ui/visual-language/button";

const RECOVERY_DATE_FORMAT = new Intl.DateTimeFormat(undefined, {
  dateStyle: "medium",
  timeStyle: "short",
});

interface ShowfileDraftRecoveryModalProps {
  draft: StartupDraftRecovery | null;
  error: string | null;
  onLoadDraft: () => void;
  onKeepSaved: () => void;
  onManageShowfiles: () => void;
  disabled: boolean;
}

/** Renders the startup prompt for a recoverable showfile draft. */
export function ShowfileDraftRecoveryModal(
  props: ShowfileDraftRecoveryModalProps,
) {
  let focusFrameId: number | undefined;
  let loadDraftButtonRef: HTMLButtonElement | undefined;
  let keepSavedButtonRef: HTMLButtonElement | undefined;

  /** Loads the draft, or keeps the saved copy when no draft exists, as the prompt's Enter action. */
  const submitDefaultAction = () => {
    if (props.disabled || !props.draft) return;
    if (props.draft.hasDraft) props.onLoadDraft();
    else if (props.draft.hasSavedSnapshot) props.onKeepSaved();
  };

  /** Focuses the default action when the recovery prompt becomes visible. */
  createEffect(
    () => (props.disabled ? undefined : props.draft),
    (draft) => {
      if (!draft) return;
      focusFrameId = requestAnimationFrame(() => {
        (props.draft?.hasDraft
          ? loadDraftButtonRef
          : keepSavedButtonRef
        )?.focus();
        focusFrameId = undefined;
      });
      return () => {
        if (focusFrameId !== undefined) {
          cancelAnimationFrame(focusFrameId);
          focusFrameId = undefined;
        }
      };
    },
  );

  return (
    <Dialog
      kind="required"
      isOpen={props.draft !== null}
      title="Resume your work?"
      label={`Resume your work on ${props.draft?.showfileName}?`}
      onSubmit={submitDefaultAction}
      class="max-w-[512px]"
    >
      <Show when={props.draft}>
        {(draft) => (
          <>
            <DialogBody class="space-y-3 text-sm text-neutral-300">
              <p>
                <span class="font-semibold text-neutral-100 [overflow-wrap:anywhere]">
                  {draft().showfileName}
                </span>{" "}
                <Show when={draft().hasDraft && draft().hasSavedSnapshot}>
                  has unsaved edits. <strong>Load Draft</strong> restores them.{" "}
                  <strong>Keep Saved</strong> discards them only if the saved
                  show opens.
                </Show>
                <Show when={!draft().hasSavedSnapshot}>
                  has a draft but no saved version.
                </Show>
                <Show when={!draft().hasDraft}>
                  has a saved version but no draft.
                </Show>
              </p>
              <Show when={props.error}>
                {(error) => (
                  <Alert variant="caution" density="compact" role="alert">
                    {error()}
                  </Alert>
                )}
              </Show>
              <dl class="grid grid-cols-[max-content_minmax(0,1fr)] gap-x-4 gap-y-2 text-xs text-neutral-500">
                <Show when={draft().savedModifiedMs}>
                  {(savedModifiedMs) => (
                    <>
                      <dt>Saved version</dt>
                      <dd class="m-0 tabular-nums">
                        {RECOVERY_DATE_FORMAT.format(
                          new Date(savedModifiedMs()),
                        )}
                      </dd>
                    </>
                  )}
                </Show>
                <Show when={draft().modifiedMs}>
                  {(modifiedMs) => (
                    <>
                      <dt>Draft</dt>
                      <dd class="m-0 tabular-nums">
                        {RECOVERY_DATE_FORMAT.format(new Date(modifiedMs()))}
                      </dd>
                    </>
                  )}
                </Show>
              </dl>
            </DialogBody>
            <form
              onSubmit={(event) => {
                // The choice is handled here, and the prompt can stay up while the show's
                // files are checked, so the browser must not submit the form and reload.
                event.preventDefault();
                submitDefaultAction();
              }}
            >
              <DialogFooter style={{ "justify-content": "space-between" }}>
                <Button
                  size="compact"
                  type="button"
                  class="items-center gap-1.5"
                  disabled={props.disabled}
                  onClick={props.onManageShowfiles}
                >
                  <FolderOpenIcon class="size-4" aria-hidden />
                  <span>Manage showfiles</span>
                </Button>
                <div class="flex items-center justify-end gap-x-2">
                  <Button
                    size="compact"
                    type="button"
                    variant={draft().hasDraft ? "secondary" : "primary"}
                    ref={keepSavedButtonRef}
                    disabled={props.disabled || !draft().hasSavedSnapshot}
                    onClick={props.onKeepSaved}
                  >
                    Keep Saved
                  </Button>
                  <Button
                    size="compact"
                    variant={draft().hasDraft ? "primary" : "secondary"}
                    ref={loadDraftButtonRef}
                    type="submit"
                    disabled={props.disabled || !draft().hasDraft}
                  >
                    Load Draft
                  </Button>
                </div>
              </DialogFooter>
            </form>
          </>
        )}
      </Show>
    </Dialog>
  );
}
