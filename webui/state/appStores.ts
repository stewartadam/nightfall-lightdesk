// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

/// <reference types="vite/client" />

import { deepMap } from "@nanostores/deepmap";
import type { DockviewApi } from "dockview";
import { atom } from "nanostores";
import type { FramePacingSnapshot } from "../features/visualizer";
import {
  appendConsoleScrollbackEntry,
  type ConsoleScrollbackEntry,
  createImmediateErrorConsoleScrollbackEntry,
  createPendingConsoleScrollbackEntry,
  DEFAULT_CONSOLE_SCROLLBACK_LIMIT,
  markPendingConsoleScrollbackEntriesUnknown,
  resolveConsoleScrollbackEntryByCorrelation,
  upsertPendingConsoleScrollbackEntry,
} from "../lib/console-scrollback";
import type { BrowserDemoRuntimeInfo } from "../lib/engine-runtime-protocol";
import { setStoreAction } from "../lib/nanostore-action";
import { registerPanelTabStatus } from "../lib/panel-tab-status";
import type { ParameterStreamStats } from "../lib/parameter-stream";
import type { ReferenceListByOwner } from "../lib/reference-list";
import type { SelectionTarget } from "../lib/selection-targets";
import { testHooksEnabled } from "../lib/test-mode";
import type { LayerState } from "../lib/ws/types";
import type * as types from "../types";
import type * as flowTypes from "../types/index";
import {
  clearNotificationHistory,
  notificationHistory,
  pushToast,
} from "./notifications";
import {
  $agentAccessState,
  $availableNetworkInterfaces,
  $availableUsbDmxDevices,
  $backupState,
  $externalControlState,
  $networkInterfaceStatus,
  $settings,
  $telemetryState,
  $usbDmxTargetStates,
} from "./settings";

/** Smoothed backend diagnostic values keyed by diagnostic path; see `METRIC_PATHS`. */
export type EngineMetrics = Record<string, number>;

/** Diagnostic paths the backend records for the values the UI presents. */
export const METRIC_PATHS = {
  fps: "fps",
  frameTimeMs: "frame_time",
  entityCount: "entity_count",
  framepaceTimeMs: "framepace/frame_time_ms",
  framepaceOversleepMs: "framepace/oversleep_ms",
  framepaceOverrunMs: "framepace/overrun_ms",
  activeLayers: "compositor/layers",
  activeUniverses: "fixtures/output_universes",
  artnetSendTimeMs: "output_artnet/send_ms",
  artnetUniverseCount: "output_artnet/universes",
  sacnSendTimeMs: "output_sacn/send_ms",
  sacnUniverseCount: "output_sacn/universes",
  parameterStateBuildMs: "fixtures/parameter_state/build_ms",
  parameterStateBroadcastMs: "fixtures/parameter_state/broadcast_ms",
  layerStackBuildMs: "fixtures/layer_stack/build_ms",
  layerStackTransitionBuildMs: "fixtures/layer_stack/transition_build_ms",
  layerStackBroadcastMs: "fixtures/layer_stack/broadcast_ms",
} as const;

export interface UndoState {
  can_undo: boolean;
  can_redo: boolean;
  undo_description: string | null;
  redo_description: string | null;
  undo_depth: number;
  redo_depth: number;
  undo_stack: types.UndoStackEntryMessage[];
  redo_stack: types.UndoStackEntryMessage[];
}

export type ElementParameterRow = {
  elementIndex: number; // 1-based element number (e.g., 1, 2, 3)
  color: string;
  raw: Record<string, number>; // output values for this element
  absolute?: Record<string, types.ParameterValue>; // absolute values for this element
  relative?: Record<string, types.ParameterValue>; // relative values for this element
};

export type ParameterRow = {
  uid: string;
  color: string;
  raw: Record<string, number>; // aggregated output values (uses last element's value for conflicts)
  absolute?: Record<string, types.ParameterValue>; // aggregated absolute values
  relative?: Record<string, types.ParameterValue>; // aggregated relative values
  elements?: ElementParameterRow[]; // per-element data (only present if fixture has >1 element)
  conflicts?: Set<string>; // attributes with conflicting values across elements
};

/** Map of fixture UID to parameter row for O(1) lookups */
export type ParameterMap = Map<string, ParameterRow>;

type ProgrammerAttributeValue = {
  value?: number;
  isPercentage: boolean;
  isRelative: boolean;
  marker?: "release" | "block" | "hold";
  blueprintSource?: types.OutboundBlueprintValueSource;
};

export type ElementProgrammerRow = {
  elementIndex: number; // 1-based element number (e.g., 1, 2, 3)
  attributes: Record<string, ProgrammerAttributeValue>;
};

export type ProgrammerRow = {
  fixtureUid: string;
  attributes: Record<string, ProgrammerAttributeValue>; // aggregated attributes (uses last element's value for conflicts)
  elements?: ElementProgrammerRow[]; // per-element data (only present if fixture has >1 element)
  conflicts?: Set<string>; // attributes with conflicting values across elements
};

// Map types for efficient UID-based lookups
export interface TimelineMap {
  [id: string]: types.Timeline;
}
export interface TimelineRecordingStateMap {
  [timelineId: string]: types.TimelineRecordingState;
}
export interface TimelineRecordingPreviewMap {
  [timelineId: string]: types.TimelineRecordingPreview;
}
export interface TimelineStopEvent {
  timelineId: number;
  revision: number;
}
export interface TimelineLookaheadActionStatusMap {
  [timelineUid: string]: Record<string, types.TimelineLookaheadActionStatus>;
}
/** Builds the per-timeline key that identifies one action across its track. */
export function timelineActionKey(trackId: string, actionId: string): string {
  return JSON.stringify([trackId, actionId]);
}

