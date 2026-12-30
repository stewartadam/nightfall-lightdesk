// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal, type JSX, onCleanup } from "solid-js";
import { createEffect } from "../../lib/solid-compat";
import {
  Dialog,
  DialogBody,
  DialogCancelButton,
  DialogFooter,
} from "../ui/dialog";
import { Button } from "../ui/visual-language/button";

interface DeleteConfirmModalProps {
  isOpen: boolean;
  title: string;
  message: JSX.Element;
  confirmLabel?: string;
  /**
   * Focuses Cancel instead of the confirm button, so a stray Enter keeps what
   * would be lost. Use it where the deletion cannot be undone.
   */
  focusCancel?: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}

/** Tags the backdrop for tests and keeps legacy overlay keyboard handling off it. */
const backdropAttributes = {
  "data-modal-kind": "delete-confirm",
  tabIndex: -1,
  "data-hs-overlay-keyboard": "false",
};

/**
 * Asks the user to confirm a destructive action, focusing the confirm button (or
 * Cancel with `focusCancel`) once the dialog fades in.
 */
export default function DeleteConfirmModal(props: DeleteConfirmModalProps) {
  const [isEntered, setIsEntered] = createSignal(false);
  let enterAnimationFrame: number | null = null;
  let confirmButtonRef: HTMLButtonElement | undefined;
  let cancelButtonRef: HTMLButtonElement | undefined;

  /** Restarts the fade-in on open and focuses the default button once it has entered. */
  createEffect(
    () => props.isOpen,
    (isOpen) => {
      setIsEntered(false);
      if (!isOpen) {
        if (enterAnimationFrame !== null) {
          cancelAnimationFrame(enterAnimationFrame);
          enterAnimationFrame = null;
        }
        return;
      }
      enterAnimationFrame = requestAnimationFrame(() => {
        setIsEntered(true);
        (props.focusCancel ? cancelButtonRef : confirmButtonRef)?.focus();
        enterAnimationFrame = null;
      });
    },
  );

  onCleanup(() => {
    if (enterAnimationFrame !== null) {
      cancelAnimationFrame(enterAnimationFrame);
    }
  });

  return (
    <Dialog
      kind="task"
      isOpen={props.isOpen}
      title={props.title}
      onDismiss={props.onCancel}
      class={`max-w-lg transition-opacity duration-150 ${isEntered() ? "opacity-100" : "opacity-0"}`}
      backdropProps={backdropAttributes}
      blockBackgroundKeys
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          props.onConfirm();
        }}
      >
        <DialogBody class="overflow-y-auto">
          <div class="text-neutral-200">{props.message}</div>
        </DialogBody>
        <DialogFooter>
          <DialogCancelButton
            ref={cancelButtonRef}
            autofocus={props.focusCancel}
          />
          <Button variant="danger" ref={confirmButtonRef} type="submit">
            {props.confirmLabel ?? "Delete"}
          </Button>
        </DialogFooter>
      </form>
    </Dialog>
  );
}
