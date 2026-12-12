// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import assert from "node:assert/strict";
import test from "node:test";
import { COMMAND_LINE_PANEL_SHORTCUT } from "../features/command-line/panels/command-line.definition";
import { panelDefinitionByName } from "./panel-definitions";
import {
  focusOrAddPanel,
  getPanelOpenShortcut,
  openOrFocusPanel,
  openOrFocusPanelDefinition,
  type PanelOpenDockApi,
  panelOpenPlacementFromExecutionContext,
  panelOpenPlacementFromModifiers,
  panelOpenPlacementLabel,
} from "./panel-open-command";

type AddedPanelParams = Parameters<PanelOpenDockApi["addPanel"]>[0];

/** Creates the smallest Dockview API mock needed by panel-opening tests. */
function createDockApi(
  overrides: Partial<PanelOpenDockApi> = {},
): PanelOpenDockApi {
  return {
    activeGroup: { id: "group-active", height: 200, width: 300 },
    activePanel: {
      id: "panel-active",
      focus: () => {},
    },
    getPanel: () => undefined,
    addPanel: () => {},
    ...overrides,
  };
}

test("maps CommandLine panel to shift-backquote shortcut", () => {
  assert.equal(
    getPanelOpenShortcut("CommandLine"),
    COMMAND_LINE_PANEL_SHORTCUT,
  );
  assert.equal(getPanelOpenShortcut("FixtureGrid"), undefined);
});

test("maps palette modifiers to placement requests", () => {
  assert.equal(panelOpenPlacementFromModifiers(undefined), "default");
  assert.equal(
    panelOpenPlacementFromModifiers({ ctrlKey: true }),
    "group-left",
  );
  assert.equal(
    panelOpenPlacementFromModifiers({ ctrlKey: true, shiftKey: true }),
    "group-right",
  );
  assert.equal(
    panelOpenPlacementFromModifiers({ altKey: true }),
    "split-bottom",
  );
  assert.equal(
    panelOpenPlacementFromModifiers({ altKey: true, shiftKey: true }),
    "split-top",
  );
  assert.equal(panelOpenPlacementFromModifiers({ metaKey: true }), "row-below");
  assert.equal(
    panelOpenPlacementFromModifiers({ metaKey: true, shiftKey: true }),
    "row-above",
  );
  assert.equal(
    panelOpenPlacementFromModifiers({ altKey: true, metaKey: true }),
    "split-right",
  );
  assert.equal(
    panelOpenPlacementFromModifiers({
      altKey: true,
      metaKey: true,
      shiftKey: true,
    }),
    "split-left",
  );
});

test("labels modifier-requested panel placements", () => {
  assert.equal(panelOpenPlacementLabel("default"), undefined);
  assert.equal(panelOpenPlacementLabel("group-left"), "new group right");
  assert.equal(panelOpenPlacementLabel("group-right"), "new group right");
  assert.equal(panelOpenPlacementLabel("row-above"), "new row above");
  assert.equal(panelOpenPlacementLabel("row-below"), "new row below");
  assert.equal(panelOpenPlacementLabel("split-top"), "split above");
  assert.equal(panelOpenPlacementLabel("split-bottom"), "split below");
  assert.equal(panelOpenPlacementLabel("split-left"), "split left");
  assert.equal(panelOpenPlacementLabel("split-right"), "split right");
});

test("only command palette activation can request placement modifiers", () => {
  assert.equal(
    panelOpenPlacementFromExecutionContext({
      source: "shortcut",
      event: { ctrlKey: true },
    }),
    "default",
  );
  assert.equal(
    panelOpenPlacementFromExecutionContext({
      source: "palette",
      event: { ctrlKey: true },
    }),
    "group-left",
  );
});

test("openOrFocusPanel focuses existing panel when present", () => {
  let focusCalls = 0;
  let addCalls = 0;

  const api = createDockApi({
    getPanel: (id) =>
      id === "panel-CommandLine"
        ? {
            id,
            focus: () => {
              focusCalls += 1;
            },
          }
        : undefined,
    addPanel: () => {
      addCalls += 1;
    },
  });

  const result = openOrFocusPanel(
    api,
    "panel-CommandLine",
    "CommandLine",
    "Console",
  );

  assert.equal(result, "focused");
  assert.equal(focusCalls, 1);
  assert.equal(addCalls, 0);
});

