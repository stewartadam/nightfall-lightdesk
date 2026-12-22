// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { type Accessor, createMemo, For, Match, Show, Switch } from "solid-js";
import { Alert } from "../../../components/ui/alert";
import { EmptyState } from "../../../components/ui/empty-state";
import {
  Input,
  NativeSelect,
  Textarea,
} from "../../../components/ui/form-controls";
import { useStore } from "../../../lib/use-nanostore";
import { useShallowStore } from "../../../lib/use-shallow-store";
import { durationToMs, msToDuration } from "../../../lib/utils";
import {
  clips,
  cues,
  sequences,
  timelineLookaheadActionStatuses,
} from "../../../state/appStores";
import * as types from "../../../types";
import { ActionInputKind, ActionSurface } from "../../../types";
import { ActionPicker } from "../../actions";
import type { SelectedAction } from "../context/timeline-context";
import { normalizeActionTargetUid } from "../model/action-targets";
import {
  type TimelineActionKind,
  timelineActionKind,
  timelineActionReference,
} from "../model/timeline-action-kind";

type SelectedActionRecord = {
  track: types.Track;
  action: types.Action;
};

type TimelineLookaheadBlockerRecord = {
  track: types.Track | undefined;
  action: types.Action | undefined;
  trackId: string;
  actionId: string;
  positionMs: number | undefined;
};

type TimelineActionPropertiesProps = {
  timelineUid: string;
  selectedItem: Accessor<SelectedAction | undefined>;
  tracks: Accessor<types.Track[]>;
  updateAction: (
    trackId: string,
    actionId: string,
    patch: Partial<types.Action>,
  ) => void;
};

const ACTION_LABELS: Record<TimelineActionKind["type"], string> = {
  FireCue: "Fire cue",
  StartClip: "Start clip",
  StopClip: "Stop clip",
  AdvanceSequence: "Advance sequence",
  BackSequence: "Back sequence",
  SetClipSpeed: "Set clip speed",
  JumpToCue: "Jump to cue",
  DeskEval: "Desk eval",
  RegisteredAction: "Registered action",
};

/** Builds the stable map key used for timeline lookahead action statuses. */
function timelineActionStatusKey(trackId: string, actionId: string): string {
  return JSON.stringify([trackId, actionId]);
}

/** Parses non-negative millisecond input from Properties numeric fields. */
function parseNonNegativeMs(value: string): number | undefined {
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) ? Math.max(0, parsed) : undefined;
}

/**
 * Rounds a millisecond time to three decimals for display, so a position snapped to a beat
 * such as 461.538461538 ms shows as 461.538 rather than its full stored precision.
 */
function roundDisplayMs(ms: number): number {
  return Math.round(ms * 1000) / 1000;
}

/** Parses a non-negative playback speed multiplier. */
function parseSpeed(value: string): number | undefined {
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) ? Math.max(0, parsed) : undefined;
}

/** Returns the editable action label for display. */
function actionLabel(action: TimelineActionKind): string {
  return ACTION_LABELS[action.type];
}

/** Returns a stable label for the target UID carried by action variants. */
function actionTargetLabel(action: TimelineActionKind): string | undefined {
  switch (action.type) {
    case "FireCue":
      return action.data;
    case "StartClip":
    case "StopClip":
    case "AdvanceSequence":
    case "BackSequence":
      return action.data;
    case "SetClipSpeed":
    case "JumpToCue":
      return action.data.uid;
    case "RegisteredAction":
      return action.data.id;
    case "DeskEval":
      return undefined;
  }
}

/** Returns the current clip speed from a SetClipSpeed action. */
function clipSpeedValue(action: TimelineActionKind): number {
  return action.type === "SetClipSpeed" ? action.data.speed : 1;
}

/**
 * Returns the normalized UID of the cue a JumpToCue action lands on, so hyphenated UIDs
 * written by the engine match the simple UIDs the stores key cues by.
 */
function jumpCueValue(action: TimelineActionKind): string {
  return action.type === "JumpToCue"
    ? normalizeActionTargetUid(action.data.cue)
    : "";
}

/** One cue a jump can land on, named by its number in the clip's sequence. */
type JumpCueOption = { uid: string; label: string };

/** Returns the command text from a DeskEval action. */
function deskEvalValue(action: TimelineActionKind): string {
  return action.type === "DeskEval" ? action.data : "";
}

/** Returns the operator-facing label for a lookahead status kind. */
function lookaheadStatusLabel(
  kind: types.TimelineLookaheadActionStatusKind,
): string {
  switch (kind) {
    case types.TimelineLookaheadActionStatusKind.Ready:
      return "Ready";
    case types.TimelineLookaheadActionStatusKind.Asserted:
      return "Asserted";
    case types.TimelineLookaheadActionStatusKind
      .BlockedByInterveningFixtureAssertions:
      return "Blocked";
  }
}

