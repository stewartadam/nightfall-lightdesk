// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { ArrowCounterClockwiseIcon } from "@squidlab/phosphor-solid/arrow-counter-clockwise";
import { CaretDownIcon } from "@squidlab/phosphor-solid/caret-down";
import { CaretRightIcon } from "@squidlab/phosphor-solid/caret-right";
import { CopyIcon } from "@squidlab/phosphor-solid/copy";
import { FilePlusIcon } from "@squidlab/phosphor-solid/file-plus";
import { FolderOpenIcon } from "@squidlab/phosphor-solid/folder-open";
import { TrashIcon } from "@squidlab/phosphor-solid/trash";
import {
  type Component,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";
import { Dynamic } from "solid-js/web";
import { Alert } from "../../../components/ui/alert";
import { Badge } from "../../../components/ui/badge";
import {
  Dialog,
  DialogBody,
  DialogCancelButton,
  DialogFooter,
} from "../../../components/ui/dialog";
import { EmptyState } from "../../../components/ui/empty-state";
import { Input } from "../../../components/ui/form-controls";
import { SearchPickerOption } from "../../../components/ui/search-picker";
import Tooltip from "../../../components/ui/tooltip";
import { Button } from "../../../components/ui/visual-language/button";
import DeleteConfirmModal from "../../../components/widgets/delete-confirm-dialog";
import { getBackendUrl } from "../../../lib/api";
import { writeClipboardText } from "../../../lib/clipboard";
import { CommandFailedError } from "../../../lib/command-result";
import { getLogger } from "../../../lib/logger";
import {
  deleteShowfileAndAwait,
  emptyShowfileTrashAndAwait,
  type OpenShowfileSelection,
  promptForNewShowfile,
  repairShowfile,
  restoreDeletedShowfileAndAwait,
} from "../../../lib/showfile-actions";
import { currentShowfileId } from "../../../lib/showfile-loading";
import { createEffect } from "../../../lib/solid-compat";
import { useStore } from "../../../lib/use-nanostore";
import { pushToast } from "../../../state/appStores";
import { FollowPrimarySection } from "../../io";
import {
  type AvailableShowfile,
  type AvailableShowfilesResponse,
  type DeletedShowfile,
  deletedShowfileLabel,
  deleteShowfileMessage,
  draftShowfileName,
  formatModifiedTime,
  hasSavedShowfileRevision,
  modifiedTimeMs,
  mostRecentlyUpdatedShowfileIds,
  newestDeletedShowfile,
  type PendingShowfileConversion,
  savedShowfileRevisionName,
  showfileGroupModifiedTimeMs,
  showfileLoadError,
  showfileRevisionPathLabel,
} from "../model/showfile-discovery";
import { ConvertShowfilesDialog } from "./convert-showfiles";
import { confirmShowfileOpen } from "./open-validation";

const log = getLogger(import.meta.url);

interface OpenShowfileModalProps {
  open: boolean;
  onClose: () => void;
  /** Whether a show must be chosen before the app is usable, so the dialog can't be closed. */
  required?: boolean;
  onOpen: (selection: OpenShowfileSelection) => Promise<void> | void;
  /** Called once this computer follows a primary chosen in the dialog. */
  onFollowed?: () => void;
}

/** Renders a copyable explanation that a discovered snapshot cannot be loaded. */
const ShowfileLoadErrorBadge: Component<{ error: string }> = (props) => {
  /** Copies the complete parser diagnostic and reports clipboard failures. */
  const copyError = async (event: MouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    try {
      await writeClipboardText(props.error);
      pushToast("success", "Copied showfile error");
    } catch (caught) {
      log.error("failed to copy showfile load error", caught);
      pushToast("error", "Could not copy showfile error");
    }
  };

  return (
    <Tooltip
      interactive
      content={() => (
        <span class="flex max-w-[min(36rem,calc(100vw-2rem))] items-start gap-2 whitespace-normal text-left normal-case">
          <span class="select-text break-words font-mono leading-relaxed">
            {props.error}
          </span>
          <Button
            size="icon"
            variant="subtle"
            type="button"
            aria-label="Copy showfile error"
            onClick={(event) => void copyError(event)}
          >
            <CopyIcon class="size-3.5" aria-hidden />
          </Button>
        </span>
      )}
    >
      <Button
        size="compact"
        variant="danger"
        type="button"
        aria-label={`Copy showfile error: ${props.error}`}
        onClick={(event) => void copyError(event)}
      >
        Error
      </Button>
    </Tooltip>
  );
};

/** Render the available showfiles picker dialog. */
export function OpenShowfileModal(props: OpenShowfileModalProps) {
  const [showfiles, setShowfiles] = createSignal<AvailableShowfile[]>([]);
  const [expandedShowfiles, setExpandedShowfiles] = createSignal<Set<string>>(
    new Set(),
  );
  const [trash, setTrash] = createSignal<DeletedShowfile[]>([]);
  const [conversion, setConversion] =
    createSignal<PendingShowfileConversion | null>(null);
  const [isConvertPromptOpen, setConvertPromptOpen] = createSignal(false);
  const [pendingRestore, setPendingRestore] =
    createSignal<DeletedShowfile | null>(null);
  const [pendingDelete, setPendingDelete] =
    createSignal<AvailableShowfile | null>(null);
  const [isConfirmingEmptyTrash, setConfirmingEmptyTrash] = createSignal(false);
  const [isLoading, setIsLoading] = createSignal(false);
  const [error, setError] = createSignal<string | undefined>();
  const openId = useStore(currentShowfileId);
  const [repair, setRepair] = createSignal<AvailableShowfile | null>(null);
  const [repairName, setRepairName] = createSignal("");
  const [repairing, setRepairing] = createSignal(false);
  const [repairError, setRepairError] = createSignal("");
  /** Submit the exact location originally displayed and keep a rejected repair editable. */
  const confirmRepair = async () => {
    const show = repair();
    if (repairing() || !show?.folder || !repairName().trim()) return;
    const name = repairName().trim();
    if (
      showfiles().some(
        (entry) => entry.name.toLowerCase() === name.toLowerCase(),
      )
    ) {
      setRepairError(
        `A show named "${name}" already exists. Choose a different name.`,
      );
      return;
    }
    setRepairing(true);
    try {
      await repairShowfile({
        id: show.id,
        folder: show.folder,
        name,
        independent_copy: !!show.conflict,
      });
      setRepair(null);
      await loadShowfiles();
    } catch (error) {
      if (error instanceof CommandFailedError) return;
      setRepairError(
        error instanceof Error
          ? error.message
          : "Could not repair this folder.",
      );
    } finally {
      setRepairing(false);
    }
  };
  let abortController: AbortController | undefined;

  /** Fetch showfiles and recently deleted shows from the backend discovery endpoint. */
  const loadShowfiles = async () => {
    abortController?.abort();
    const controller = new AbortController();
    abortController = controller;
    setIsLoading(true);
    setError(undefined);

    try {
      const response = await fetch(`${getBackendUrl()}/api/showfiles`, {
        signal: controller.signal,
      });
      if (!response.ok) {
        throw new Error(`HTTP ${response.status}`);
      }

      const body = (await response.json()) as AvailableShowfilesResponse;
      setShowfiles(body.showfiles ?? []);
      setTrash(body.trash ?? []);
      setConversion(body.conversion ?? null);
      setExpandedShowfiles(new Set<string>());
    } catch (caught) {
      if (controller.signal.aborted) {
        return;
      }
      log.warn("failed to load available showfiles", caught);
      setShowfiles([]);
      setTrash([]);
      setConversion(null);
      setError("Could not load showfiles.");
    } finally {
      if (abortController === controller) {
        setIsLoading(false);
      }
    }
  };

  /** Refresh the available showfile list whenever the dialog opens. */
  createEffect(
    () => props.open,
    (open) => {
      if (!open) {
        abortController?.abort();
        return;
      }
      void loadShowfiles();
    },
  );

  onCleanup(() => abortController?.abort());

  /** Toggle the displayed backup revision list for one showfile. */
  const toggleExpanded = (name: string) => {
    setExpandedShowfiles((current) => {
      const next = new Set(current);
      if (next.has(name)) {
        next.delete(name);
      } else {
        next.add(name);
      }
      return next;
    });
  };

  /**
   * Validates the selected show's stored files, then sends what the operator settled on through
   * the load flow. The picker stays open when the validation ends with nothing to open.
   */
  const openSelection = async (selection: OpenShowfileSelection) => {
    try {
      const validated = await confirmShowfileOpen(selection, props.onClose);
      if (!validated) return;
      await props.onOpen(validated);
      props.onClose();
    } catch (caught) {
      log.warn("failed to open showfile selection", caught);
      setError(
        caught instanceof Error ? caught.message : "Could not open showfile.",
      );
    }
  };

  /** Returns whether a listed show is the one currently loaded by the backend. */
  const isOpenShowfile = (showfile: AvailableShowfile) =>
    openId() === showfile.id;

  /**
   * Reports a failed trash operation as a toast so the list stays usable, even from Undo.
   * A failure the backend reported is already shown by the shared command result handler.
   */
  const reportTrashError = (caught: unknown, fallback: string) => {
    log.warn(fallback, caught);
    if (caught instanceof CommandFailedError) return;
    pushToast("error", caught instanceof Error ? caught.message : fallback);
  };

  /** Restores a deleted show under `name` and refreshes the list so it reappears. */
  const restoreDeletedAs = async (entry: DeletedShowfile, name: string) => {
    try {
      await restoreDeletedShowfileAndAwait(
        entry.id,
        name === entry.name ? undefined : name,
      );
      pushToast("success", `Restored "${name}"`);
    } catch (caught) {
      reportTrashError(caught, "Could not restore showfile.");
      return;
    }
    await loadShowfiles();
  };

  /**
   * Restores a deleted show under its own name, or asks first when another show uses
   * that name now.
   */
  const restoreDeleted = async (entry: DeletedShowfile) => {
    if (entry.restore_name !== entry.name) {
      setPendingRestore(entry);
      return;
    }
    await restoreDeletedAs(entry, entry.name);
  };

  /** Restores the show the name prompt is about under the free name it offered. */
  const confirmRestoreAsFreeName = async () => {
    const entry = pendingRestore();
    setPendingRestore(null);
    if (entry) await restoreDeletedAs(entry, entry.restore_name);
  };

  /** Moves the confirmed show to the trash and offers an undo toast. */
  const confirmDelete = async () => {
    const showfile = pendingDelete();
    setPendingDelete(null);
    if (!showfile) return;
    try {
      await deleteShowfileAndAwait(showfile.id);
    } catch (caught) {
      reportTrashError(caught, "Could not delete showfile.");
      return;
    }
    await loadShowfiles();
    const entry = newestDeletedShowfile(trash(), showfile.id);
    pushToast(
      "success",
      `Moved "${showfile.name}" to Recently deleted`,
      undefined,
      entry
        ? [{ label: "Undo", onClick: () => void restoreDeleted(entry) }]
        : [],
    );
  };

  /** Permanently removes every deleted show after confirmation. */
  const confirmEmptyTrash = async () => {
    setConfirmingEmptyTrash(false);
    try {
      await emptyShowfileTrashAndAwait();
      pushToast("success", "Emptied Recently deleted");
    } catch (caught) {
      reportTrashError(caught, "Could not empty Recently deleted.");
      return;
    }
    await loadShowfiles();
  };

  /** Collect the name and initial content before starting a new showfile. */
  const openNewShowfile = async () => {
    const options = await promptForNewShowfile();
    if (!options) return;
    return openSelection({ type: "new", ...options });
  };

  /** Tracks the showfile groups with the newest known saved, draft, or revision update. */
  const mostRecentShowfiles = createMemo(() =>
    mostRecentlyUpdatedShowfileIds(
      showfiles().filter((show) => !show.conflict),
    ),
  );

  return (
    <>
      <Dialog
        kind={props.required ? "required" : "info"}
        isOpen={props.open}
        usePortal={false}
        title="Showfiles"
        label="Open Showfile"
        closeLabel="Close open showfile dialog"
        class="max-w-2xl"
        onDismiss={props.onClose}
        headerActions={
          <Button
            type="button"
            aria-label="New showfile"
            onClick={() => void openNewShowfile()}
          >
            <FilePlusIcon class="size-4" aria-hidden />
            <span>New Show</span>
          </Button>
        }
      >
        <DialogBody class="max-h-[60vh] overflow-y-auto">
          <Show when={isLoading()}>
            <EmptyState variant="dashed" loading title="Loading showfiles..." />
          </Show>

          <Show when={!isLoading() && error()}>
            {(message) => (
              <Alert variant="caution" role="alert">
                <p>{message()}</p>
                <Button
                  variant="danger"
                  type="button"
                  onClick={() => void loadShowfiles()}
                >
                  Retry
                </Button>
              </Alert>
            )}
          </Show>

          <Show when={!isLoading() && !error() && conversion()}>
            {(pending) => (
              <Alert
                variant="important"
                density="compact"
                class="mb-3"
                data-testid="showfiles-need-conversion"
              >
                <p>
                  {pending().shows === 1
                    ? "1 show from an earlier version is not listed until it is converted."
                    : `${pending().shows} shows from an earlier version are not listed until they are converted.`}
                </p>
                <Button
                  size="compact"
                  type="button"
                  onClick={() => setConvertPromptOpen(true)}
                >
                  Convert
                </Button>
              </Alert>
            )}
          </Show>

          <Show when={!isLoading() && !error() && showfiles().length === 0}>
            <EmptyState variant="dashed" title="No showfiles found." />
          </Show>

          <Show when={!isLoading() && !error() && showfiles().length > 0}>
            <div class="overflow-hidden rounded border border-gray-700">
              <For each={showfiles()}>
                {(showfile) => (
                  <div class="border-t border-gray-800 first:border-t-0">
                    <div class="group flex w-full items-stretch hover:bg-gray-800 focus-within:bg-gray-800">
                      <Show
                        when={!showfile.conflict}
                        fallback={
                          <div class="flex min-w-0 flex-1 flex-col gap-1 px-4 py-3">
                            <span class="text-sm font-semibold text-gray-100">
                              {showfile.name}
                            </span>
                            <span class="break-all text-xs text-gray-400">
                              {showfile.folder}
                            </span>
                            <span class="text-xs text-amber-300">
                              {showfile.can_import
                                ? "This copy shares another folder’s show ID."
                                : "Resolve the folder conflict before opening this show."}
                            </span>
                          </div>
                        }
                      >
                        <SearchPickerOption
                          type="button"
                          class="min-w-0 flex-1"
                          aria-label={
                            expandedShowfiles().has(showfile.path)
                              ? `Hide revisions for ${showfile.label ?? showfile.name}`
                              : `Show revisions for ${showfile.label ?? showfile.name}`
                          }
                          onClick={() => toggleExpanded(showfile.path)}
                        >
                          <span class="flex w-4 shrink-0 items-center justify-center text-gray-400">
                            <Dynamic
                              component={
                                expandedShowfiles().has(showfile.path)
                                  ? CaretDownIcon
                                  : CaretRightIcon
                              }
                              class="size-4"
                              aria-hidden
                            />
                          </span>
                          <span class="flex min-w-0 flex-1 flex-col gap-1">
                            <span class="flex min-w-0 flex-wrap items-center gap-2">
                              <span class="inline-flex min-w-0 flex-1 items-center gap-2 text-sm font-semibold text-gray-100">
                                <FolderOpenIcon
                                  class="size-4 shrink-0 text-gray-400"
                                  aria-hidden
                                />
                                <span class="truncate">
                                  {showfile.label ?? showfile.name}
                                </span>
                              </span>
                            </span>
                            <span class="truncate text-xs text-gray-400">
                              {formatModifiedTime(
                                showfileGroupModifiedTimeMs(showfile),
                              )}
                            </span>
                          </span>
                          <Show when={mostRecentShowfiles().has(showfile.id)}>
                            <Badge tone="info" uppercase class="self-center">
                              Most recent
                            </Badge>
                          </Show>
                        </SearchPickerOption>
                      </Show>
                      <Show
                        when={
                          showfile.can_import ||
                          (!showfile.conflict &&
                            showfile.label &&
                            showfile.label !== showfile.name)
                        }
                      >
                        <Button
                          variant="subtle"
                          size="compact"
                          class="mr-3 self-center"
                          type="button"
                          onClick={() => {
                            setRepairName("");
                            setRepairError("");
                            setRepair(showfile);
                          }}
                        >
                          {showfile.conflict ? "Import as copy" : "Rename"}
                        </Button>
                      </Show>
                      <Show when={showfileLoadError(showfile)}>
                        {(loadError) => (
                          <span class="inline-flex shrink-0 items-center py-3 pr-4 pl-2">
                            <ShowfileLoadErrorBadge error={loadError()} />
                          </span>
                        )}
                      </Show>
                      <Show when={!showfile.conflict}>
                        <span class="inline-flex shrink-0 items-center pr-3 opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100">
                          <Tooltip
                            content={() =>
                              isOpenShowfile(showfile)
                                ? "Open another show first"
                                : "Delete show"
                            }
                          >
                            <span>
                              <Button
                                size="icon"
                                variant="subtle"
                                type="button"
                                aria-label={`Delete showfile ${showfile.label ?? showfile.name}`}
                                disabled={
                                  showfile.conflict || isOpenShowfile(showfile)
                                }
                                onClick={() => setPendingDelete(showfile)}
                              >
                                <TrashIcon class="size-4" aria-hidden />
                              </Button>
                            </span>
                          </Tooltip>
                        </span>
                      </Show>
                    </div>
                    <Show
                      when={
                        !showfile.conflict &&
                        expandedShowfiles().has(showfile.path)
                      }
                    >
                      <div class="border-t border-gray-800 bg-gray-950/60 py-1 pl-10">
                        <Show
                          when={
                            hasSavedShowfileRevision(showfile) ||
                            showfile.draft ||
                            (showfile.revisions ?? []).length > 0
                          }
                          fallback={
                            <div class="px-4 py-2 text-sm text-gray-500">
                              No revisions available.
                            </div>
                          }
                        >
                          <Show when={showfile.draft}>
                            {(draft) => (
                              <div class="flex w-full items-center">
                                <SearchPickerOption
                                  type="button"
                                  class="min-w-0 flex-1"
                                  aria-label={`Load draft for ${showfile.label ?? showfile.name}`}
                                  disabled={Boolean(showfileLoadError(draft()))}
                                  onClick={() =>
                                    void openSelection({
                                      type: "draft",
                                      id: showfile.id,
                                      showfileName: draftShowfileName(
                                        draft(),
                                        showfile.name,
                                      ),
                                    })
                                  }
                                >
                                  <div class="flex w-full min-w-0 flex-wrap items-center justify-between gap-1">
                                    <span class="inline-flex shrink-0 items-center gap-2 text-xs text-gray-100">
                                      <span>
                                        {formatModifiedTime(
                                          modifiedTimeMs(draft()),
                                        )}
                                      </span>
                                      <Badge tone="warning" uppercase>
                                        Draft
                                      </Badge>
                                    </span>
                                    <span class="min-w-0 basis-48 grow truncate text-right font-mono text-[11px] text-gray-400">
                                      {showfileRevisionPathLabel(
                                        draft().path,
                                        draft().name,
                                      )}
                                    </span>
                                  </div>
                                </SearchPickerOption>
                                <Show when={showfileLoadError(draft())}>
                                  {(loadError) => (
                                    <span class="shrink-0 pr-4">
                                      <ShowfileLoadErrorBadge
                                        error={loadError()}
                                      />
                                    </span>
                                  )}
                                </Show>
                              </div>
                            )}
                          </Show>
                          <Show when={hasSavedShowfileRevision(showfile)}>
                            <div class="flex w-full items-center">
                              <SearchPickerOption
                                type="button"
                                class="min-w-0 flex-1"
                                aria-label={
                                  showfile.draft
                                    ? `Revert to saved showfile ${showfile.label ?? showfile.name}`
                                    : `Open saved showfile ${showfile.label ?? showfile.name}`
                                }
                                disabled={Boolean(showfileLoadError(showfile))}
                                onClick={() =>
                                  void openSelection({
                                    type: "showfile",
                                    id: showfile.id,
                                    name: showfile.name,
                                    discardDraft: Boolean(showfile.draft),
                                  })
                                }
                              >
                                <div class="flex w-full min-w-0 flex-wrap items-center justify-between gap-1">
                                  <span class="inline-flex shrink-0 items-center gap-2 text-xs text-gray-100">
                                    <span>
                                      {formatModifiedTime(
                                        modifiedTimeMs(showfile),
                                      )}
                                    </span>
                                    <Badge tone="success" uppercase>
                                      Saved
                                    </Badge>
                                  </span>
                                  <span class="min-w-0 basis-48 grow truncate text-right font-mono text-[11px] text-gray-400">
                                    {savedShowfileRevisionName(showfile)}
                                  </span>
                                </div>
                              </SearchPickerOption>
                              <Show when={showfileLoadError(showfile)}>
                                {(loadError) => (
                                  <span class="shrink-0 pr-4">
                                    <ShowfileLoadErrorBadge
                                      error={loadError()}
                                    />
                                  </span>
                                )}
                              </Show>
                            </div>
                          </Show>
                          <For each={showfile.revisions ?? []}>
                            {(revision) => (
                              <div class="flex w-full items-center">
                                <SearchPickerOption
                                  type="button"
                                  class="min-w-0 flex-1"
                                  aria-label={`Load backup ${revision.name} for ${showfile.label ?? showfile.name}`}
                                  disabled={Boolean(
                                    showfileLoadError(revision),
                                  )}
                                  onClick={() =>
                                    void openSelection({
                                      type: "revision",
                                      id: showfile.id,
                                      showfileName: showfile.name,
                                      revisionName: revision.name,
                                    })
                                  }
                                >
                                  <div class="flex w-full min-w-0 flex-wrap items-center justify-between gap-1">
                                    <span class="shrink-0 text-xs text-gray-100">
                                      {formatModifiedTime(
                                        modifiedTimeMs(revision),
                                      )}
                                    </span>
                                    <span class="min-w-0 basis-48 grow truncate text-right font-mono text-[11px] text-gray-400">
                                      {showfileRevisionPathLabel(
                                        revision.path,
                                        revision.name,
                                      )}
                                    </span>
                                  </div>
                                </SearchPickerOption>
                                <Show when={showfileLoadError(revision)}>
                                  {(loadError) => (
                                    <span class="shrink-0 pr-4">
                                      <ShowfileLoadErrorBadge
                                        error={loadError()}
                                      />
                                    </span>
                                  )}
                                </Show>
                              </div>
                            )}
                          </For>
                        </Show>
                      </div>
                    </Show>
                  </div>
                )}
              </For>
            </div>
          </Show>

          <FollowPrimarySection onFollowed={props.onFollowed} />

          <Show when={!isLoading() && !error() && trash().length > 0}>
            <section
              aria-label="Recently deleted"
              class="mt-4 overflow-hidden rounded border border-gray-700"
            >
              <div class="flex items-center justify-between gap-2 px-4 py-2">
                <h3 class="text-xs font-semibold uppercase text-gray-400">
                  Recently deleted
                </h3>
                <Button
                  size="compact"
                  variant="danger"
                  type="button"
                  onClick={() => setConfirmingEmptyTrash(true)}
                >
                  <TrashIcon class="size-3.5" aria-hidden />
                  <span>Empty trash</span>
                </Button>
              </div>
              <For each={trash()}>
                {(entry) => (
                  <div class="flex items-center gap-3 border-t border-gray-800 px-4 py-2">
                    <span class="flex min-w-0 flex-1 flex-col gap-0.5">
                      <span class="truncate text-sm text-gray-200">
                        {deletedShowfileLabel(entry)}
                      </span>
                      <span class="truncate text-xs text-gray-500">
                        Deleted {formatModifiedTime(entry.deleted_at_ms)} ·
                        Expires {formatModifiedTime(entry.expires_at_ms)}
                      </span>
                    </span>
                    <Button
                      size="compact"
                      type="button"
                      aria-label={`Restore showfile ${deletedShowfileLabel(entry)}`}
                      onClick={() => void restoreDeleted(entry)}
                    >
                      <ArrowCounterClockwiseIcon class="size-3.5" aria-hidden />
                      <span>Restore</span>
                    </Button>
                  </div>
                )}
              </For>
            </section>
          </Show>
        </DialogBody>
      </Dialog>
      <ConvertShowfilesDialog
        conversion={isConvertPromptOpen() ? conversion() : null}
        onCancel={() => setConvertPromptOpen(false)}
        onDone={() => {
          setConvertPromptOpen(false);
          void loadShowfiles();
        }}
      />
      <Dialog
        kind="task"
        isOpen={repair() !== null}
        title={
          repair()?.conflict ? "Import as independent copy" : "Rename show"
        }
        onDismiss={() => setRepair(null)}
        onSubmit={() => void confirmRepair()}
        class="max-w-lg"
        blockBackgroundKeys
      >
        <DialogBody>
          <p class="break-all text-sm text-neutral-300">{repair()?.folder}</p>
          <Show when={repair()?.conflict}>
            <p class="text-sm text-neutral-200">
              The copy keeps its saved revisions and gets a new show ID. The
              original stays unchanged.
            </p>
          </Show>
          <label class="flex flex-col gap-2 text-sm font-medium text-neutral-200">
            New show name
            <Input
              value={repairName()}
              aria-invalid={Boolean(repairError())}
              onInput={(event) => {
                setRepairName(event.currentTarget.value);
                setRepairError("");
              }}
            />
          </label>
          <Show when={repairError()}>
            <p role="alert" class="text-sm text-red-400">
              {repairError()}
            </p>
          </Show>
        </DialogBody>
        <DialogFooter>
          <DialogCancelButton />
          <Button
            type="button"
            variant="primary"
            disabled={repairing() || !repairName().trim()}
            onClick={() => void confirmRepair()}
          >
            {repair()?.conflict ? "Import copy" : "Rename"}
          </Button>
        </DialogFooter>
      </Dialog>
      <DeleteConfirmModal
        isOpen={pendingDelete() !== null}
        title="Delete Showfile"
        message={(() => {
          const showfile = pendingDelete();
          return showfile ? deleteShowfileMessage(showfile) : "";
        })()}
        confirmLabel="Delete"
        onCancel={() => setPendingDelete(null)}
        onConfirm={() => void confirmDelete()}
      />
      <Dialog
        kind="task"
        isOpen={pendingRestore() !== null}
        title={`A show named "${pendingRestore()?.name ?? ""}" already exists`}
        onDismiss={() => setPendingRestore(null)}
        onSubmit={() => void confirmRestoreAsFreeName()}
        class="max-w-lg"
        blockBackgroundKeys
      >
        <DialogBody>
          <p class="text-neutral-200">
            To restore this show under its own name, delete or rename the show
            that uses the name now. You can also restore it as "
            {pendingRestore()?.restore_name}".
          </p>
        </DialogBody>
        <DialogFooter>
          <DialogCancelButton />
          <Button
            variant="primary"
            type="button"
            onClick={() => void confirmRestoreAsFreeName()}
          >
            Restore with new name
          </Button>
        </DialogFooter>
      </Dialog>
      <DeleteConfirmModal
        isOpen={isConfirmingEmptyTrash()}
        title="Empty Trash"
        message={`Permanently delete ${trash().length} show${trash().length === 1 ? "" : "s"} in Recently deleted? This cannot be undone.`}
        confirmLabel="Empty trash"
        onCancel={() => setConfirmingEmptyTrash(false)}
        onConfirm={() => void confirmEmptyTrash()}
      />
    </>
  );
}