/** Verifies an open edge panel is expanded before focus, without adding a second copy. */
test("focusOrAddPanel expands the edge of an open panel before focusing it", () => {
  const calls: string[] = [];
  const api = createDockApi({
    getPanel: (id) => ({
      id,
      api: { location: { position: "bottom", type: "edge" } },
      focus: () => calls.push("focus"),
    }),
    getEdgeGroup: () => ({ expand: () => calls.push("expand") }),
    addPanel: () => calls.push("add"),
  });

  focusOrAddPanel(api, {
    id: "panel-PatchEditor",
    component: "PatchEditor",
    title: "Patch",
    params: {},
  });

  assert.deepEqual(calls, ["expand", "focus"]);
});

/** Verifies a new panel joining a collapsed edge is revealed and keeps the caller's options. */
test("focusOrAddPanel adds a closed panel and expands the edge it lands in", () => {
  const calls: string[] = [];
  const added: unknown[] = [];
  const params = {
    id: "panel-New",
    component: "New",
    title: "New",
    params: {},
    renderer: "onlyWhenVisible" as const,
  };
  const api = createDockApi({
    getPanel: () => undefined,
    getEdgeGroup: () => ({ expand: () => calls.push("expand") }),
    addPanel: (options) => {
      added.push(options);
      return {
        id: options.id,
        api: { location: { position: "right", type: "edge" } },
        focus: () => {},
      };
    },
  });

  focusOrAddPanel(api, params);

  assert.deepEqual(added, [params]);
  assert.deepEqual(calls, ["expand"]);
});

/** Verifies edge-docked singleton panels are revealed before focus returns. */
test("openOrFocusPanel expands edge group for existing edge panel", () => {
  let focusCalls = 0;
  let expandCalls = 0;

  const api = createDockApi({
    getPanel: (id) =>
      id === "panel-CommandLine"
        ? {
            id,
            api: {
              location: {
                position: "bottom",
                type: "edge",
              },
            },
            focus: () => {
              focusCalls += 1;
            },
          }
        : undefined,
    getEdgeGroup: (position) =>
      position === "bottom"
        ? {
            expand: () => {
              expandCalls += 1;
            },
          }
        : undefined,
  });

  const result = openOrFocusPanel(
    api,
    "panel-CommandLine",
    "CommandLine",
    "Console",
  );

  assert.equal(result, "focused");
  assert.equal(expandCalls, 1);
  assert.equal(focusCalls, 1);
});

/** Verifies a hidden edge group is made visible before it is expanded. */
test("openOrFocusPanel reveals a hidden edge group before expanding it", () => {
  const calls: string[] = [];
  let rightVisible = false;

  const api = createDockApi({
    getPanel: (id) =>
      id === "panel-PropertiesInspector"
        ? {
            id,
            api: { location: { position: "right", type: "edge" } },
            focus: () => {
              calls.push("focus");
            },
          }
        : undefined,
    isEdgeGroupVisible: (position) =>
      position === "right" ? rightVisible : true,
    setEdgeGroupVisible: (position, visible) => {
      calls.push(`visible:${position}:${visible}`);
      rightVisible = visible;
    },
    getEdgeGroup: (position) => ({
      expand: () => {
        calls.push(`expand:${position}`);
      },
    }),
  });

  const result = openOrFocusPanel(
    api,
    "panel-PropertiesInspector",
    "PropertiesInspector",
    "Properties",
  );

  assert.equal(result, "focused");
  assert.deepEqual(calls, ["visible:right:true", "expand:right", "focus"]);
});