/** Backend-planned cue of each Go, Back, and jump action, keyed by timeline UID then by {@link timelineActionKey}. */
export interface TimelinePlannedCuesByActionMap {
  [timelineUid: string]: Record<string, types.TimelinePlannedCue>;
}
export interface TimelineBeatgridProposalMap {
  [timelineUid: string]: types.BeatgridProposal;
}
type TimelineBeatgridDetectionPhase = "idle" | "detecting" | "ready" | "failed";
interface TimelineBeatgridDetectionState {
  phase: TimelineBeatgridDetectionPhase;
  requestId?: string;
  error?: string;
}
export interface TimelineBeatgridDetectionMap {
  [timelineUid: string]: TimelineBeatgridDetectionState;
}
interface TimelineBeatgridPreviewState {
  mode?: "proposal" | "shift";
  requestId?: string;
  beatsPerBar: number;
  downbeatOffset: number;
  markers: types.BeatMarker[];
}
export interface TimelineBeatgridPreviewMap {
  [timelineUid: string]: TimelineBeatgridPreviewState;
}
interface TimelineBeatgridShiftState {
  active: boolean;
}
interface TimelineBeatgridShiftMap {
  [timelineUid: string]: TimelineBeatgridShiftState;
}
export type CueMap = { [uid: string]: types.Cue };
export type CueDurationProfileMap = {
  [uid: string]: types.CueDurationProfileMessage;
};
export type SequenceLookaheadStateMap = {
  [uid: string]: types.SequenceLookaheadStateMessage;
};
export type SequenceMap = { [uid: string]: types.Sequence };
export type ColorPathMap = { [uid: string]: types.ColorPath };
export type ColorPathDefaultList = types.ColorPathDefault[];
export type ClipMap = {
  [uid: string]: [types.Clip, boolean];
};
export type FixtureMap = { [uid: string]: types.Fixture };
export type SceneObjectMap = { [uid: string]: types.SceneObject };
export type GroupMap = { [uid: string]: types.Group };
export type MasterMap = { [uid: string]: types.Master };
export type BoardMap = { [uid: string]: types.Board };
export type MacroMap = { [uid: string]: types.Macro };
/** Resolved buttons per board, keyed by board UID and then element UID. */
export type BoardStatusMap = {
  [boardUid: string]: { [elementUid: string]: types.BoardItem[] };
};
export type FxMap = { [uid: string]: types.Fx };
export type StepFxMap = { [uid: string]: types.StepFx };
export type FxModuleMap = { [uid: string]: types.StoredFxModule };
export type FlowMap = { [uid: string]: flowTypes.FlowDefinition };
export type TimecodeMap = {
  [id: string]: [types.Timecode, types.TimecodeState];
};
export type FlowPortValueMap = {
  [flowId: number]: { [portRef: string]: flowTypes.FlowValue };
};
export type FlowTriggerTickMap = {
  [flowId: number]: { [nodeId: number]: number };
};
export type BlueprintMap = { [uid: string]: types.Blueprint };
export type BlueprintDependencyMap = { [uid: string]: string[] };

/** Active instances indexed by instance_id (UUID string) */
export type ActiveInstancesMap = { [instanceId: string]: types.InstanceInfo };
export type FaderState = types.FaderSnapshot;
export interface LayerNavigationRequest {
  layerIndex: number;
  fixtureUid: string;
  elementIndex?: number;
  requestId: number;
}
export interface LayerObjectNavigationRequest {
  layerIndex: number;
  requestId: number;
}
export interface DmxRouteNavigationRequest {
  routeId: string;
  requestId: number;
}
export interface SequenceNavigationRequest {
  sequenceUid: string;
  requestId: number;
}
export interface SceneObjectNavigationRequest {
  sceneObjectUid: string;
  requestId: number;
}

// Application
export const dockApi = atom<DockviewApi | undefined>(undefined);

// Toolbar
export const serverVersion = atom<string>("");
export const wsLatency = atom<number>(0);
export const parameterUpdateTimestamp = atom<number>(0);
/** Observable browser media state used by diagnostics. */
export interface BrowserDemoAudioState {
  session: number;
  status: "unloaded" | "ready" | "playing" | "paused";
  positionMs: number;
}

/** Current effects-host state for the active embedded engine session. */
export const browserDemoAudioState = atom<BrowserDemoAudioState>({
  session: 0,
  status: "unloaded",
  positionMs: 0,
});

/** Latest worker-local runtime measurements when the embedded demo adapter is active. */
export const browserDemoRuntimeInfo = atom<BrowserDemoRuntimeInfo | null>(null);
/** Capabilities published by the authoritative runtime during each resync. */
export const runtimeCapabilities = atom<types.RuntimeCapabilities | null>(null);

/** Indicates that the current backend session has sent a cue definition snapshot. */
export const cueDefinitionsLoaded = atom<boolean>(false);
/** Indicates that the current backend session has sent a sequence definition snapshot. */
export const sequenceDefinitionsLoaded = atom<boolean>(false);
/** Indicates that the current backend session has sent a timeline definition snapshot. */
export const timelineDefinitionsLoaded = atom<boolean>(false);
export const cues = deepMap<CueMap>({});
export const cueDurationProfiles = deepMap<CueDurationProfileMap>({});
export const sequenceLookaheadStates = deepMap<SequenceLookaheadStateMap>({});
export const sequences = deepMap<SequenceMap>({});
export const colorPaths = deepMap<ColorPathMap>({});
export const colorPathDefaults = atom<ColorPathDefaultList>([]);
export const clips = deepMap<ClipMap>({});
/** Live clip launches waiting for the next beat or bar, keyed by clip ID. */
export const armedLaunches = atom<Record<number, types.ArmedLaunch>>({});
export const fixtures = deepMap<FixtureMap>({});

