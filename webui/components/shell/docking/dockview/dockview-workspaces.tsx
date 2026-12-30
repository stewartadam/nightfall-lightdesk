// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createSignal, For, onCleanup, Show } from "solid-js";
import { BoardWorkspace } from "../../../../features/boards";
import { LaserDesigner } from "../../../../features/laser-designer";
import {
  createSerializedLayout,
  type SerializedLayout,
} from "../../../../lib/dockview-layout";
import { registerLayoutActivator } from "../../../../lib/layout-activation";
import { initializeNamedLayout } from "../../../../lib/layout-management";
import {
  commitActiveLayout,
  getActiveStoredLayoutId,
  getShowfilePanelLayouts,
  getStoredLayout,
  saveLayout,
} from "../../../../lib/layoutStorage";
import { getLogger } from "../../../../lib/logger";
import { setStoreAction } from "../../../../lib/nanostore-action";
import { currentShowfileRevision } from "../../../../lib/showfile-loading";
import { createEffect } from "../../../../lib/solid-compat";
import { useStore } from "../../../../lib/use-nanostore";
import { useShallowStore } from "../../../../lib/use-shallow-store";
import { WorkspaceActivityContext } from "../../../../lib/workspace-activity";
import { appLifecycle } from "../../../../state/app-lifecycle";
import { dockApi } from "../../../../state/appStores";
import {
  activeLayoutId,
  getLayoutSession,
  layoutEditPending,
  layoutTransitioning,
  onLayoutSessionInvalidated,
  rememberLayoutSession,
  workspaceOverlay,
} from "../../../../state/layout-switcher";
import { $settings } from "../../../../state/settings";
import { useAppShell } from "../../../providers/app-shell";
import { ModalVisibilityContext } from "../../../ui/modal";
import {
  dockviewLayoutKeptDeviceArrangement,
  dockviewLayoutSettingsSnapshotRevision,
  dockviewLayoutShowfileRevision,
} from "../layout-readiness";
import DockWorkspace, { type DockWorkspaceHandle } from "./dockview-app";
import { DockviewCommands } from "./dockview-commands";
import { DockviewEventListener } from "./dockview-event-listener";
import { createLayoutEntrance } from "./layout-entrance";

const log = getLogger(import.meta.url);

/**
 * Showfile revision whose named layout this tab already opened. It outlives remounts (such as
 * crossing the compact breakpoint) so a remount keeps the layout the operator was on instead of
 * reopening the showfile's default.
 */
let settledShowfileRevision = -1;

/**
 * Showfile revision whose docked workspace was emptied to wait for the named
 * layout step instead of building the built-in arrangement. It outlives one
 * workspace owner, so a remount across the compact breakpoint knows the
 * workspace it restores holds nothing yet.
 */
let awaitingArrangementRevision = -1;

interface Workspace {
  layoutId?: string;
  initialLayout?: SerializedLayout;
  restoreSession?: boolean;
  handle?: DockWorkspaceHandle;
  element?: HTMLDivElement;
  ready: Promise<DockWorkspaceHandle>;
  resolve: (handle: DockWorkspaceHandle) => void;
  reject: (error: unknown) => void;
}

/** Creates a lazy workspace record whose readiness includes Dockview deserialization. */
function workspace(
  initialLayout?: SerializedLayout,
  layoutId?: string,
): Workspace {
  let resolve!: (handle: DockWorkspaceHandle) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<DockWorkspaceHandle>(
    (resolveReady, rejectReady) => {
      resolve = resolveReady;
      reject = rejectReady;
    },
  );
  return { initialLayout, layoutId, ready: promise, resolve, reject };
}

interface DockWorkspacesProps {
  /**
   * Shows the active arrangement one panel at a time for small screens. The
   * compact view never persists or switches named layouts, so it cannot
   * overwrite an arrangement made on a larger screen.
   */
  compact?: boolean;
}