/** Verifies an already visible edge group is expanded without toggling visibility. */
test("openOrFocusPanel leaves visible edge groups visible", () => {
  const calls: string[] = [];

  const api = createDockApi({
    addPanel: () => ({
      id: "panel-CommandLine",
      api: { location: { position: "bottom", type: "edge" } },
      focus: () => {},
    }),
    isEdgeGroupVisible: () => true,
    setEdgeGroupVisible: (position, visible) => {
      calls.push(`visible:${position}:${visible}`);
    },
    getEdgeGroup: (position) => ({
      expand: () => {
        calls.push(`expand:${position}`);
      },
    }),
  });

  const result = openOrFocusPanel(
    api,
    "panel-CommandLine",
    "CommandLine",
    "Console",
  );

  assert.equal(result, "opened");
  assert.deepEqual(calls, ["expand:bottom"]);
});

test("openOrFocusPanel opens panel when not present", () => {
  const addedPanels: AddedPanelParams[] = [];

  const api = createDockApi({
    addPanel: (params) => {
      addedPanels.push(params);
    },
  });

  const result = openOrFocusPanel(
    api,
    "panel-CommandLine",
    "CommandLine",
    "Console",
  );

  assert.equal(result, "opened");
  assert.deepEqual(addedPanels[0], {
    id: "panel-CommandLine",
    component: "CommandLine",
    title: "Console",
    params: {},
    position: undefined,
  });
});

/** Verifies definition-based opens use source-of-truth panel identity fields. */
test("openOrFocusPanelDefinition opens panel from shared definition", () => {
  const addedPanels: AddedPanelParams[] = [];

  const api = createDockApi({
    addPanel: (params) => {
      addedPanels.push(params);
    },
  });

  const result = openOrFocusPanelDefinition(
    api,
    panelDefinitionByName("GroupsPanel"),
  );

  assert.equal(result, "opened");
  assert.deepEqual(addedPanels[0], {
    id: "panel-Groups",
    component: "GroupsPanel",
    title: "Groups",
    params: {},
    position: undefined,
  });
});

test("openOrFocusPanel opens neighboring groups beside the active group", () => {
  const addedPanels: AddedPanelParams[] = [];

  const api = createDockApi({
    addPanel: (params) => {
      addedPanels.push(params);
    },
  });

  const result = openOrFocusPanel(
    api,
    "panel-Patch",
    "Patch",
    "Patch",
    "group-left",
  );

  assert.equal(result, "opened");
  assert.deepEqual(addedPanels[0], {
    id: "panel-Patch",
    component: "Patch",
    title: "Patch",
    params: {},
    position: {
      direction: "right",
      referenceGroup: "group-active",
    },
  });
});

test("openOrFocusPanel opens neighboring rows around the active group", () => {
  const addedPanels: AddedPanelParams[] = [];

  const api = createDockApi({
    addPanel: (params) => {
      addedPanels.push(params);
    },
  });

  const result = openOrFocusPanel(
    api,
    "panel-Patch",
    "Patch",
    "Patch",
    "row-below",
  );

  assert.equal(result, "opened");
  assert.deepEqual(addedPanels[0]?.position, {
    direction: "below",
  });
  assert.equal(addedPanels[0]?.initialHeight, undefined);
  assert.equal(addedPanels[0]?.initialWidth, undefined);
});

test("openOrFocusPanel splits the current group horizontally", () => {
  const addedPanels: AddedPanelParams[] = [];
  const resizeCalls: Array<{ height?: number; width?: number }> = [];
  const activeGroup = {
    id: "group-active",
    api: {
      setSize: (size: { height?: number; width?: number }) =>
        resizeCalls.push(size),
    },
    height: 200,
    width: 300,
  };
  const openedGroup = {
    id: "group-opened",
    api: {
      setSize: (size: { height?: number; width?: number }) =>
        resizeCalls.push(size),
    },
    height: 200,
    width: 300,
  };

  const api = createDockApi({
    activeGroup,
    addPanel: (params) => {
      addedPanels.push(params);
      return { id: params.id, focus: () => {}, group: openedGroup };
    },
  });

  const result = openOrFocusPanel(
    api,
    "panel-Patch",
    "Patch",
    "Patch",
    "split-bottom",
  );

  assert.equal(result, "opened");
  assert.deepEqual(addedPanels[0]?.position, {
    direction: "below",
    referenceGroup: "group-active",
  });
  // Each half gets the 200px group less the 16px gutter between them.
  assert.equal(addedPanels[0]?.initialHeight, 92);
  assert.equal(addedPanels[0]?.initialWidth, undefined);
  assert.deepEqual(resizeCalls, [{ height: 92 }, { height: 92 }]);
});