/** Scene objects (trusses, audience, stage elements, etc.) keyed by UID */
export const sceneObjects = deepMap<SceneObjectMap>({});

/** Geometry data for fixtures, keyed by fixture UID */
export type FixtureGeometryMap = { [uid: string]: types.FixtureGeometry };
export const fixtureGeometries = deepMap<FixtureGeometryMap>({});
export const fixtureLibrary = atom<types.AvailableFixtureInfo[]>([]);
/** Definition files in the fixture library folders that failed to load. */
export const unloadableFixtureFiles = atom<types.UnloadableFixtureFile[]>([]);
/** Fixture-editor drafts open on the backend, shared by every client, in draft id order. */
export const fixtureDrafts = atom<types.FixtureDraftView[]>([]);

/** Canonical backend-provided attribute presentation metadata. */
export const attributeMetadata = atom<types.AttributeMetadata[]>([]);

/**
 * Latest fixture profile response (for fixture library preview).
 * Updated when GetFixtureProfile command returns.
 */
export const fixtureProfile = atom<types.GetFixtureProfileResponse | null>(
  null,
);

/** Available objects in the object library */
export const objectLibrary = atom<types.AvailableObjectInfo[]>([]);

/**
 * Latest object profile response (for object library preview).
 * Updated when GetObjectProfile command returns.
 */
export const objectProfile = atom<types.GetObjectProfileResponse | null>(null);
export const groups = deepMap<GroupMap>({});
export const masters = deepMap<MasterMap>({});
export const boards = atom<BoardMap>({});
export const boardStates = atom<BoardStatusMap>({});
export const macros = atom<MacroMap>({});
/** Macro bodies running right now, with the statement each one is on. */
export const macroRuns = atom<types.MacroRunStatus[]>([]);
/** Parameters held at a fixed value over all playback, ordered by fixture, element and attribute. */
export const parkedParameters = atom<types.ParkedParameter[]>([]);
export const fx = deepMap<FxMap>({});
export const stepFx = deepMap<StepFxMap>({});
export const fxModules = deepMap<FxModuleMap>({});
export const availableFxModules = atom<types.AvailableFxModuleInfo[]>([]);
export const flows = deepMap<FlowMap>({});
export const flowDefinitionsRevision = atom<number>(0);
export const blueprints = deepMap<BlueprintMap>({});
export const blueprintDependencies = deepMap<BlueprintDependencyMap>({});
export const flowPortValues = atom<FlowPortValueMap>({});
export const flowTriggerTicks = atom<FlowTriggerTickMap>({});
export const flowNodeTemplates = atom<flowTypes.FlowNodeDescriptor[]>([]);

/**
 * Parameter state store (throttled).
 * For reactive UI components that subscribe via useStore().
 * Updates are throttled to ~20fps to avoid overwhelming UI panels.
 */
export const parameters = atom<ParameterMap>(new Map());

/** Get parameters for a specific fixture by ID */
function getFixtureById(id: number): types.Fixture | undefined {
  const fixtureMap = fixtures.get();
  for (const fixture of Object.values(fixtureMap)) {
    if (fixture.identifiers.id === id) {
      return fixture;
    }
  }
  return undefined;
}

/** Per-element output map for visualizer: uid -> array of element outputs (index = element number) */
export type ParameterOutputMap = Map<string, Record<string, number>[]>;
/** Read-only engine snapshot; publishers replace the map when output changes. */
export type ParameterOutputSnapshot = ReadonlyMap<
  string,
  Record<string, number>[]
>;
/**
 * Immediate parameter output for non-reactive hot paths.
 * Updated synchronously on every WebSocket message with minimal processing.
 * Use `getParametersImmediate()` in animation loops for the latest output data.
 * Only contains output values (not absolute/relative/color) for performance.
 */
const parametersImmediateHolder = {
  current: new Map<string, Record<string, number>[]>(),
};

/**
 * Returns the latest immutable snapshot without subscribing to nanostore
 * updates. Renderers convert it only when its identity changes, so publish
 * changes through {@link setParametersImmediate} rather than mutating it.
 */
export function getParametersImmediate(): ParameterOutputSnapshot {
  return parametersImmediateHolder.current;
}

/** Replaces the non-reactive parameter output snapshot used by render hot paths. */
export function setParametersImmediate(map: ParameterOutputMap): void {
  parametersImmediateHolder.current = map;
}
export const routes = atom<types.RoutesSnapshot>({
  input: [],
  output: [],
  disabled: [],
  overlap: { input: [], output: [], disabled: [], universes: [] },
});
export const routeValidationSettings = atom<types.RouteValidationSettings>({
  mode: "Strict" as types.RouteValidationMode,
});
export const dmxRouteNavigationRequest = atom<DmxRouteNavigationRequest | null>(
  null,
);
export const programmerState = atom<ProgrammerRow[]>([]);

/** Active fixture selection in the programmer (resolved UIDs) */
export const programmerSelection = atom<string[]>([]);

/** Active scene-object selection owned by visualizer workflows. */
export const visualizerSceneObjectSelection = atom<string[]>([]);

/** Rows currently targeted for editing in patch or scene-object panels. */
export const visualizerEditSelection = atom<string[]>([]);

/** Active spatial selection definition in the programmer. */
export const programmerSpatialSelection = atom<types.SpatialSelection | null>(
  null,
);

