// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal } from "solid-js";
import { BackupPairStartupDialog } from "../../../features/io";
import {
  ConvertShowfilesDialog,
  confirmShowfileOpen,
  OpenShowfileModal,
} from "../../../features/showfile";
import { markResyncPending } from "../../../lib/engine-runtime";
import { getLogger } from "../../../lib/logger";
import {
  discardDraftShowfileAndAwait,
  loadDraftShowfileAndAwait,
  loadShowfileNameAndAwait,
  loadShowfileRevisionAndAwait,
  newShowfileAndAwait,
  type OpenShowfileSelection,
} from "../../../lib/showfile-actions";
import { createEffect } from "../../../lib/solid-compat";
import { useStore } from "../../../lib/use-nanostore";
import {
  appLifecycle,
  transitionAppLifecycle,
} from "../../../state/app-lifecycle";
import {
  continueStartupAsPrimary,
  finishStartupConversion,
  startupConversion,
} from "./controller";
import { EngineStartDialog } from "./engine-start-dialog";
import { shouldShowStartupSplash, startupPhaseForLifecycle } from "./model";
import {
  clearE2eAutoOpenStartupShowfileRequest,
  e2eAutoOpenStartupShowfileName,
  loadStartupDraftOnce,
  RECOVERY_COMMAND_TIMEOUT_MS,
  waitForBackendConnection,
  waitForBackendReady,
  waitForStartupWorldSwapCommand,
} from "./readiness";
import { ShowfileDraftRecoveryModal } from "./recovery-modal";
import { StartupSplashTransition } from "./splash";

export { StartupController } from "./controller";

const log = getLogger(import.meta.url);

interface StartupOverlapsProps {
  /** Keeps the startup splash visible while the interactive shell finishes loading. */
  hold?: boolean;
}

