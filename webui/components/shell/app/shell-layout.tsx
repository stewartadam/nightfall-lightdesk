// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { onCleanup, onMount, Show } from "solid-js";
import { BoardPaletteCommands } from "../../../features/boards";
import { ReleaseHeldButtonsCommand } from "../../../features/clips";
import { FixtureEditorCommands } from "../../../features/fixture-editor";
import {
  BackupBanner,
  MappingModeBanner,
  MappingModeController,
  MidiDeviceDetectedNotice,
} from "../../../features/io";
import { KeybindingController } from "../../../features/keybindings";
import {
  RigImportCommand,
  RigImportDialog,
} from "../../../features/mvr-import";
import { ObjectPatchWizardModal } from "../../../features/object-library";
import { PatchWizard } from "../../../features/patch";
import { SelectionFlattenConfirmModal } from "../../../features/selection";
import {
  AboutDialog,
  GraphicsReporter,
  SettingsOverlay,
  TelemetryConsentPrompt,
  UpdateNotice,
} from "../../../features/settings";
import { ShowfileDialogs } from "../../../features/showfile";
import { GuideInvitation, WelcomeGuide } from "../../../features/welcome-guide";
import { isEmbeddedDemoRuntime } from "../../../lib/runtime-config";
import { isTauriRuntime } from "../../../lib/tauri";
import { useStore } from "../../../lib/use-nanostore";
import { compactViewport } from "../../../state/viewport";
import ConnectionOverlay from "../../overlays/connection";
import ShellOverlayHosts from "../../overlays/shell-hosts";
import { useAppShell } from "../../providers/app-shell";
import DesktopViewMenu from "../bridges/desktop-view-menu";
import TauriMenuBridge from "../bridges/tauri-menu";
import ToastActionsBridge from "../bridges/toast-actions";
import ExportShowfileCommand from "../command-palette/commands/export-showfile-command";
import FeedbackCommands from "../command-palette/commands/feedback-commands";
import SettingsCommand from "../command-palette/commands/settings-command";
import CompactNavigation from "../compact/compact-navigation";
import { createCompactPanels } from "../compact/compact-panels";
import DockviewApp from "../docking/dockview/dockview-workspaces";
import LayoutCommands from "../docking/layout-commands";
import ShowfileTransitionVeil from "../docking/showfile-transition-veil";
import BrowserDemoResetDialog from "../runtime/browser-demo-reset-dialog";
import StatusBar from "../status-bar";
import AppHeader from "./app-header";
import "./shell-layout.css";

/** Mounts shell effects, bridges, overlays, and modal hosts outside Dockview. */
function ShellRuntime() {
  return (
    <>
      <SettingsCommand />
      <ExportShowfileCommand />
      <RigImportCommand />
      <FeedbackCommands />
      <ReleaseHeldButtonsCommand />
      <LayoutCommands />
      <BoardPaletteCommands />
      <FixtureEditorCommands />
      <MappingModeController />
      <MidiDeviceDetectedNotice />
      <KeybindingController />
      <TauriMenuBridge />
      <ToastActionsBridge />
      <Show when={isTauriRuntime()}>
        <DesktopViewMenu />
      </Show>
      <ConnectionOverlay />
      <ShellOverlayHosts />
      <PatchWizard />
      <ObjectPatchWizardModal />
      <ShowfileDialogs />
      <RigImportDialog />
      <AboutDialog />
      <SettingsOverlay />
      <TelemetryConsentPrompt />
      <GuideInvitation />
      <UpdateNotice />
      <GraphicsReporter />
      <SelectionFlattenConfirmModal />
      <Show when={isEmbeddedDemoRuntime()}>
        <BrowserDemoResetDialog />
      </Show>
    </>
  );
}

/** Renders the visible docked application surface and persistent status bar. */
function DockedContent() {
  return (
    <div class="flex h-full min-h-0 w-full flex-col overflow-hidden">
      <div class="min-h-0 min-w-0 flex-1 overflow-hidden">
        <ShowfileTransitionVeil>
          <DockviewApp />
        </ShowfileTransitionVeil>
      </div>
      <StatusBar />
    </div>
  );
}

/**
 * Renders one panel at a time for small screens, with a bottom tab bar to
 * move between panels. There is no status bar: the compact header carries its
 * controls.
 */
function CompactContent() {
  const shell = useAppShell();
  const panels = createCompactPanels(shell.dockviewApi);

  return (
    <div class="flex h-full min-h-0 w-full flex-col overflow-hidden">
      <div class="nf-compact-surface min-h-0 w-full flex-1 overflow-hidden">
        <ShowfileTransitionVeil>
          <DockviewApp compact />
        </ShowfileTransitionVeil>
      </div>
      <CompactNavigation panels={panels} />
    </div>
  );
}

/**
 * Chooses the docked or compact surface for the viewport. Crossing the
 * breakpoint remounts the workspace so each mode starts from the saved
 * docked arrangement.
 */
function ShellContent() {
  const compact = useStore(compactViewport);
  return (
    <Show when={compact()} fallback={<DockedContent />}>
      <CompactContent />
    </Show>
  );
}

/** Composes the global header, runtime hosts, and docked application layout. */
export default function AppShell() {
  let viewport!: HTMLDivElement;
  /** Shares the app's actual bounds with dialogs mounted in providers or body portals. */
  onMount(() => {
    const root = document.documentElement;
    const header = viewport.querySelector<HTMLElement>(".nf-app-header");
    /** Drops the shared bounds so overlays fall back to sizing against the window. */
    const clear = () => {
      for (const property of [
        "--app-header-bottom",
        "--app-viewport-right",
        "--app-viewport-bottom",
        "--app-viewport-height",
      ])
        root.style.removeProperty(property);
    };
    /**
     * Keeps overlay sizing aligned with the complete app, including its header and footer, and
     * records where the header ends so notifications stack below it instead of covering it.
     * While the shell is hidden (such as behind the startup picker after a reconnect) it has no
     * box, so overlays size against the window rather than collapsing to zero height.
     */
    const measure = () => {
      const bounds = viewport.getBoundingClientRect();
      if (bounds.width === 0 && bounds.height === 0) {
        clear();
        return;
      }
      root.style.setProperty(
        "--app-header-bottom",
        `${header?.getBoundingClientRect().bottom ?? bounds.top}px`,
      );
      root.style.setProperty(
        "--app-viewport-right",
        `${window.innerWidth - bounds.right}px`,
      );
      root.style.setProperty(
        "--app-viewport-bottom",
        `${window.innerHeight - bounds.bottom}px`,
      );
      root.style.setProperty("--app-viewport-height", `${bounds.height}px`);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(viewport);
    if (header) observer.observe(header);
    window.addEventListener("resize", measure);
    measure();
    onCleanup(() => {
      observer.disconnect();
      window.removeEventListener("resize", measure);
      clear();
    });
  });
  return (
    <div class="nf-app-shell flex h-full min-h-0 w-full overflow-hidden">
      <div
        ref={viewport}
        class="nf-app-viewport flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
      >
        <AppHeader />
        <MappingModeBanner />
        <BackupBanner />
        <div class="min-h-0 flex-1 overflow-hidden">
          <ShellRuntime />
          <ShellContent />
        </div>
      </div>
      <WelcomeGuide />
    </div>
  );
}