/** Resolved runtime view of the active programmer spatial selection. */
export const programmerResolvedSelection = atom<types.ResolvedSelection | null>(
  null,
);
/** Active spatial-selection span targets highlighted in the visualizer. */
export const activeSelectionSpanTargets = atom<SelectionTarget[]>([]);
export const timecodes = deepMap<TimecodeMap>({});
export const timelines = deepMap<TimelineMap>({});
export const timelineStopEvent = atom<TimelineStopEvent | undefined>();
export const timelineRecordingStates = deepMap<TimelineRecordingStateMap>({});
export const timelineRecordingPreviews = deepMap<TimelineRecordingPreviewMap>(
  {},
);
export const timelineLookaheadActionStatuses =
  deepMap<TimelineLookaheadActionStatusMap>({});
export const timelinePlannedCuesByAction =
  deepMap<TimelinePlannedCuesByActionMap>({});
export const timelineBeatgridProposals = deepMap<TimelineBeatgridProposalMap>(
  {},
);
export const timelineBeatgridDetectionStatus =
  deepMap<TimelineBeatgridDetectionMap>({});
export const timelineBeatgridPreview = deepMap<TimelineBeatgridPreviewMap>({});
const timelineBeatgridShiftState = deepMap<TimelineBeatgridShiftMap>({});
export const layerStack = atom<LayerState[]>([]);
export const layerNavigationRequest = atom<LayerNavigationRequest | null>(null);
export const layerObjectNavigationRequest =
  atom<LayerObjectNavigationRequest | null>(null);
export const sequenceNavigationRequest = atom<SequenceNavigationRequest | null>(
  null,
);
export const sceneObjectNavigationRequest =
  atom<SceneObjectNavigationRequest | null>(null);

/** Active instances map (instance_id -> InstanceInfo) */
export const activeInstances = deepMap<ActiveInstancesMap>({});
/** Backend-owned fader bank snapshots, ordered by fader index. */
export const faders = atom<FaderState[]>([]);
export const engineMetrics = atom<EngineMetrics | null>(null);
/** Network outputs whose last sends failed, one entry per physical output. */
export const networkOutputSendFailures = atom<types.NetworkOutputSendFailure[]>(
  [],
);
/** Clock anchors of the running Step FX editor previews. */
export const stepFxPreviews = atom<types.StepFxPreviewPlaybackStatus[]>([]);

// Bindable action catalog published by backend domains
export const actionCatalog = atom<types.ActionCatalogEntry[]>([]);
/** Latest client-hosted action invocation forwarded from a MIDI or OSC mapping. */
export const clientActionInvocation = atom<types.ClientActionInvocation | null>(
  null,
);
/** Recent failed action invocations from any surface, newest first. */
export const actionInvocationFailures = atom<types.ActionInvocationFailure[]>(
  [],
);

/** Audio inputs the engine can read LTC from, as last discovered by the backend. */
export const audioInputDevices = atom<types.AudioInputDevice[]>([]);

// MIDI input state
export const midiDevices = atom<types.MidiDevice[]>([]);
/** Controller profiles of connected and mapped MIDI devices, one per device name. */
export const midiDeviceProfiles = atom<types.MidiDeviceProfile[]>([]);
export const midiMappings = atom<types.MidiMapping[]>([]);
export const midiLastEvent = atom<types.MidiLastEvent | null>(null);
/** MIDI mappings that cannot currently invoke their action, as diagnosed by the backend. */
export const midiMappingDiagnostics = atom<types.BindingDiagnostic[]>([]);
export const oscSources = atom<types.OscSource[]>([]);
export const oscMappings = atom<types.OscMapping[]>([]);
/** OSC mappings that cannot currently invoke their action, as diagnosed by the backend. */
export const oscMappingDiagnostics = atom<types.BindingDiagnostic[]>([]);
export const oscLastEvent = atom<types.OscLastEvent | null>(null);
export const oscListenerStatus = atom<types.OscListenerStatus | null>(null);
/**
 * MIDI controls the backend reported touched in one frame while mapping mode is active.
 *
 * Unlike `midiLastEvent`, every batch is delivered, so mapping mode arms from these.
 */
export const midiControlTouches = atom<types.MidiLastEvent[]>([]);
/**
 * MIDI devices the backend last announced as newly connected and not yet mapped by the show.
 *
 * Each announcement is a new value, so listeners see every one, even a repeat.
 */
export const midiDetectedDevices = atom<string[]>([]);
/**
 * OSC messages the backend reported in one frame while mapping mode is active.
 *
 * Unlike `oscLastEvent`, every batch is delivered, so mapping mode arms from these.
 */
export const oscControlTouches = atom<types.OscLastEvent[]>([]);
/**
 * How many clients are mapping controllers, which pauses MIDI and OSC actions while
 * non-zero, and the loaded show's generation (empty until the backend reports it).
 */
export const controllerMappingMode = atom<types.ControllerMappingModeState>({
  mapping_clients: 0,
  show_generation: "",
});

// Every output and input DMX universe, without channel values
export const dmxUniverseList = atom<types.DmxUniverseSummary[]>([]);
// Channel values of the universes this client watches (see lib/dmx-universe-watch.ts)
export const dmxUniverseChannels = atom<types.DmxUniverseChannels[]>([]);
// Universes whose channel values this client asks the backend for
export const dmxUniverseWatch = atom<types.DmxUniverseKey[]>([]);
// Reference counts and missing references across the show, broadcast by the backend
export const referenceHealth = atom<types.ReferenceHealth>({
  summary: {
    object_count: 0,
    reference_count: 0,
    issue_count: 0,
    prunable_issue_count: 0,
    affected_object_count: 0,
  },
  issues: [],
});
// Every reference in the show by owning object, sent only while referenceListWatch is set
export const referenceList = atom<ReferenceListByOwner>(new Map());
// Whether this client asks the backend for referenceList (see features/references/services)
export const referenceListWatch = atom(false);
export const inputContributionTrace = atom<types.OutboundInputContribution[]>(
  [],
);