/** Renders lifecycle-owned startup overlays and recovery prompts. */
export function StartupOverlaps(props: StartupOverlapsProps) {
  const lifecycle = useStore(appLifecycle);
  const [startupShowfilePickerOpen, setStartupShowfilePickerOpen] =
    createSignal(false);
  let e2eAutoOpenStarted = false;
  let startupChoiceValidationRunning = false;

  /** Returns whether startup is waiting for an explicit showfile selection. */
  const isStartupShowfilePrompt = () =>
    lifecycle().phase === "startup-showfile-prompt";

  /** Returns whether the startup-owned picker should be visible. */
  const showStartupShowfilePicker = () =>
    startupShowfilePickerOpen() || isStartupShowfilePrompt();

  /**
   * Validates the stored files behind a choice made on the draft prompt. Returns whether that
   * choice should go ahead as it is. When the operator picked another save or the draft while
   * answering what the validation found, that opens instead and this returns `false`.
   */
  const confirmValidatedStartupChoice = async (
    selection: OpenShowfileSelection,
  ): Promise<boolean> => {
    // The prompt stays up while the validation runs, so a second click must not start another.
    if (startupChoiceValidationRunning) return false;
    startupChoiceValidationRunning = true;
    let validated: OpenShowfileSelection | null;
    try {
      validated = await confirmShowfileOpen(selection);
    } finally {
      startupChoiceValidationRunning = false;
    }
    if (validated === selection) return true;
    if (validated) {
      void openStartupShowfileSelection(validated).catch(() => {
        // The prompt it returns to shows the error.
      });
    }
    return false;
  };

  /** Loads a recoverable draft and reveals the app after canonical resync. */
  const loadDraft = async () => {
    const draft = appLifecycle.get().draftRecovery;
    if (!draft?.hasDraft) return;
    const validated = await confirmValidatedStartupChoice({
      type: "draft",
      showfileName: draft.showfileName,
    });
    if (!validated) return;

    transitionAppLifecycle({ type: "loading-draft" });
    try {
      await waitForBackendConnection(RECOVERY_COMMAND_TIMEOUT_MS);
      await loadStartupDraftOnce(
        draft.showfileName,
        RECOVERY_COMMAND_TIMEOUT_MS,
      );
      await waitForBackendReady(RECOVERY_COMMAND_TIMEOUT_MS);
      transitionAppLifecycle({ type: "interactive" });
    } catch (error) {
      log.warn("failed to load startup draft showfile", error);
      transitionAppLifecycle({
        type: "draft-prompt",
        draftRecovery: draft,
        recoveryError:
          error instanceof Error
            ? error.message
            : "Failed to load startup draft showfile",
      });
    }
  };

  /** Reloads canonical saved state after discarding the prompted draft. */
  const keepSaved = async () => {
    const draft = appLifecycle.get().draftRecovery;
    if (!draft?.hasSavedSnapshot) return;
    const validated = await confirmValidatedStartupChoice({
      type: "showfile",
      name: draft.showfileName,
      discardDraft: draft.hasDraft,
    });
    if (!validated) return;

    transitionAppLifecycle({ type: "loading-saved" });
    try {
      await waitForBackendConnection(RECOVERY_COMMAND_TIMEOUT_MS);
      if (draft.hasDraft)
        await discardDraftShowfileAndAwait(draft.showfileName);
      await waitForBackendConnection(RECOVERY_COMMAND_TIMEOUT_MS);
      markResyncPending();
      await waitForStartupWorldSwapCommand(
        loadShowfileNameAndAwait(draft.showfileName),
        RECOVERY_COMMAND_TIMEOUT_MS,
        draft.showfileName,
      );
      transitionAppLifecycle({ type: "interactive" });
    } catch (error) {
      log.warn("failed to keep saved startup showfile", error);
      transitionAppLifecycle({
        type: "draft-prompt",
        draftRecovery: draft,
        recoveryError:
          error instanceof Error
            ? error.message
            : "Failed to keep saved startup showfile",
      });
    }
  };

  /** Opens the startup-owned showfile picker without revealing the shell UI. */
  const openStartupShowfilePicker = () => {
    setStartupShowfilePickerOpen(true);
  };

  /** Closes a picker opened from the draft prompt while preserving required prompts. */
  const closeStartupShowfilePicker = () => {
    if (!isStartupShowfilePrompt()) setStartupShowfilePickerOpen(false);
  };

  /** Loads one startup picker selection and waits for backend resync completion. */
  const loadStartupShowfileSelection = async (
    selection: OpenShowfileSelection,
  ) => {
    if (selection.type === "new") {
      await waitForBackendConnection(RECOVERY_COMMAND_TIMEOUT_MS);
      markResyncPending();
      await waitForStartupWorldSwapCommand(
        newShowfileAndAwait(selection),
        RECOVERY_COMMAND_TIMEOUT_MS,
        selection.name,
      );
      return;
    }
    if (selection.type === "draft") {
      await waitForBackendConnection(RECOVERY_COMMAND_TIMEOUT_MS);
      markResyncPending();
      await waitForStartupWorldSwapCommand(
        loadDraftShowfileAndAwait(selection.showfileName),
        RECOVERY_COMMAND_TIMEOUT_MS,
        selection.showfileName,
      );
      return;
    }
    if (selection.type === "revision") {
      await waitForBackendConnection(RECOVERY_COMMAND_TIMEOUT_MS);
      markResyncPending();
      await waitForStartupWorldSwapCommand(
        loadShowfileRevisionAndAwait(
          selection.showfileName,
          selection.revisionName,
        ),
        RECOVERY_COMMAND_TIMEOUT_MS,
        selection.showfileName,
      );
      return;
    }

    if (selection.discardDraft) {
      await waitForBackendConnection(RECOVERY_COMMAND_TIMEOUT_MS);
      await discardDraftShowfileAndAwait(selection.name);
    }
    await waitForBackendConnection(RECOVERY_COMMAND_TIMEOUT_MS);
    markResyncPending();
    await waitForStartupWorldSwapCommand(
      loadShowfileNameAndAwait(selection.name),
      RECOVERY_COMMAND_TIMEOUT_MS,
      selection.name,
    );
  };

  /** Opens a selected showfile before revealing the app shell. */
  const openStartupShowfileSelection = async (
    selection: OpenShowfileSelection,
  ) => {
    const draft = appLifecycle.get().draftRecovery;
    setStartupShowfilePickerOpen(false);
    transitionAppLifecycle({ type: "loading-saved" });
    try {
      await loadStartupShowfileSelection(selection);
      transitionAppLifecycle({ type: "interactive" });
    } catch (error) {
      log.warn("failed to open startup showfile selection", error);
      if (!draft) {
        transitionAppLifecycle({
          type: "showfile-prompt",
          recoveryError:
            error instanceof Error
              ? error.message
              : "Failed to open startup showfile selection",
        });
        throw error;
      }
      transitionAppLifecycle({
        type: "draft-prompt",
        draftRecovery: draft,
        recoveryError:
          error instanceof Error
            ? error.message
            : "Failed to open startup showfile selection",
      });
      throw error;
    }
  };

  /** Auto-opens the saved showfile requested by legacy e2e startup flows. */
  createEffect(
    () => {
      const phase = lifecycle().phase;
      if (phase !== "startup-showfile-prompt" && phase !== "interactive")
        return undefined;
      return e2eAutoOpenStartupShowfileName();
    },
    (showfileName) => {
      if (e2eAutoOpenStarted || !showfileName) return;
      e2eAutoOpenStarted = true;
      void openStartupShowfileSelection({
        type: "showfile",
        name: showfileName,
      }).finally(clearE2eAutoOpenStartupShowfileRequest);
    },
  );

  /**
   * Closes the picker after following a primary. Startup moves to the backup pair dialog once the
   * new role arrives, and the dialog opens the app when the primary's show has loaded.
   */
  const followFromStartup = () => {
    setStartupShowfilePickerOpen(false);
  };

  /** Closes a picker opened from the draft prompt once startup moves to the backup pair dialog. */
  createEffect(
    () => lifecycle().phase === "startup-backup-prompt",
    (backupPrompt) => {
      if (backupPrompt) setStartupShowfilePickerOpen(false);
    },
  );

  return (
    <>
      <StartupSplashTransition
        phase={startupPhaseForLifecycle(lifecycle().phase)}
        visible={
          !startupConversion() &&
          shouldShowStartupSplash(lifecycle().phase, props.hold === true)
        }
      />
      <ConvertShowfilesDialog
        conversion={startupConversion()}
        onDone={finishStartupConversion}
      />
      <EngineStartDialog />
      <ShowfileDraftRecoveryModal
        draft={showStartupShowfilePicker() ? null : lifecycle().draftRecovery}
        error={lifecycle().recoveryError}
        disabled={
          lifecycle().phase === "startup-loading-draft" ||
          lifecycle().phase === "startup-loading-saved"
        }
        onKeepSaved={() => void keepSaved()}
        onLoadDraft={() => void loadDraft()}
        onManageShowfiles={openStartupShowfilePicker}
      />
      <OpenShowfileModal
        open={showStartupShowfilePicker()}
        onClose={closeStartupShowfilePicker}
        required={isStartupShowfilePrompt()}
        onOpen={openStartupShowfileSelection}
        onFollowed={followFromStartup}
      />
      <BackupPairStartupDialog
        open={lifecycle().phase === "startup-backup-prompt"}
        onContinueAsPrimary={continueStartupAsPrimary}
      />
    </>
  );
}