/** Returns the compact badge treatment for a lookahead status kind. */
function lookaheadStatusClass(
  kind: types.TimelineLookaheadActionStatusKind,
): string {
  switch (kind) {
    case types.TimelineLookaheadActionStatusKind.Ready:
      return "border-teal-500/40 bg-teal-500/10 text-teal-200";
    case types.TimelineLookaheadActionStatusKind.Asserted:
      return "border-emerald-500/40 bg-emerald-500/10 text-emerald-200";
    case types.TimelineLookaheadActionStatusKind
      .BlockedByInterveningFixtureAssertions:
      return "border-amber-500/50 bg-amber-500/10 text-amber-200";
  }
}

/** Renders read-only target metadata for the selected action kind. */
function ActionTargetSummary(props: { action: TimelineActionKind }) {
  const targetLabel = () => actionTargetLabel(props.action);

  return (
    <Show when={targetLabel()}>
      {(label) => (
        <div class="space-y-1">
          <div class="text-xs text-neutral-400">
            {props.action.type === "RegisteredAction"
              ? "Action ID"
              : "Target UID"}
          </div>
          <div class="break-all rounded border border-neutral-800 bg-neutral-950 px-2 py-1.5 text-xs text-neutral-300">
            {label()}
          </div>
        </div>
      )}
    </Show>
  );
}