/** Last show tempo received from the engine, with its local receive time for extrapolation. */
export interface ShowTempoState {
  snapshot: types.TempoSnapshot;
  /** Whether live clip launches wait for the next beat or bar. */
  launchQuantize: types.LaunchQuantize;
  receivedAtMs: number;
}
export const showTempo = atom<ShowTempoState | undefined>(undefined);

// Undo/Redo state
export const undoState = atom<UndoState>({
  can_undo: false,
  can_redo: false,
  undo_description: null,
  redo_description: null,
  undo_depth: 0,
  redo_depth: 0,
  undo_stack: [],
  redo_stack: [],
});

// Smoothed engine metrics (EMA over ~1 second for stable display)
export interface SmoothedEngineMetrics {
  fps: number;
  frameTimeMs: number;
  framepaceTimeMs: number;
  framepaceOversleepMs: number;
  framepaceOverrunMs: number;
  artnetSendTimeMs: number;
  sacnSendTimeMs: number;
  parameterStateBuildMs: number;
  parameterStateBroadcastMs: number;
  layerStackBuildMs: number;
  layerStackTransitionBuildMs: number;
  layerStackBroadcastMs: number;
}

/** Diagnostic path each smoothed metric follows. */
const SMOOTHED_METRIC_PATHS: Record<keyof SmoothedEngineMetrics, string> = {
  fps: METRIC_PATHS.fps,
  frameTimeMs: METRIC_PATHS.frameTimeMs,
  framepaceTimeMs: METRIC_PATHS.framepaceTimeMs,
  framepaceOversleepMs: METRIC_PATHS.framepaceOversleepMs,
  framepaceOverrunMs: METRIC_PATHS.framepaceOverrunMs,
  artnetSendTimeMs: METRIC_PATHS.artnetSendTimeMs,
  sacnSendTimeMs: METRIC_PATHS.sacnSendTimeMs,
  parameterStateBuildMs: METRIC_PATHS.parameterStateBuildMs,
  parameterStateBroadcastMs: METRIC_PATHS.parameterStateBroadcastMs,
  layerStackBuildMs: METRIC_PATHS.layerStackBuildMs,
  layerStackTransitionBuildMs: METRIC_PATHS.layerStackTransitionBuildMs,
  layerStackBroadcastMs: METRIC_PATHS.layerStackBroadcastMs,
};

const EMA_ALPHA = 0.05; // ~20 samples to stabilize at 44Hz = ~0.5s response time
let smoothedValues: SmoothedEngineMetrics = {
  fps: 0,
  frameTimeMs: 0,
  framepaceTimeMs: 0,
  framepaceOversleepMs: 0,
  framepaceOverrunMs: 0,
  artnetSendTimeMs: 0,
  sacnSendTimeMs: 0,
  parameterStateBuildMs: 0,
  parameterStateBroadcastMs: 0,
  layerStackBuildMs: 0,
  layerStackTransitionBuildMs: 0,
  layerStackBroadcastMs: 0,
};

export const smoothedEngineMetrics =
  atom<SmoothedEngineMetrics>(smoothedValues);

// Subscribe to raw metrics and apply EMA smoothing
engineMetrics.subscribe((raw) => {
  if (!raw) return;

  const applyEma = (
    current: number,
    newVal: number | undefined | null,
  ): number => {
    if (newVal === undefined || newVal === null) return current;
    if (current === 0) return newVal; // Initialize on first value
    return EMA_ALPHA * newVal + (1 - EMA_ALPHA) * current;
  };

  smoothedValues = Object.fromEntries(
    (Object.keys(SMOOTHED_METRIC_PATHS) as (keyof SmoothedEngineMetrics)[]).map(
      (key) => [
        key,
        applyEma(smoothedValues[key], raw[SMOOTHED_METRIC_PATHS[key]]),
      ],
    ),
  ) as unknown as SmoothedEngineMetrics;

  setStoreAction(
    smoothedEngineMetrics,
    "Update Smoothed Engine Metrics",
    smoothedValues,
  );
});

// WebSocket statistics
interface WsTypeStats {
  count: number;
  dropped: number;
  avgDecodeMs: number;
  avgProcessMs?: number;
  ratePerSec: number;
}

export interface WsStats {
  worker: {
    totalMessages: number;
    droppedMessages: number;
    avgDecodeMs: number;
    queueDepth: number;
    lastStagedDeliveryMessageId: number;
    parameterStream?: ParameterStreamStats;
    processing?: PerformanceMeasureStats;
  };
  main: {
    processedCount: number;
    droppedCount: number;
    lastDeliveryLagMs: number;
    avgDeliveryLagMs: number;
    maxDeliveryLagMs: number;
    backlogLagging: boolean;
    lastSeenDeliveryMessageId: number;
    pull: WsPullStats;
  };
  byType: Record<string, WsTypeStats>;
  timestamp: number;
}

export interface WsPullStats {
  pullsPerSec: number;
  responsesPerSec: number;
  nonEmptyResponsesPerSec: number;
  messagesPerSec: number;
  parameterStatesPerSec: number;
  lastBatchSize: number;
  cadenceAvgMs: number | null;
  cadenceMinMs: number | null;
  cadenceMaxMs: number | null;
  inFlight: boolean;
}

export const wsStats = atom<WsStats | null>(null);

// Frame timing statistics
export interface FrameStats {
  fps: number;
  avgFrameTimeMs: number;
  droppedFrames: number;
}

export const frameStats = atom<FrameStats | null>(null);