/** Retains visited layout workspaces and publishes only the active API to the application shell. */
export default function DockWorkspaces(props: DockWorkspacesProps) {
  // The shell remounts on breakpoint changes. Release the previous overlay's
  // keyboard focus before the compact panels register their own shortcuts.
  if (props.compact) workspaceOverlay.set(null);
  const shell = useAppShell();
  const initial = workspace();
  initial.restoreSession = true;
  const [workspaces, setWorkspaces] = createSignal<Workspace[]>([initial]);
  const [active, setActive] = createSignal<Workspace | null>(initial);
  const [presented, setPresented] = createSignal<Workspace>(initial);
  let current = initial;
  const [switching, setSwitching] = createSignal(false);
  let disposed = false;
  let generation = 0;
  let entrance: Animation | undefined;
  let entranceFrame: number | undefined;
  let disposeEntrance: (() => void) | undefined;

  /** Cancels pending motion when another workspace takes over or the owner unmounts. */
  const cancelEntrance = () => {
    if (entranceFrame !== undefined) cancelAnimationFrame(entranceFrame);
    entranceFrame = undefined;
    entrance?.cancel();
    entrance = undefined;
    disposeEntrance?.();
    disposeEntrance = undefined;
  };

  /** Retires the outgoing visual layer and removes workspaces with no retained layout. */
  const finishPresentation = () => {
    if (switching()) return;
    layoutTransitioning.set(false);
    setPresented(current);
    setWorkspaces((entries) =>
      entries.filter(
        (entry) =>
          entry === current ||
          (!!entry.layoutId && entry.layoutId !== current.layoutId),
      ),
    );
  };

  /** Starts motion on a fresh frame so activation work cannot consume the visible transition. */
  const animateEntrance = (entry: Workspace, direction: number) => {
    cancelEntrance();
    if (
      !entry.element ||
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    ) {
      finishPresentation();
      return;
    }
    const transition = createLayoutEntrance(entry.element, direction);
    if (!transition) {
      finishPresentation();
      return;
    }
    const { animation, dispose } = transition;
    disposeEntrance = dispose;
    entrance = animation;
    void animation.finished.then(
      () => {
        if (entrance === animation) {
          cancelEntrance();
          finishPresentation();
        }
      },
      () => {},
    );
    animation.pause();
    animation.currentTime = 0;
    entranceFrame = requestAnimationFrame(() => {
      entranceFrame = undefined;
      animation.play();
    });
  };

  /** Publishes a mounted workspace and derives its entrance direction from the current tab order. */
  const publish = (entry: Workspace) => {
    const layouts = getShowfilePanelLayouts().filter(
      (layout) => layout.shownInSwitcher,
    );
    const sourceIndex = layouts.findIndex(
      (layout) => layout.id === current.layoutId,
    );
    const targetIndex = layouts.findIndex(
      (layout) => layout.id === entry.layoutId,
    );
    const direction =
      sourceIndex < 0 || targetIndex < 0
        ? 0
        : Math.sign(targetIndex - sourceIndex);
    current = entry;
    setActive(entry);
    setStoreAction(dockApi, "Activate layout workspace", entry.handle!.api);
    shell.setDockviewApi(entry.handle!.api);
    animateEntrance(entry, direction);
  };

  /** Drops cached views on reset and showfile changes, retaining an unassigned active arrangement. */
  onCleanup(
    onLayoutSessionInvalidated((layoutId) => {
      generation += 1;
      if (layoutId === undefined || current.layoutId === layoutId)
        current.layoutId = undefined;
      setWorkspaces((entries) =>
        entries.filter((entry) => {
          const keep =
            entry === current ||
            (layoutId !== undefined && entry.layoutId !== layoutId);
          if (!keep && !entry.handle)
            entry.reject(
              new Error("Workspace invalidated before initialization"),
            );
          return keep;
        }),
      );
    }),
  );

  onCleanup(
    registerLayoutActivator(async (api, layoutId, options) => {
      if (props.compact || switching() || current.handle?.api !== api)
        return false;
      const saved = getStoredLayout(layoutId);
      if (!saved) return false;
      if (options.adoptCurrent) {
        const snapshot = createSerializedLayout(api);
        if (!commitActiveLayout(layoutId, snapshot)) return false;
        current.layoutId = layoutId;
        rememberLayoutSession(layoutId, snapshot);
        activeLayoutId.set(layoutId);
        return true;
      }
      setSwitching(true);
      layoutTransitioning.set(true);
      const startedGeneration = generation;
      const previous = current;

      let target = !options.reset
        ? workspaces().find((entry) => entry.layoutId === layoutId)
        : undefined;
      const created = !target;
      const restoringSaved =
        created && (options.reset || !getLayoutSession(layoutId));
      try {
        const snapshot = createSerializedLayout(api);
        if (previous.layoutId)
          rememberLayoutSession(previous.layoutId, snapshot);
        // Release duplicate-ID commands and properties before mounting another workspace.
        cancelEntrance();
        setPresented(previous);
        setActive(null);
        if (!target) {
          target = workspace(
            !options.reset ? (getLayoutSession(layoutId) ?? saved) : saved,
            layoutId,
          );
          setWorkspaces((entries) => [...entries, target!]);
        }
        await target.ready;
        if (generation !== startedGeneration)
          throw new Error("Layout context changed while switching");
        activeLayoutId.set(layoutId);
        publish(target);
        const targetLayout = createSerializedLayout(target.handle!.api);
        if (!commitActiveLayout(layoutId, targetLayout))
          throw new Error("Could not persist layout selection");
        if (previous !== target && previous.layoutId === target.layoutId)
          previous.layoutId = undefined;
        rememberLayoutSession(
          layoutId,
          targetLayout,
          restoringSaved ? saved : undefined,
        );
        return true;
      } catch (error) {
        log.error("Could not activate layout workspace", error);
        if (created)
          setWorkspaces((entries) =>
            entries.filter((entry) => entry !== target),
          );
        if (!disposed) {
          activeLayoutId.set(previous.layoutId ?? null);
          publish(previous);
        }
        return false;
      } finally {
        setSwitching(false);
        if (!entrance) finishPresentation();
      }
    }),
  );

  /**
   * Starts a showfile this device has not arranged. The compact view, which
   * never opens named layouts, builds the built-in arrangement at once. The
   * docked view only empties its workspace: the named layout step decides,
   * once it runs, whether the showfile opens one of its own layouts in a new
   * workspace or needs the built-in arrangement, so the built-in panels are
   * not mounted only to be discarded. Returns whether the workspace now holds
   * an arrangement to save for this device.
   */
  const arrangeShowfile = (): boolean => {
    const handle = current.handle;
    if (!handle) return false;
    if (props.compact) {
      handle.reset();
      return true;
    }
    handle.clear();
    awaitingArrangementRevision = currentShowfileRevision.get();
    return false;
  };

  /**
   * Fills a workspace still empty from `arrangeShowfile` with the built-in
   * arrangement, saving it for this device unless the view is compact.
   */
  const buildAwaitedArrangement = (handle: DockWorkspaceHandle) => {
    if (awaitingArrangementRevision !== currentShowfileRevision.get()) return;
    if (!props.compact) awaitingArrangementRevision = -1;
    handle.reset();
    if (!props.compact) saveLayout(handle.api);
  };

  // Whole-object identity keys the mounted tool, including board-to-board switches.
  const overlay = useShallowStore(workspaceOverlay);
  /** The compact view has no layout switcher or workspace overlays. */
  const shownOverlay = () => (props.compact ? null : overlay());

  const editingLayouts = useStore(layoutEditPending);
  const lifecycle = useStore(appLifecycle);
  const restoredRevision = useStore(dockviewLayoutShowfileRevision);
  const restoredSettings = useStore(dockviewLayoutSettingsSnapshotRevision);
  const showfileRevision = useStore(currentShowfileRevision);
  let initializedRevision = -1;
  /** Establishes one named active layout after the showfile arrangement has finished restoring. */
  createEffect(
    () => {
      const revision = restoredRevision();
      const ready =
        !props.compact &&
        lifecycle().phase === "interactive" &&
        !editingLayouts() &&
        Boolean(restoredSettings()) &&
        revision === showfileRevision();
      return ready ? { revision, api: shell.dockviewApi() } : undefined;
    },
    (target) => {
      if (!target || initializedRevision === target.revision) return;
      const { revision, api } = target;
      if (!api) return;
      initializedRevision = revision;
      const keptDeviceArrangement =
        dockviewLayoutKeptDeviceArrangement.get() ||
        settledShowfileRevision === revision;
      const defaultLayoutId =
        $settings.get().panelLayouts.default_layout_id ?? null;
      const preferred = keptDeviceArrangement
        ? (getActiveStoredLayoutId() ?? defaultLayoutId)
        : defaultLayoutId;
      // Without layouts of its own, the showfile starts from the built-in
      // arrangement, which then becomes its first named layout.
      if (!getShowfilePanelLayouts().length && current.handle?.api === api)
        buildAwaitedArrangement(current.handle);
      /** Records the outcome, falling back to the built-in arrangement when no layout opened. */
      const settle = (initialized: boolean) => {
        if (initialized) {
          settledShowfileRevision = revision;
          if (awaitingArrangementRevision === revision)
            awaitingArrangementRevision = -1;
          return;
        }
        if (initializedRevision === revision) initializedRevision = -1;
        if (current.handle?.api === api)
          buildAwaitedArrangement(current.handle);
      };
      initializeNamedLayout(api, preferred, keptDeviceArrangement).then(
        settle,
        (error: unknown) => {
          log.error("Could not open the showfile's layout", error);
          settle(false);
        },
      );
    },
  );

  // Lets code outside the Dockview tree, such as the welcome guide, reset the active workspace.
  shell.registerLayoutResetHandler(() => {
    if (!current.handle) return false;
    current.handle.reset();
    return true;
  });

  /** Releases shell references after all owned Dockviews are torn down. */
  onCleanup(() => {
    shell.registerLayoutResetHandler(undefined);
    disposed = true;
    cancelEntrance();
    layoutTransitioning.set(false);
    generation += 1;
    for (const entry of workspaces()) {
      if (!entry.handle && entry !== initial)
        entry.reject(new Error("Workspace owner disposed"));
    }
    setStoreAction(dockApi, "Unmount layout workspaces", undefined);
    shell.setDockviewApi(undefined);
  });

  return (
    <div class="relative h-full min-h-0 w-full">
      <For each={workspaces()}>
        {(entry) => {
          /** Supplies a stable identity as well as reactive activity to workspace-owned hooks. */
          const isActive = () => active() === entry;
          /**
           * Whether this workspace's panels are in front of the operator: false while a tool
           * from the layout switcher covers them, so their shortcuts and properties step aside.
           */
          const isShown = () => isActive() && !shownOverlay();
          /** Keeps the inactive outgoing view painted until the incoming slide completes. */
          const isPresented = () => isActive() || presented() === entry;
          const [ready, setReady] = createSignal(false);
          return (
            <WorkspaceActivityContext.Provider value={isShown}>
              <ModalVisibilityContext.Provider value={isShown}>
                <div
                  ref={(element) => {
                    entry.element = element;
                  }}
                  class="nf-layout-workspace absolute inset-0"
                  data-layout-workspace
                  data-workspace-active={isActive()}
                  aria-hidden={!isShown()}
                  inert={!isShown() || switching()}
                  style={{
                    display: isPresented() || !ready() ? undefined : "none",
                    visibility: isPresented() ? "visible" : "hidden",
                    "z-index": isActive() ? 1 : 0,
                    background: "#101112",
                    "pointer-events": isActive() ? "auto" : "none",
                  }}
                >
                  <DockWorkspace
                    initialLayout={entry.initialLayout}
                    restoreSession={entry.restoreSession}
                    compact={props.compact}
                    onReady={(handle) => {
                      entry.handle = handle;
                      setReady(true);
                      entry.resolve(handle);
                      if (entry === initial && current === initial) {
                        publish(entry);
                        // A compact remount restores the docked session, which is empty
                        // while the docked view still waits on the showfile's layout.
                        if (props.compact) buildAwaitedArrangement(handle);
                      }
                    }}
                    onError={entry.reject}
                  />
                </div>
              </ModalVisibilityContext.Provider>
            </WorkspaceActivityContext.Provider>
          );
        }}
      </For>
      <Show when={shownOverlay()} keyed>
        {(workspace) => (
          <div
            class="absolute inset-0"
            style={{ "z-index": 2, background: "#101112" }}
          >
            {workspace.kind === "board" ? (
              <BoardWorkspace boardUid={workspace.uid} />
            ) : (
              <LaserDesigner />
            )}
          </div>
        )}
      </Show>
      <DockviewEventListener
        isActivating={switching}
        persist={!props.compact}
        hasSessionLayout={() => current.handle?.hasSessionLayout() ?? false}
        onArrangeShowfile={arrangeShowfile}
      />
      <DockviewCommands onResetLayout={() => current.handle?.reset()} />
    </div>
  );
}