/** Renders editable Properties-panel controls for one selected timeline action. */
export default function TimelineActionProperties(
  props: TimelineActionPropertiesProps,
) {
  const $lookaheadItemStatuses = useStore(timelineLookaheadActionStatuses);
  const $clips = useStore(clips);
  const $cues = useShallowStore(cues);
  const $sequences = useShallowStore(sequences);

  /** Resolves the selected action against the latest timeline track list. */
  const selectedRecord = createMemo<SelectedActionRecord | undefined>(() => {
    const selected = props.selectedItem();
    if (!selected) return undefined;

    const track = props
      .tracks()
      .find((candidate) => candidate.id === selected.trackId);
    const action = track?.actions.find(
      (candidate) => candidate.id === selected.actionId,
    );
    return track && action ? { track, action } : undefined;
  });

  /**
   * Lists the cues of the sequence the selected jump's clip plays, in step order and named
   * by cue number, so the operator picks the cue itself rather than a position.
   */
  const jumpCueOptions = createMemo<JumpCueOption[]>(() => {
    const record = selectedRecord();
    if (!record) return [];
    const action = timelineActionKind(record.action.action);
    if (action.type !== "JumpToCue") return [];
    const source =
      $clips()[normalizeActionTargetUid(action.data.uid)]?.[0].source;
    if (source?.type !== "Sequence") return [];
    const sequence = $sequences()[normalizeActionTargetUid(source.data)];
    if (!sequence) return [];
    return sequence.steps.flatMap((step) => {
      const cueUid = normalizeActionTargetUid(step);
      const cue = $cues()[cueUid];
      if (!cue) return [];
      const label = cue.identifiers.label.trim();
      const number = `${sequence.identifiers.id}.${cue.identifiers.id}`;
      return [{ uid: cueUid, label: label ? `${number}: ${label}` : number }];
    });
  });

  /** Resolves backend-authored Move in Black status for the selected action. */
  const selectedLookaheadStatus = createMemo(() => {
    const record = selectedRecord();
    if (!record) return undefined;
    return $lookaheadItemStatuses()[props.timelineUid]?.[
      timelineActionStatusKey(record.track.id, record.action.id)
    ];
  });

  /** Resolves blocking action references against the latest track list. */
  const lookaheadBlockerRecords = createMemo<TimelineLookaheadBlockerRecord[]>(
    () => {
      const status = selectedLookaheadStatus();
      if (!status) return [];
      return status.blocking_actions
        .map((blocker) => {
          const track = props
            .tracks()
            .find((candidate) => candidate.id === blocker.track_id);
          const action = track?.actions.find(
            (candidate) => candidate.id === blocker.action_id,
          );
          return {
            track,
            action,
            trackId: blocker.track_id,
            actionId: blocker.action_id,
            positionMs: action ? durationToMs(action.position) : undefined,
          };
        })
        .sort(
          (left, right) =>
            (left.positionMs ?? Number.POSITIVE_INFINITY) -
            (right.positionMs ?? Number.POSITIVE_INFINITY),
        );
    },
  );

  /** Applies a partial update to the selected action if it is still present. */
  const updateSelectedItem = (patch: Partial<types.Action>) => {
    const record = selectedRecord();
    if (!record) return;
    props.updateAction(record.track.id, record.action.id, patch);
  };

  /** Commits a new action label. */
  const updateLabel = (value: string) => {
    updateSelectedItem({ label: value });
  };

  /** Commits a new action start position. */
  const updatePositionMs = (value: string) => {
    const nextMs = parseNonNegativeMs(value);
    if (nextMs === undefined) return;
    updateSelectedItem({ position: msToDuration(nextMs) });
  };

  /** Commits a new action duration. */
  const updateDurationMs = (value: string) => {
    const nextMs = parseNonNegativeMs(value);
    if (nextMs === undefined) return;
    updateSelectedItem({ duration: msToDuration(nextMs) });
  };

  /** Commits a new clip speed for SetClipSpeed actions. */
  const updateClipSpeed = (action: TimelineActionKind, value: string) => {
    if (action.type !== "SetClipSpeed") return;
    const nextSpeed = parseSpeed(value);
    if (nextSpeed === undefined) return;
    updateSelectedItem({
      action: timelineActionReference({
        type: "SetClipSpeed",
        data: { ...action.data, speed: nextSpeed },
      }),
    });
  };

  /** Commits the cue a JumpToCue action lands on. */
  const updateJumpCue = (action: TimelineActionKind, cueUid: string) => {
    if (action.type !== "JumpToCue" || !cueUid) return;
    updateSelectedItem({
      action: timelineActionReference({
        type: "JumpToCue",
        data: { ...action.data, cue: cueUid },
      }),
    });
  };

  /** Commits a new desk eval command string. */
  const updateDeskEval = (action: TimelineActionKind, value: string) => {
    if (action.type !== "DeskEval") return;
    updateSelectedItem({
      action: timelineActionReference({ type: "DeskEval", data: value }),
    });
  };

  return (
    <Show
      when={selectedRecord()}
      fallback={
        <EmptyState
          variant="inline"
          class="p-4"
          title="Select one action to edit its properties."
        />
      }
    >
      {(record) => (
        <div class="space-y-5 p-4 text-sm text-neutral-200">
          <div class="border-b border-neutral-700 pb-3">
            <h3 class="font-medium text-neutral-100">Action</h3>
            <p class="truncate text-xs text-neutral-400">
              {record().action.label || record().action.id}
            </p>
          </div>

          <section class="space-y-3">
            <h4 class="text-xs font-semibold uppercase tracking-wide text-neutral-400">
              Action
            </h4>

            <label class="block space-y-1">
              <span class="text-xs text-neutral-400">Label</span>
              <Input
                density="compact"
                aria-label="Action label"
                type="text"
                value={record().action.label}
                onChange={(event) => updateLabel(event.currentTarget.value)}
              />
            </label>

            <div class="grid grid-cols-2 gap-3">
              <label class="block space-y-1">
                <span class="text-xs text-neutral-400">Position (ms)</span>
                <Input
                  density="compact"
                  aria-label="Action position (ms)"
                  type="number"
                  min="0"
                  step="10"
                  value={roundDisplayMs(durationToMs(record().action.position))}
                  onChange={(event) =>
                    updatePositionMs(event.currentTarget.value)
                  }
                />
              </label>

              <label class="block space-y-1">
                <span class="text-xs text-neutral-400">Duration (ms)</span>
                <Input
                  density="compact"
                  aria-label="Action duration (ms)"
                  type="number"
                  min="0"
                  step="10"
                  value={durationToMs(record().action.duration)}
                  onChange={(event) =>
                    updateDurationMs(event.currentTarget.value)
                  }
                />
              </label>
            </div>

            <div class="grid grid-cols-2 gap-3 text-xs text-neutral-400">
              <div>
                <div class="uppercase tracking-wide">Track</div>
                <div class="mt-1 truncate text-neutral-200">
                  {record().track.label || record().track.id}
                </div>
              </div>
              <div>
                <div class="uppercase tracking-wide">Action</div>
                <div class="mt-1 text-neutral-200">
                  {actionLabel(timelineActionKind(record().action.action))}
                </div>
              </div>
            </div>
          </section>

          <section class="space-y-3">
            <h4 class="text-xs font-semibold uppercase tracking-wide text-neutral-400">
              Move in Black
            </h4>

            <Show
              when={selectedLookaheadStatus()}
              fallback={
                <Alert variant="note" density="compact">
                  No active MIB status
                </Alert>
              }
            >
              {(status) => (
                <div class="space-y-3">
                  <div class="flex items-center justify-between gap-3">
                    <span class="text-xs text-neutral-400">Status</span>
                    <span
                      class={`rounded border px-2 py-0.5 text-xs ${lookaheadStatusClass(status().kind)}`}
                    >
                      {lookaheadStatusLabel(status().kind)}
                    </span>
                  </div>

                  <Show
                    when={lookaheadBlockerRecords().length > 0}
                    fallback={
                      <Show
                        when={
                          status().kind ===
                          types.TimelineLookaheadActionStatusKind
                            .BlockedByInterveningFixtureAssertions
                        }
                      >
                        <Alert variant="warning" density="compact">
                          Blocked by intervening actions
                        </Alert>
                      </Show>
                    }
                  >
                    <div class="space-y-2">
                      <For each={lookaheadBlockerRecords()}>
                        {(blocker) => (
                          <div
                            data-timeline-mib-blocker="true"
                            class="rounded border border-neutral-800 bg-neutral-950 px-3 py-2"
                          >
                            <div class="flex items-start justify-between gap-3">
                              <div class="min-w-0">
                                <div class="truncate text-xs font-medium text-neutral-100">
                                  {blocker.action?.label || blocker.actionId}
                                </div>
                                <div class="truncate text-[11px] text-neutral-500">
                                  {blocker.track?.label || blocker.trackId}
                                </div>
                              </div>
                              <Show when={blocker.positionMs !== undefined}>
                                <div class="shrink-0 text-[11px] tabular-nums text-neutral-400">
                                  {roundDisplayMs(blocker.positionMs ?? 0)} ms
                                </div>
                              </Show>
                            </div>
                          </div>
                        )}
                      </For>
                    </div>
                  </Show>
                </div>
              )}
            </Show>
          </section>

          <section class="space-y-3">
            <h4 class="text-xs font-semibold uppercase tracking-wide text-neutral-400">
              Action
            </h4>

            <ActionTargetSummary
              action={timelineActionKind(record().action.action)}
            />

            <Switch>
              <Match
                when={
                  timelineActionKind(record().action.action).type ===
                  "SetClipSpeed"
                }
              >
                <label class="block space-y-1">
                  <span class="text-xs text-neutral-400">Clip speed</span>
                  <Input
                    density="compact"
                    aria-label="Action clip speed"
                    type="number"
                    min="0"
                    step="0.01"
                    value={clipSpeedValue(
                      timelineActionKind(record().action.action),
                    )}
                    onChange={(event) =>
                      updateClipSpeed(
                        timelineActionKind(record().action.action),
                        event.currentTarget.value,
                      )
                    }
                  />
                </label>
              </Match>

              <Match
                when={
                  timelineActionKind(record().action.action).type ===
                  "JumpToCue"
                }
              >
                <label class="block space-y-1">
                  <span class="text-xs text-neutral-400">Cue</span>
                  <NativeSelect
                    density="compact"
                    aria-label="Action cue"
                    value={jumpCueValue(
                      timelineActionKind(record().action.action),
                    )}
                    onChange={(event) =>
                      updateJumpCue(
                        timelineActionKind(record().action.action),
                        event.currentTarget.value,
                      )
                    }
                  >
                    <Show
                      when={
                        !jumpCueOptions().some(
                          (option) =>
                            option.uid ===
                            jumpCueValue(
                              timelineActionKind(record().action.action),
                            ),
                        )
                      }
                    >
                      <option value="">Cue not in this sequence</option>
                    </Show>
                    <For each={jumpCueOptions()}>
                      {(option) => (
                        <option value={option.uid}>{option.label}</option>
                      )}
                    </For>
                  </NativeSelect>
                </label>
              </Match>

              <Match
                when={
                  timelineActionKind(record().action.action).type === "DeskEval"
                }
              >
                <label class="block space-y-1">
                  <span class="text-xs text-neutral-400">Eval string</span>
                  <Textarea
                    density="compact"
                    aria-label="Action eval string"
                    rows={4}
                    value={deskEvalValue(
                      timelineActionKind(record().action.action),
                    )}
                    onChange={(event) =>
                      updateDeskEval(
                        timelineActionKind(record().action.action),
                        event.currentTarget.value,
                      )
                    }
                  />
                </label>
              </Match>

              <Match
                when={
                  timelineActionKind(record().action.action).type ===
                  "RegisteredAction"
                }
              >
                <div class="space-y-2">
                  <div class="text-xs text-neutral-400">
                    Runs live; seeking does not replay this action.
                  </div>
                  <ActionPicker
                    label="Timeline action"
                    value={record().action.action}
                    inputKinds={[ActionInputKind.Trigger]}
                    surface={ActionSurface.Timeline}
                    onChange={(action) => updateSelectedItem({ action })}
                  />
                </div>
              </Match>
            </Switch>
          </section>
        </div>
      )}
    </Show>
  );
}