// Long animation frame statistics
export interface LongAnimationFrameStats {
  framesPerSec: number;
  avgDurationMs: number;
  avgBlockingDurationMs: number;
  maxDurationMs: number;
  totalFrames: number;
  totalDurationMs: number;
  totalBlockingDurationMs: number;
  lastDurationMs: number;
  lastBlockingDurationMs: number;
}

export const longAnimationFrameStats = atom<LongAnimationFrameStats | null>(
  null,
);

/**
 * GPU time of each stage of a visualizer frame, in milliseconds. The stages do
 * not overlap, and `other` holds passes that belong to none of them.
 */
export interface GpuStageTimes {
  shadows: number;
  /** Fixtures, stage and the light lookup they are shaded with. */
  scene: number;
  /** Beams and haze. */
  volumetric: number;
  /** Glow around bright light, including its blur passes. */
  bloom: number;
  outlines: number;
  /** Tone mapping, outline compositing and antialiasing. */
  output: number;
  other: number;
}

// Visualizer render statistics
export interface VisualizerStats {
  fps: number;
  updateFixturesMs: number;
  totalRenderMs: number;
  frameToFrameMs: number; // Wall clock time between actual renders
  gpuMs?: number; // GPU timestamp duration; absent when unsupported or unresolved
  /** GPU time per stage, averaged like `gpuMs`; absent whenever pass timings are. */
  gpuStages?: GpuStageTimes;
  /** Unsmoothed pass durations from the most recently completed GPU sample (diagnostics only). */
  gpuPasses?: Record<string, number>;
  /** Active fog resolution, for correlating quality changes with stalls (diagnostics only). */
  atmosphereScale?: number;
  /** Active scene resolution, independent of presentation canvas size (diagnostics only). */
  sceneScale?: number;
  /** Sources excluded from surface shading by the fixed light budget. */
  omittedSurfaceLights?: number;
  reducedPrismEmitters?: number;
  reducedGoboEmitters?: number;
  /**
   * Raw render submission counters; window maximum is not smoothed like FPS.
   * Published only with the `visualizer:framePacing` or `visualizer:inspector`
   * diagnostics flags.
   */
  framePacing?: FramePacingSnapshot;
  renderMode?: "worker" | "main-thread"; // Which rendering mode is active
}

export const visualizerStats = atom<VisualizerStats | null>(null);

export type PerformanceMeasureUnit = "count" | "ms";

export interface PerformanceMeasureStats {
  name: string;
  unit: PerformanceMeasureUnit;
  count: number;
  avgMs: number;
  p90Ms: number;
  p95Ms: number;
  p99Ms: number;
  maxMs: number;
  lastMs: number;
}

export const performanceMeasureStats = atom<
  Record<string, PerformanceMeasureStats>
>({});

// Historical metrics for sparklines (60-second rolling window)
export interface MetricsHistory {
  fps: number[];
  latency: number[];
  frameTime: number[];
  uiFps: number[];
}

export const metricsHistory = atom<MetricsHistory>({
  fps: [],
  latency: [],
  frameTime: [],
  uiFps: [],
});

// Console scrollback
export const consoleScrollback = atom<ConsoleScrollbackEntry[]>([]);

/** Adds a UI-originated command to scrollback while it waits for backend completion. */
export function addPendingConsoleCommand(
  command: string,
  correlationId: string,
  source = "UI",
): void {
  setStoreAction(
    consoleScrollback,
    "Add Pending Console Command",
    appendConsoleScrollbackEntry(
      consoleScrollback.get(),
      createPendingConsoleScrollbackEntry(
        command,
        correlationId,
        Date.now(),
        source,
      ),
      DEFAULT_CONSOLE_SCROLLBACK_LIMIT,
    ),
  );
}

/** Adds or updates a pending command that originated outside the command-line UI. */
export function addExternalConsoleCommand(
  command: string,
  correlationId: string,
  source: string,
): void {
  setStoreAction(
    consoleScrollback,
    "Add External Console Command",
    upsertPendingConsoleScrollbackEntry(
      consoleScrollback.get(),
      command,
      correlationId,
      source,
      DEFAULT_CONSOLE_SCROLLBACK_LIMIT,
    ),
  );
}

/** Adds an immediate scrollback error for a command that could not be sent. */
export function addConsoleSendError(
  command: string,
  errorMessage: string,
): void {
  setStoreAction(
    consoleScrollback,
    "Add Console Send Error",
    appendConsoleScrollbackEntry(
      consoleScrollback.get(),
      createImmediateErrorConsoleScrollbackEntry(command, errorMessage),
      DEFAULT_CONSOLE_SCROLLBACK_LIMIT,
    ),
  );
}

/** Resolves a pending scrollback entry with the backend result for its correlation id. */
export function applyConsoleCommandResult(
  correlationId: string,
  outcome: types.CommandOutcome,
): void {
  setStoreAction(
    consoleScrollback,
    "Apply Console Command Result",
    resolveConsoleScrollbackEntryByCorrelation(
      consoleScrollback.get(),
      correlationId,
      outcome,
    ),
  );
}

/**
 * Flags every scrollback entry still waiting on a result with a warning, for when the client
 * dropped incoming messages and those results may never arrive. A result that does arrive later
 * still settles its entry. The entry for `keepPendingCorrelationId` stays pending.
 */
export function markPendingConsoleCommandsUnknown(
  warningMessage: string,
  keepPendingCorrelationId?: string,
): void {
  setStoreAction(
    consoleScrollback,
    "Mark Pending Console Commands Unknown",
    markPendingConsoleScrollbackEntriesUnknown(
      consoleScrollback.get(),
      warningMessage,
      keepPendingCorrelationId,
    ),
  );
}

/** Removes all command scrollback entries. */
export function clearConsoleScrollback(): void {
  setStoreAction(consoleScrollback, "Clear Console Scrollback", []);
}

