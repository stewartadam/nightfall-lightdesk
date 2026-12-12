// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type {
  DockviewGroupLocation,
  DockviewPanelRenderer,
  EdgeGroupPosition,
} from "dockview";
import { activeBoardWorkspace } from "../state/layout-switcher";
import { DOCK_GROUP_GAP } from "./dockview-layout";
import {
  findPanelDefinitionByName,
  newPanelInstanceId,
  type PanelDefinition,
} from "./panel-definitions";

export type PanelOpenPlacement =
  | "default"
  | "group-left"
  | "group-right"
  | "row-above"
  | "row-below"
  | "split-top"
  | "split-bottom"
  | "split-left"
  | "split-right";

/** Opens a panel as another tab in the group that holds an existing panel. */
export interface PanelOpenBeside {
  readonly besidePanel: string;
}

/** Where a panel opens: a placement relative to the active group, or beside a named panel. */
export type PanelOpenTarget = PanelOpenPlacement | PanelOpenBeside;

type PanelOpenDirection = "left" | "right" | "above" | "below";

interface FocusableGroupApi {
  setSize: (size: { height?: number; width?: number }) => void;
}

interface FocusablePanelApi {
  readonly location?: DockviewGroupLocation;
}

interface FocusableGroup {
  readonly id: string;
  readonly api?: FocusableGroupApi;
  readonly height?: number;
  readonly width?: number;
}

interface FocusablePanel {
  readonly id: string;
  readonly api?: FocusablePanelApi;
  readonly group?: FocusableGroup;
  focus: () => void;
}

interface ExpandableEdgeGroup {
  expand: () => void;
}

type PanelPosition =
  | {
      direction: PanelOpenDirection;
      referenceGroup: string;
    }
  | {
      direction: PanelOpenDirection;
    }
  | {
      direction: "within";
      referencePanel: string;
    };

interface AddPanelParams {
  id: string;
  component: string;
  title: string;
  params: Record<string, unknown>;
  initialHeight?: number;
  initialWidth?: number;
  position?: PanelPosition;
  renderer?: DockviewPanelRenderer;
}

export interface PanelOpenDockApi {
  readonly activeGroup?: FocusableGroup;
  readonly activePanel?: FocusablePanel;
  getPanel: (id: string) => FocusablePanel | undefined;
  getEdgeGroup?: (
    position: EdgeGroupPosition,
  ) => ExpandableEdgeGroup | undefined;
  isEdgeGroupVisible?: (position: EdgeGroupPosition) => boolean;
  setEdgeGroupVisible?: (position: EdgeGroupPosition, visible: boolean) => void;
  addPanel: (params: AddPanelParams) => unknown;
}

export interface PanelOpenModifierState {
  readonly altKey?: boolean;
  readonly ctrlKey?: boolean;
  readonly metaKey?: boolean;
  readonly shiftKey?: boolean;
}

export interface PanelOpenExecutionContext {
  readonly source?: string;
  readonly event?: PanelOpenModifierState;
}

/** Returns the palette placement requested by a modifier-key activation. */
export function panelOpenPlacementFromModifiers(
  modifiers: PanelOpenModifierState | undefined,
): PanelOpenPlacement {
  if (!modifiers) {
    return "default";
  }

  if (modifiers.metaKey && modifiers.altKey) {
    return modifiers.shiftKey ? "split-left" : "split-right";
  }

  if (modifiers.altKey) {
    return modifiers.shiftKey ? "split-top" : "split-bottom";
  }

  if (modifiers.metaKey) {
    return modifiers.shiftKey ? "row-above" : "row-below";
  }

  if (modifiers.ctrlKey) {
    return modifiers.shiftKey ? "group-right" : "group-left";
  }

  return "default";
}

/** Returns short user-facing text for a modifier-requested panel placement. */
export function panelOpenPlacementLabel(
  placement: PanelOpenPlacement,
): string | undefined {
  switch (placement) {
    case "group-left":
      return "new group right";
    case "group-right":
      return "new group right";
    case "row-above":
      return "new row above";
    case "row-below":
      return "new row below";
    case "split-top":
      return "split above";
    case "split-bottom":
      return "split below";
    case "split-left":
      return "split left";
    case "split-right":
      return "split right";
    case "default":
      return undefined;
  }
}

/** Restricts modifier-based panel placement to command palette activation. */
export function panelOpenPlacementFromExecutionContext(
  context: PanelOpenExecutionContext | undefined,
): PanelOpenPlacement {
  if (context?.source !== "palette") {
    return "default";
  }

  return panelOpenPlacementFromModifiers(context.event);
}

/** Returns the keyboard shortcut that opens a singleton panel directly. */
export function getPanelOpenShortcut(
  componentName: string,
): string | undefined {
  return findPanelDefinitionByName(componentName)?.shortcut;
}