test("openOrFocusPanel splits the current group vertically", () => {
  const addedPanels: AddedPanelParams[] = [];
  const resizeCalls: Array<{ height?: number; width?: number }> = [];
  const activeGroup = {
    id: "group-active",
    api: {
      setSize: (size: { height?: number; width?: number }) =>
        resizeCalls.push(size),
    },
    height: 200,
    width: 300,
  };
  const openedGroup = {
    id: "group-opened",
    api: {
      setSize: (size: { height?: number; width?: number }) =>
        resizeCalls.push(size),
    },
    height: 200,
    width: 300,
  };

  const api = createDockApi({
    activeGroup,
    addPanel: (params) => {
      addedPanels.push(params);
      return { id: params.id, focus: () => {}, group: openedGroup };
    },
  });

  const leftResult = openOrFocusPanel(
    api,
    "panel-PatchLeft",
    "Patch",
    "Patch Left",
    "split-left",
  );
  const rightResult = openOrFocusPanel(
    api,
    "panel-PatchRight",
    "Patch",
    "Patch Right",
    "split-right",
  );

  assert.equal(leftResult, "opened");
  assert.equal(rightResult, "opened");
  assert.deepEqual(addedPanels[0]?.position, {
    direction: "left",
    referenceGroup: "group-active",
  });
  assert.deepEqual(addedPanels[1]?.position, {
    direction: "right",
    referenceGroup: "group-active",
  });
  assert.equal(addedPanels[0]?.initialHeight, undefined);
  // Each half gets the 300px group less the 16px gutter between them.
  assert.equal(addedPanels[0]?.initialWidth, 142);
  assert.equal(addedPanels[1]?.initialHeight, undefined);
  assert.equal(addedPanels[1]?.initialWidth, 142);
  assert.deepEqual(resizeCalls, [
    { width: 142 },
    { width: 142 },
    { width: 142 },
    { width: 142 },
  ]);
});

test("openOrFocusPanel skips when dock api is unavailable", () => {
  const result = openOrFocusPanel(
    undefined,
    "panel-CommandLine",
    "CommandLine",
    "Console",
  );

  assert.equal(result, "skipped");
});

/** Opening beside a panel adds a tab to that panel's group and passes editor params through. */
test("openOrFocusPanel opens beside a named panel's group", () => {
  const added: AddedPanelParams[] = [];
  const api = createDockApi({
    getPanel: (id) =>
      id === "panel-TimelinesPanel"
        ? { id: "panel-TimelinesPanel", focus: () => {} }
        : undefined,
    addPanel: (params) => {
      added.push(params);
    },
  });

  const result = openOrFocusPanel(
    api,
    "panel-Timeline-1",
    "Timeline",
    "Timeline 1",
    { besidePanel: "panel-TimelinesPanel" },
    { initialTimelineUid: "1" },
  );

  assert.equal(result, "opened");
  assert.deepEqual(added[0].position, {
    direction: "within",
    referencePanel: "panel-TimelinesPanel",
  });
  assert.deepEqual(added[0].params, { initialTimelineUid: "1" });
});

/** A beside target whose panel is closed opens exactly where the palette's default placement would. */
test("openOrFocusPanel uses default placement when the beside panel is closed", () => {
  const added: AddedPanelParams[] = [];
  const api = createDockApi({
    addPanel: (params) => {
      added.push(params);
    },
  });

  openOrFocusPanel(api, "panel-Timeline-1", "Timeline", "Timeline 1", {
    besidePanel: "panel-TimelinesPanel",
  });
  openOrFocusPanel(api, "panel-Timeline-2", "Timeline", "Timeline 2");

  const { id: _besideId, title: _besideTitle, ...beside } = added[0];
  const { id: _defaultId, title: _defaultTitle, ...placed } = added[1];
  assert.deepEqual(beside, placed);
});