export interface SelectionFlattenRetry {
  module: "ProgrammerCommand" | "UserCommand";
  command: object;
}

export interface SelectionFlattenConfirmation {
  retry: SelectionFlattenRetry;
  correlationId?: string;
  rejectedOutcome?: types.CommandOutcome;
  mode: "await" | "resubmit";
}

export const selectionFlattenConfirmation =
  atom<SelectionFlattenConfirmation | null>(null);

let selectionFlattenDecisionResolver:
  | ((confirmed: boolean) => void)
  | undefined;

/** Settles the rejected console result when a resubmit prompt is displaced. */
function settleDisplacedSelectionFlattenConfirmation(): void {
  const previous = selectionFlattenConfirmation.get();
  if (
    previous?.mode === "resubmit" &&
    previous.correlationId &&
    previous.rejectedOutcome
  ) {
    applyConsoleCommandResult(previous.correlationId, previous.rejectedOutcome);
  }
}

/** Replaces any active confirmation with a fire-and-forget retry prompt. */
export function requestSelectionFlattenConfirmation(
  retry: SelectionFlattenRetry,
  correlationId?: string,
  rejectedOutcome?: types.CommandOutcome,
): void {
  settleDisplacedSelectionFlattenConfirmation();
  selectionFlattenDecisionResolver?.(false);
  selectionFlattenDecisionResolver = undefined;
  setStoreAction(selectionFlattenConfirmation, "Request Selection Flatten", {
    retry,
    correlationId,
    rejectedOutcome,
    mode: "resubmit",
  });
}

/** Prompts for an awaited command retry and resolves with the operator's decision. */
export function waitForSelectionFlattenConfirmation(
  retry: SelectionFlattenRetry,
  correlationId?: string,
): Promise<boolean> {
  settleDisplacedSelectionFlattenConfirmation();
  selectionFlattenDecisionResolver?.(false);
  setStoreAction(selectionFlattenConfirmation, "Await Selection Flatten", {
    retry,
    correlationId,
    mode: "await",
  });
  return new Promise((resolve) => {
    selectionFlattenDecisionResolver = resolve;
  });
}

/** Completes the active prompt and returns a fire-and-forget retry when approved. */
export function decideSelectionFlattenConfirmation(
  confirmed: boolean,
): SelectionFlattenConfirmation | null {
  const confirmation = selectionFlattenConfirmation.get();
  const resolver = selectionFlattenDecisionResolver;
  selectionFlattenDecisionResolver = undefined;
  setStoreAction(
    selectionFlattenConfirmation,
    "Decide Selection Flatten Request",
    null,
  );
  resolver?.(confirmed);
  if (
    !confirmed &&
    !resolver &&
    confirmation?.correlationId &&
    confirmation.rejectedOutcome
  ) {
    applyConsoleCommandResult(
      confirmation.correlationId,
      confirmation.rejectedOutcome,
    );
  }
  return confirmed && !resolver ? confirmation : null;
}

/** Clears any active prompt and rejects an awaited retry decision. */
export function clearSelectionFlattenConfirmation(): void {
  selectionFlattenDecisionResolver?.(false);
  selectionFlattenDecisionResolver = undefined;
  setStoreAction(
    selectionFlattenConfirmation,
    "Clear Selection Flatten Request",
    null,
  );
}

let nextLayerNavigationRequestId = 1;
let nextDmxRouteNavigationRequestId = 1;
let nextSequenceNavigationRequestId = 1;
let nextSceneObjectNavigationRequestId = 1;

/** Requests one-shot navigation to a layer, fixture, or layer element. */
export function requestLayerNavigation(
  target: Omit<LayerNavigationRequest, "requestId">,
): number {
  const requestId = nextLayerNavigationRequestId++;
  setStoreAction(layerNavigationRequest, "Request Layer Navigation", {
    ...target,
    requestId,
  });
  return requestId;
}

/** Clears the layer navigation request only if the caller owns the current request id. */
export function clearLayerNavigationRequest(requestId: number): void {
  const current = layerNavigationRequest.get();
  if (current?.requestId === requestId) {
    setStoreAction(layerNavigationRequest, "Clear Layer Navigation", null);
  }
}

/** Clears the layer object navigation request only if the id still matches. */
export function clearLayerObjectNavigationRequest(requestId: number): void {
  const current = layerObjectNavigationRequest.get();
  if (current?.requestId === requestId) {
    setStoreAction(
      layerObjectNavigationRequest,
      "Clear Layer Object Navigation",
      null,
    );
  }
}

/** Requests one-shot navigation to a DMX route. */
export function requestDmxRouteNavigation(routeId: string): number {
  const requestId = nextDmxRouteNavigationRequestId++;
  setStoreAction(dmxRouteNavigationRequest, "Request DMX Route Navigation", {
    routeId,
    requestId,
  });
  return requestId;
}

/** Clears the DMX route navigation request only if the id still matches. */
export function clearDmxRouteNavigationRequest(requestId: number): void {
  const current = dmxRouteNavigationRequest.get();
  if (current?.requestId === requestId) {
    setStoreAction(
      dmxRouteNavigationRequest,
      "Clear DMX Route Navigation",
      null,
    );
  }
}

/** Requests one-shot navigation to a sequence. */
export function requestSequenceNavigation(sequenceUid: string): number {
  const requestId = nextSequenceNavigationRequestId++;
  setStoreAction(sequenceNavigationRequest, "Request Sequence Navigation", {
    sequenceUid,
    requestId,
  });
  return requestId;
}