/** Returns the active Dockview group, preferring the API active group. */
function activeGroupForApi(api: PanelOpenDockApi): FocusableGroup | undefined {
  return api.activeGroup ?? api.activePanel?.group;
}

/** Returns whether placement splits the active Dockview group itself. */
function isCurrentGroupSplitPlacement(placement: PanelOpenPlacement): boolean {
  return (
    placement === "split-left" ||
    placement === "split-right" ||
    placement === "split-top" ||
    placement === "split-bottom"
  );
}

/** Returns the Dockview direction for a placement with no reference group. */
function currentGroupSplitDirectionForPlacement(
  placement: PanelOpenPlacement,
): PanelOpenDirection | undefined {
  switch (placement) {
    case "split-left":
      return "left";
    case "split-right":
      return "right";
    case "split-top":
      return "above";
    case "split-bottom":
      return "below";
    case "default":
    case "group-left":
    case "group-right":
    case "row-above":
    case "row-below":
      return undefined;
  }
}

/** Returns the Dockview direction for a root-level row placement. */
function rootRowDirectionForPlacement(
  placement: PanelOpenPlacement,
): PanelOpenDirection | undefined {
  switch (placement) {
    case "row-above":
      return "above";
    case "row-below":
      return "below";
    case "default":
    case "group-left":
    case "group-right":
    case "split-left":
    case "split-right":
    case "split-top":
    case "split-bottom":
      return undefined;
  }
}

/** Returns the Dockview direction for placement around the active group. */
function referencedGroupDirectionForPlacement(
  placement: PanelOpenPlacement,
): PanelOpenDirection | undefined {
  switch (placement) {
    case "group-left":
      return "right";
    case "group-right":
      return "left";
    case "default":
    case "row-above":
    case "row-below":
    case "split-left":
    case "split-right":
    case "split-top":
    case "split-bottom":
      return undefined;
  }
}

/** Builds Dockview positioning options for the requested panel placement. */
function panelPositionForPlacement(
  api: PanelOpenDockApi,
  placement: PanelOpenPlacement,
  activeGroup = activeGroupForApi(api),
): PanelPosition | undefined {
  const currentGroupSplitDirection =
    currentGroupSplitDirectionForPlacement(placement);
  if (currentGroupSplitDirection) {
    if (activeGroup) {
      return {
        direction: currentGroupSplitDirection,
        referenceGroup: activeGroup.id,
      };
    }

    return { direction: currentGroupSplitDirection };
  }

  const rootRowDirection = rootRowDirectionForPlacement(placement);
  if (rootRowDirection) {
    return { direction: rootRowDirection };
  }

  const referencedGroupDirection =
    referencedGroupDirectionForPlacement(placement);
  if (referencedGroupDirection && activeGroup) {
    return {
      direction: referencedGroupDirection,
      referenceGroup: activeGroup.id,
    };
  }

  return undefined;
}

/**
 * Returns the rendered size each half of a split group gets: the group's
 * current size less the new gutter between the halves, shared evenly.
 * Dockview's `setSize` takes the rendered group size and adds the gutter share
 * itself, so taking the gutter out here keeps the split inside the original
 * group instead of shrinking its neighbours.
 */
function splitHalfSize(size: number): number {
  return Math.max(1, Math.floor((size - DOCK_GROUP_GAP) / 2));
}

/** Returns the initial size for a current-group split. */
function panelSizeForPlacement(
  api: PanelOpenDockApi,
  placement: PanelOpenPlacement,
  activeGroup = activeGroupForApi(api),
): Pick<AddPanelParams, "initialHeight" | "initialWidth"> {
  if (!isCurrentGroupSplitPlacement(placement)) {
    return {};
  }

  if (!activeGroup) {
    return {};
  }

  if (placement === "split-left" || placement === "split-right") {
    return activeGroup.width
      ? { initialWidth: splitHalfSize(activeGroup.width) }
      : {};
  }

  return activeGroup.height
    ? { initialHeight: splitHalfSize(activeGroup.height) }
    : {};
}

/** Resizes both sides after inserting a panel that splits the current group. */
function resizeCurrentGroupSplit(
  activeGroup: FocusableGroup | undefined,
  openedGroup: FocusableGroup | undefined,
  placement: PanelOpenPlacement,
  size: Pick<AddPanelParams, "initialHeight" | "initialWidth">,
): void {
  if (!isCurrentGroupSplitPlacement(placement)) {
    return;
  }

  if (size.initialWidth) {
    activeGroup?.api?.setSize({ width: size.initialWidth });
    openedGroup?.api?.setSize({ width: size.initialWidth });
    return;
  }

  if (size.initialHeight) {
    activeGroup?.api?.setSize({ height: size.initialHeight });
    openedGroup?.api?.setSize({ height: size.initialHeight });
  }
}

