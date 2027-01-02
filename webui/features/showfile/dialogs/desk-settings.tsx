// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal, Show } from "solid-js";
import { Alert } from "../../../components/ui/alert";
import {
  Dialog,
  DialogBody,
  DialogCancelButton,
  DialogFooter,
} from "../../../components/ui/dialog";
import { Input } from "../../../components/ui/form-controls";
import { Button } from "../../../components/ui/visual-language/button";
import { getBackendUrl } from "../../../lib/api";
import { backendAppState } from "../../../lib/engine-runtime";
import { setShowfileFolderAndAwait } from "../../../lib/showfile-actions";
import { AppState } from "../../../types";

interface FolderSettings {
  path: string | null;
  overridden: boolean;
  error: string | null;
}

/** Opens the same desk preference from show selection and the running show. */
export function DeskSettingsButton() {
  const [open, setOpen] = createSignal(false);
  const [folder, setFolder] = createSignal<FolderSettings>();
  const [path, setPath] = createSignal("");
  const [error, setError] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  let request: AbortController | undefined;

  /** Only an idle desk can switch libraries. The engine rechecks this on submission. */
  const editable = () =>
    folder() &&
    !folder()?.overridden &&
    backendAppState() === AppState.Initialized;

  /** Ask the host for its path even if the show list failed to load. */
  const showSettings = async () => {
    const controller = new AbortController();
    request = controller;
    setOpen(true);
    setFolder(undefined);
    setError("");
    try {
      const response = await fetch(`${getBackendUrl()}/api/showfiles/folder`, {
        signal: controller.signal,
      });
      if (!response.ok)
        throw new Error(`Cannot read Desk Settings (HTTP ${response.status}).`);
      const settings = (await response.json()) as FolderSettings;
      if (controller.signal.aborted) return;
      setFolder(settings);
      setPath(settings.path ?? "");
      setError(settings.error ?? "");
    } catch (caught) {
      if (!controller.signal.aborted)
        setError(
          caught instanceof Error
            ? caught.message
            : "Cannot read Desk Settings.",
        );
    }
  };

  /** Discard unsaved edits and ignore any outstanding host response. */
  const close = () => {
    request?.abort();
    setOpen(false);
  };

  /** Keep edits visible until the host accepts the folder and notifies all pickers. */
  const save = async (value: string) => {
    if (!editable() || saving()) return;
    setSaving(true);
    try {
      await setShowfileFolderAndAwait(value);
      close();
    } catch (caught) {
      setError(
        caught instanceof Error
          ? caught.message
          : "Cannot change the showfile folder.",
      );
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <Button type="button" onClick={() => void showSettings()}>
        Desk Settings
      </Button>
      <Dialog
        kind="task"
        title="Desk Settings"
        isOpen={open()}
        onDismiss={close}
        busy={saving()}
        onSubmit={() => {
          if (path()) void save(path());
        }}
        class="max-w-xl"
      >
        <DialogBody class="space-y-3 text-sm">
          <Show
            when={folder()}
            fallback={<Show when={!error()}>Reading desk settings…</Show>}
          >
            <label class="block space-y-2">
              <span>Showfile folder</span>
              <Input
                class="w-full"
                type="text"
                value={path()}
                readOnly={!editable()}
                disabled={saving()}
                onInput={(event) => {
                  setPath(event.currentTarget.value);
                  setError("");
                }}
              />
            </label>
            <p class="text-neutral-300">
              {folder()?.overridden
                ? "To change this folder, set NIGHTFALL_SHOWFILES_DIR on the engine host and restart Nightfall."
                : editable()
                  ? "Enter the full path to an existing folder on the engine host. Changing folders leaves existing shows in place."
                  : "Close the current show before changing the showfile folder."}
            </p>
          </Show>
          <Show when={error()}>
            <Alert variant="caution" role="alert">
              {error()}
            </Alert>
          </Show>
        </DialogBody>
        <DialogFooter>
          <Show when={editable()}>
            <Button
              type="button"
              disabled={saving()}
              onClick={() => void save("")}
            >
              Use default
            </Button>
          </Show>
          <DialogCancelButton disabled={saving()} />
          <Show when={editable()}>
            <Button
              variant="primary"
              type="button"
              disabled={saving() || !path()}
              onClick={() => void save(path())}
            >
              Use folder
            </Button>
          </Show>
        </DialogFooter>
      </Dialog>
    </>
  );
}