/** Clears the sequence navigation request only if the id still matches. */
export function clearSequenceNavigationRequest(requestId: number): void {
  const current = sequenceNavigationRequest.get();
  if (current?.requestId === requestId) {
    setStoreAction(
      sequenceNavigationRequest,
      "Clear Sequence Navigation",
      null,
    );
  }
}

/** Requests one-shot navigation to a scene object row. */
export function requestSceneObjectNavigation(sceneObjectUid: string): number {
  const requestId = nextSceneObjectNavigationRequestId++;
  setStoreAction(sceneObjectNavigationRequest, "Request Scene Object", {
    sceneObjectUid,
    requestId,
  });
  return requestId;
}

/** Clears the scene-object navigation request only if the id still matches. */
export function clearSceneObjectNavigationRequest(requestId: number): void {
  const current = sceneObjectNavigationRequest.get();
  if (current?.requestId === requestId) {
    setStoreAction(
      sceneObjectNavigationRequest,
      "Clear Scene Object Navigation",
      null,
    );
  }
}

export type {
  NotificationHistoryEntry,
  ToastAction,
  ToastLevel,
  ToastPresentation,
} from "./notifications";
export {
  clearNotificationHistory,
  notificationHistory,
  pushToast,
} from "./notifications";

// 🔍 Expose for debugging in development and as the stores handle for e2e tests.
if (typeof window !== "undefined" && testHooksEnabled()) {
  // @ts-expect-error we are defining the appStores global on window
  window.appStores = {
    dockApi,
    settings: $settings,
    availableNetworkInterfaces: $availableNetworkInterfaces,
    externalControlState: $externalControlState,
    agentAccessState: $agentAccessState,
    backupState: $backupState,
    telemetryState: $telemetryState,
    availableUsbDmxDevices: $availableUsbDmxDevices,
    usbDmxTargetStates: $usbDmxTargetStates,
    networkInterfaceStatus: $networkInterfaceStatus,
    serverVersion,
    browserDemoRuntimeInfo,
    browserDemoAudioState,
    runtimeCapabilities,
    wsLatency,
    parameterUpdateTimestamp,
    cueDefinitionsLoaded,
    sequenceDefinitionsLoaded,
    timelineDefinitionsLoaded,
    cues,
    cueDurationProfiles,
    sequenceLookaheadStates,
    sequences,
    colorPaths,
    colorPathDefaults,
    clips,
    fixtures,
    sceneObjects,
    fixtureLibrary,
    unloadableFixtureFiles,
    fixtureDrafts,
    attributeMetadata,
    fixtureGeometries,
    objectLibrary,
    objectProfile,
    groups,
    masters,
    boards,
    boardStates,
    macros,
    macroRuns,
    parkedParameters,
    fx,
    stepFx,
    fxModules,
    availableFxModules,
    flows,
    blueprints,
    blueprintDependencies,
    parameters,
    getFixtureById,
    getParametersImmediate,
    setParametersImmediate,
    routes,
    routeValidationSettings,
    dmxRouteNavigationRequest,
    programmerState,
    selectionFlattenConfirmation,
    requestSelectionFlattenConfirmation,
    waitForSelectionFlattenConfirmation,
    programmerSelection,
    visualizerSceneObjectSelection,
    visualizerEditSelection,
    programmerSpatialSelection,
    programmerResolvedSelection,
    activeSelectionSpanTargets,
    timecodes,
    timelines,
    timelineStopEvent,
    timelineRecordingStates,
    timelineRecordingPreviews,
    timelineLookaheadActionStatuses,
    timelinePlannedCuesByAction,
    timelineBeatgridProposals,
    timelineBeatgridDetectionStatus,
    timelineBeatgridPreview,
    timelineBeatgridShiftState,
    layerStack,
    layerNavigationRequest,
    layerObjectNavigationRequest,
    sequenceNavigationRequest,
    sceneObjectNavigationRequest,
    dmxUniverseList,
    dmxUniverseChannels,
    dmxUniverseWatch,
    referenceHealth,
    referenceList,
    referenceListWatch,
    inputContributionTrace,
    activeInstances,
    faders,
    armedLaunches,
    showTempo,
    undoState,
    engineMetrics,
    networkOutputSendFailures,
    stepFxPreviews,
    smoothedEngineMetrics,
    wsStats,
    frameStats,
    longAnimationFrameStats,
    visualizerStats,
    performanceMeasureStats,
    metricsHistory,
    flowDefinitionsRevision,
    flowPortValues,
    flowTriggerTicks,
    actionCatalog,
    actionInvocationFailures,
    audioInputDevices,
    midiDevices,
    midiDeviceProfiles,
    midiMappings,
    midiLastEvent,
    midiMappingDiagnostics,
    oscSources,
    oscMappings,
    oscMappingDiagnostics,
    oscLastEvent,
    oscListenerStatus,
    midiControlTouches,
    midiDetectedDevices,
    oscControlTouches,
    controllerMappingMode,
    consoleScrollback,
    clearConsoleScrollback,
    notificationHistory,
    clearNotificationHistory,
    pushToast,
    /** Publishes transient panel tab state through the development bridge. */
    registerPanelTabStatus,
    /** Send a command to the backend via WebSocket */
    send: async (data: object) => {
      const { engineRuntime } = await import("../lib/engine-runtime");
      engineRuntime.sendCommand(data);
    },
    /** Send an untracked update, such as a fader move, to the backend via WebSocket. */
    sendUpdate: async (module: string, update: object) => {
      const { engineRuntime } = await import("../lib/engine-runtime");
      engineRuntime.sendUpdate(module, update);
    },
    /** Send a command to the backend and wait for its CommandResult response. */
    sendAndAwait: async (data: object) => {
      const { engineRuntime } = await import("../lib/engine-runtime");
      return engineRuntime.sendCommandAndAwait(data);
    },
  };
}