/**
 * Reveals and expands the edge group that owns a panel so focusing it shows
 * content. A hidden edge group is made visible first, because expanding a
 * hidden group leaves the panel off screen.
 */
function expandPanelEdgeGroup(
  api: PanelOpenDockApi,
  panel: FocusablePanel | undefined,
): void {
  const location = panel?.api?.location;
  if (location?.type !== "edge" || !location.position) {
    return;
  }

  if (api.isEdgeGroupVisible?.(location.position) === false) {
    api.setEdgeGroupVisible?.(location.position, true);
  }
  api.getEdgeGroup?.(location.position)?.expand();
}

/**
 * Focuses an open panel after expanding its edge group, because Dockview hides panels inside a
 * collapsed edge and focusing does not expand it.
 */
function revealAndFocusPanel(
  api: PanelOpenDockApi,
  panel: FocusablePanel,
): void {
  expandPanelEdgeGroup(api, panel);
  panel.focus();
}

/**
 * Focuses a panel, or adds it with the caller's placement and renderer options when it is closed.
 * Either way its edge group is expanded, because a panel added without a position joins the active
 * group, which may be a collapsed edge.
 */
export function focusOrAddPanel(
  api: PanelOpenDockApi,
  params: AddPanelParams,
): void {
  const panel = api.getPanel(params.id);
  if (panel) {
    revealAndFocusPanel(api, panel);
    return;
  }
  expandPanelEdgeGroup(api, api.addPanel(params) as FocusablePanel | undefined);
}

/**
 * Opens a panel, focuses an existing singleton, or skips when Dockview is unavailable. A board
 * filling the workspace is put away first so the panel is never hidden behind it. A beside target
 * opens the panel in that panel's group, or uses the default placement when it is closed.
 */
export function openOrFocusPanel(
  api: PanelOpenDockApi | undefined,
  panelId: string,
  componentName: string,
  title: string,
  target: PanelOpenTarget = "default",
  params: Record<string, unknown> = {},
): "skipped" | "focused" | "opened" {
  if (!api) {
    return "skipped";
  }
  activeBoardWorkspace.set(null);

  const existingPanel = api.getPanel(panelId);
  if (existingPanel) {
    revealAndFocusPanel(api, existingPanel);
    return "focused";
  }

  const reference =
    typeof target === "object" ? api.getPanel(target.besidePanel) : undefined;
  if (reference) {
    const openedPanel = api.addPanel({
      id: panelId,
      component: componentName,
      title,
      params,
      position: { direction: "within", referencePanel: reference.id },
    }) as FocusablePanel | undefined;
    expandPanelEdgeGroup(api, openedPanel);
    return "opened";
  }

  const placement = typeof target === "object" ? "default" : target;
  const activeGroup = activeGroupForApi(api);
  const size = panelSizeForPlacement(api, placement, activeGroup);
  const openedPanel = api.addPanel({
    id: panelId,
    component: componentName,
    title,
    params,
    position: panelPositionForPlacement(api, placement, activeGroup),
    ...size,
  }) as FocusablePanel | undefined;
  resizeCurrentGroupSplit(activeGroup, openedPanel?.group, placement, size);
  expandPanelEdgeGroup(api, openedPanel);
  return "opened";
}

/** Opens or focuses a panel using the shared panel definition identity. */
export function openOrFocusPanelDefinition(
  api: PanelOpenDockApi | undefined,
  definition: PanelDefinition,
  target: PanelOpenTarget = "default",
): "skipped" | "focused" | "opened" {
  return openOrFocusPanel(
    api,
    definition.panelId,
    definition.componentName,
    definition.title,
    target,
  );
}

/**
 * Opens another instance of a multi-instance panel in a new group to the right of the active
 * one, passing `params` to the new panel, and puts away a board filling the workspace. Returns
 * the new panel's ID, or `undefined` when Dockview is unavailable or the panel is a singleton.
 */
export function openPanelInstance(
  api: PanelOpenDockApi | undefined,
  definition: PanelDefinition,
  params: Record<string, unknown>,
  placement: PanelOpenPlacement = "group-left",
): string | undefined {
  if (!api || definition.singleton !== "multi") {
    return undefined;
  }
  activeBoardWorkspace.set(null);

  const id = newPanelInstanceId(definition);
  const activeGroup = activeGroupForApi(api);
  const size = panelSizeForPlacement(api, placement, activeGroup);
  const openedPanel = api.addPanel({
    id,
    component: definition.componentName,
    title: definition.title,
    params,
    position: panelPositionForPlacement(api, placement, activeGroup),
    ...size,
  }) as FocusablePanel | undefined;
  resizeCurrentGroupSplit(activeGroup, openedPanel?.group, placement, size);
  return id;
}
