// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { ArrowDownIcon } from "@squidlab/phosphor-solid/arrow-down";
import { ArrowUpIcon } from "@squidlab/phosphor-solid/arrow-up";
import { TrashIcon } from "@squidlab/phosphor-solid/trash";
import { createMemo, createSignal, For, Index, type JSX, Show } from "solid-js";
import { v4 as uuidv4 } from "uuid";
import { Input, NativeSelect } from "../../components/ui/form-controls";
import { Button } from "../../components/ui/visual-language/button";
import DeleteConfirmModal from "../../components/widgets/delete-confirm-dialog";
import { jsonValuesEqual } from "../../lib/json-equal";
import { inspectLaserLayers } from "../../lib/laser-layer-scan";
import {
  clearAssignment,
  deletePattern,
  type LaserLayer,
  type LaserPattern,
  type LaserProjector,
  laserLibrary,
  savePattern,
  setProjector,
} from "../../lib/laser-library";
import type { LaserReferencePattern } from "../../lib/laser-reference-scan";
import { inspectPattern } from "../../lib/laser-scan-inspector";
import { useShallowStore } from "../../lib/use-shallow-store";
import { pushToast } from "../../state/appStores";
import { patterns, trace } from "./paths";

/** Keep invalid input local until the operator completes the number. */
function inRange(value: number, min: number, max: number) {
  return Number.isFinite(value) && value >= min && value <= max;
}

/** Share numeric bounds and visible validation across pattern and layer controls. */
function NumberField(props: {
  label: string;
  min: number;
  max: number;
  value: number;
  update: (value: number) => void;
}) {
  return (
    <label class="grid min-w-0 gap-1 text-xs">
      {props.label}
      <Input
        type="number"
        step="any"
        min={props.min}
        max={props.max}
        required
        aria-invalid={!inRange(props.value, props.min, props.max)}
        value={Number.isFinite(props.value) ? props.value : ""}
        onInput={(event) => props.update(event.currentTarget.valueAsNumber)}
      />
    </label>
  );
}

/** Render a local geometry preview. CSS animates rotations without rebuilding the scan. */
export function PatternPath(props: {
  pattern: LaserPattern;
  layer?: LaserLayer;
  thumbnail?: boolean;
}) {
  /** Reuse the inspector's blanking-aware path builder for each visible stroke. */
  const path = createMemo(() => {
    const samples = inspectPattern(props.pattern)?.samples;
    return samples ? trace(samples).lit : "";
  });
  /** Compose fixed pattern and instance angles in the projector's Y-up coordinates. */
  const angle = () => -(props.pattern.rotation + (props.layer?.phase ?? 0));
  /** Positive speeds turn counterclockwise as seen from the aperture. */
  const speed = () => props.layer?.speed ?? 0;
  return (
    <g
      transform={`rotate(${angle()}) scale(${props.pattern.scale / 100})`}
      opacity={(props.layer?.intensity ?? 100) / 100}
    >
      <g
        classList={{ "nf-laser-spin": !!speed() }}
        style={{
          "animation-duration": speed()
            ? `${60 / Math.abs(speed())}s`
            : undefined,
          "animation-direction": speed() < 0 ? "reverse" : "normal",
        }}
      >
        <path
          d={path()}
          fill="none"
          stroke="#59e1ef"
          stroke-width={props.thumbnail ? 2 : 3}
          vector-effect="non-scaling-stroke"
        />
        <Show when={props.thumbnail}>
          <path
            d={path()}
            fill="none"
            class="nf-laser-highlight"
            stroke="white"
            stroke-width="3"
            pathLength="1"
            stroke-dasharray=".12 .88"
            vector-effect="non-scaling-stroke"
          />
        </Show>
      </g>
    </g>
  );
}

interface LayerDraft {
  expected: LaserLayer[];
  layers: LaserLayer[];
}

/** Bind edits to an immutable, projector-specific copy until Apply layers succeeds. */
export function LibraryEditor(props: {
  active: boolean;
  projectors: readonly { uid: string; id: number }[];
  fixtureUid?: string;
  initialShape: LaserReferencePattern;
  picker: JSX.Element;
}) {
  const library = useShallowStore(laserLibrary);
  const [pending, setPending] = createSignal(false);
  const [deleting, setDeleting] = createSignal<LaserPattern>();
  const [clearing, setClearing] = createSignal<LaserProjector>();
  const [draft, setDraft] = createSignal<Partial<LaserPattern>>({});
  const [id, setId] = createSignal("");
  const [drafts, setDrafts] = createSignal<Record<string, LayerDraft>>({});
  const [stackView, setStackView] = createSignal(false);
  /** Resolve references against the latest library, including changes from undo. */
  const find = (key: string) =>
    library().patterns.find((item) => item.id === key);
  /** Keep missing fixtures visible until an explicit decision to discard their stacks. */
  const unpatched = createMemo(() => {
    const present = new Set(props.projectors.map((item) => item.uid));
    return library().projectors.filter(
      (stack) => !present.has(stack.fixture_uid),
    );
  });
  /** Read untouched fields from the authoritatively saved asset. */
  const pattern = createMemo<LaserPattern>(() => ({
    id: id(),
    name: "",
    shape: props.initialShape,
    scale: 100,
    rotation: 0,
    ...find(id()),
    ...draft(),
  }));
  /** Keep the pending shape separate until it has a permanent library identity. */
  const validPattern = () =>
    inRange(pattern().scale, 1, 100) && inRange(pattern().rotation, 0, 359);
  /** An edit to a shared pattern immediately affects every assigned projector. */
  const blockedProjector = createMemo(() => {
    if (
      !props.active ||
      !id() ||
      !validPattern() ||
      !Object.keys(draft()).length
    )
      return null;
    const proposal = {
      ...library(),
      patterns: library().patterns.map((item) =>
        item.id === id() ? pattern() : item,
      ),
    };
    for (const stack of proposal.projectors) {
      if (!stack.layers.some((layer) => layer.pattern_id === id())) continue;
      const scan = inspectLaserLayers(proposal, stack.layers, 0);
      if (!scan || scan.required > scan.budget) {
        return (
          props.projectors.find((item) => item.uid === stack.fixture_uid)?.id ??
          stack.fixture_uid.slice(0, 8)
        );
      }
    }
    return null;
  });
  /** Follow the authoritative stack independently of any local edits. */
  const savedLayers = createMemo(
    () =>
      library().projectors.find((item) => item.fixture_uid === props.fixtureUid)
        ?.layers ?? [],
  );
  /** A draft retains the original comparison snapshot when switching projectors. */
  const currentDraft = () =>
    props.fixtureUid ? drafts()[props.fixtureUid] : undefined;
  /** Read the selected projector's working copy or follow saved changes while clean. */
  const layers = createMemo(() => currentDraft()?.layers ?? savedLayers());
  /** Prevent an outdated draft from replacing another operator's work or an undo. */
  const stale = createMemo(() => {
    const local = currentDraft();
    return !!local && !jsonValuesEqual(local.expected, savedLayers());
  });
  /** Never pass incomplete values or unresolved assets into the WASM processor. */
  const validLayers = () =>
    layers().every(
      (layer) =>
        !!find(layer.pattern_id) &&
        inRange(layer.phase, 0, 359) &&
        inRange(layer.speed, -60, 60) &&
        inRange(layer.intensity, 0, 100),
    );
  /** Reserve worst-case travel between layers independently of the animated preview. */
  const cost = createMemo(() =>
    props.active && layers().length && validLayers()
      ? inspectLaserLayers(library(), layers(), 0)
      : null,
  );
  /** Emptying a stack remains possible even if the previous stack exceeded capacity. */
  const fits = () => {
    const scan = cost();
    return !layers().length || (!!scan && scan.required <= scan.budget);
  };
  /** Open a saved pattern for editing or start a new one based on the inspector. */
  function select(key: string) {
    setDraft({});
    setId(key);
    setStackView(false);
  }
  /** Keep requests serialized and surface transport failures without discarding edits. */
  async function submit(action: () => Promise<void>) {
    if (pending()) return;
    setPending(true);
    try {
      await action();
    } catch {
      pushToast("error", "Could not update the laser library.");
    } finally {
      setPending(false);
    }
  }
  /** Updates retain their ID so all references keep following the same pattern. */
  function save() {
    const item = {
      ...pattern(),
      name: pattern().name.trim(),
      id: id() || uuidv4().replace(/-/g, ""),
    };
    return submit(async () => {
      if (await savePattern(item)) select(item.id);
    });
  }
  /** Clear the editor only after confirmed deletion succeeds. */
  function remove() {
    const item = deleting();
    setDeleting(undefined);
    if (!item) return;
    return submit(async () => {
      if (await deletePattern(item.id)) select("");
    });
  }
  /** Modify the displayed stack without mutating the shared showfile snapshot. */
  function change(next: LaserLayer[]) {
    const uid = props.fixtureUid;
    if (!uid || pending()) return;
    const expected =
      currentDraft()?.expected ?? savedLayers().map((layer) => ({ ...layer }));
    setDrafts({ ...drafts(), [uid]: { expected, layers: next } });
    setStackView(true);
  }
  /** Independent instances share their source pattern and own their animation controls. */
  function add() {
    if (!find(id()) || layers().length >= 8) return;
    change([
      ...layers(),
      {
        id: uuidv4().replace(/-/g, ""),
        pattern_id: id(),
        phase: 0,
        speed: 0,
        intensity: 100,
      },
    ]);
  }
  /** Update a single instance while retaining both its identity and its position. */
  function update(index: number, patch: Partial<LaserLayer>) {
    change(
      layers().map((layer, i) =>
        i === index ? { ...layer, ...patch } : layer,
      ),
    );
  }
  /** Move one instance intact through the ordered stack. */
  function move(index: number, delta: number) {
    const next = layers().slice();
    next.splice(index + delta, 0, ...next.splice(index, 1));
    change(next);
  }
  /** Release the saved draft so subsequent undo and remote changes are visible. */
  function reset(uid: string) {
    const next = { ...drafts() };
    delete next[uid];
    setDrafts(next);
  }
  /** Recheck the patch before accepting removal in case the fixture was restored. */
  function clearMissing() {
    const stack = clearing();
    setClearing(undefined);
    if (
      !stack ||
      !unpatched().some((item) => item.fixture_uid === stack.fixture_uid)
    )
      return;
    return submit(async () => {
      if (await clearAssignment(stack.fixture_uid, stack.layers))
        reset(stack.fixture_uid);
    });
  }
  /** Save the complete ordered stack to the specifically chosen projector. */
  function apply() {
    const uid = props.fixtureUid;
    if (!uid || !fits() || stale()) return;
    const expected = currentDraft()?.expected ?? savedLayers();
    const projector = { fixture_uid: uid, layers: layers() };
    return submit(async () => {
      if (await setProjector(projector, expected)) {
        reset(uid);
        setStackView(true);
        pushToast("success", "Updated projector layers.");
      }
    });
  }
  return (
    <Show when={props.active}>
      <div class="nf-laser-workspace nf-laser-library">
        <fieldset
          class="flex min-w-0 flex-col gap-3 overflow-auto p-4"
          disabled={pending()}
        >
          <div class="flex items-center justify-between">
            <h3 class="font-semibold">Saved patterns</h3>
            <Button size="compact" onClick={() => select("")}>
              New pattern
            </Button>
          </div>
          <div class="grid grid-cols-2 gap-2">
            <For each={library().patterns}>
              {(item) => (
                <button
                  type="button"
                  class="nf-laser-pattern min-w-0"
                  aria-pressed={item.id === id()}
                  onClick={() => select(item.id)}
                >
                  <svg
                    viewBox="-1.5 -1.5 3 3"
                    class="h-14 w-full"
                    aria-hidden="true"
                  >
                    <PatternPath pattern={item} thumbnail />
                  </svg>
                  <span class="block truncate">{item.name}</span>
                </button>
              )}
            </For>
          </div>
          <label class="grid gap-1">
            Pattern name
            <Input
              maxLength={80}
              value={pattern().name}
              onInput={(e) =>
                setDraft({ ...draft(), name: e.currentTarget.value })
              }
            />
          </label>
          <label class="grid gap-1">
            Shape
            <NativeSelect
              value={pattern().shape}
              disabled={pattern().shape === "vector"}
              onChange={(e) => {
                setDraft({
                  ...draft(),
                  shape: e.currentTarget.value as LaserReferencePattern,
                });
                setStackView(false);
              }}
            >
              <Show when={pattern().shape === "vector"}>
                <option value="vector">Vector drawing</option>
              </Show>
              <For each={patterns}>
                {(item) => <option value={item.key}>{item.label}</option>}
              </For>
            </NativeSelect>
          </label>
          <div class="grid grid-cols-2 gap-2">
            <NumberField
              label="Scale (%)"
              min={1}
              max={100}
              value={pattern().scale}
              update={(scale) => {
                setDraft({ ...draft(), scale });
                setStackView(false);
              }}
            />
            <NumberField
              label="Rotation (°)"
              min={0}
              max={359}
              value={pattern().rotation}
              update={(rotation) => {
                setDraft({ ...draft(), rotation });
                setStackView(false);
              }}
            />
          </div>
          <Show when={blockedProjector() !== null}>
            <p class="text-xs text-amber-300">
              Over budget on projector {blockedProjector()}. Reduce its layers
              before saving this change.
            </p>
          </Show>
          <Button
            variant="primary"
            disabled={
              !pattern().name.trim() ||
              blockedProjector() !== null ||
              !validPattern() ||
              (!!id() && !find(id()))
            }
            onClick={save}
          >
            Save pattern
          </Button>
          <Show when={find(id())}>
            {(item) => (
              <Button
                variant="subtle"
                disabled={library().projectors.some((projector) =>
                  projector.layers.some((layer) => layer.pattern_id === id()),
                )}
                onClick={() => setDeleting(item())}
              >
                Delete pattern
              </Button>
            )}
          </Show>
          <p class="text-xs text-neutral-400">
            Saving updates every layer using this pattern. Remove those layers
            before deleting it.
          </p>
        </fieldset>
        <div class="flex min-h-0 flex-col gap-3 bg-[#081116] p-4">
          <div class="flex items-center justify-between">
            <h3 class="font-semibold">
              {stackView() ? "Layer preview" : "Pattern preview"}
            </h3>
            <Button size="compact" onClick={() => setStackView(!stackView())}>
              {stackView() ? "View pattern" : "View layers"}
            </Button>
          </div>
          <svg
            class="min-h-0 w-full flex-1"
            viewBox="-1.5 -1.5 3 3"
            aria-hidden="true"
          >
            <path
              d="M-1 -1H1V1H-1Z M-1 0H1 M0 -1V1"
              fill="none"
              stroke="#38505a"
              stroke-width="0.005"
            />
            <Show
              when={stackView()}
              fallback={
                <Show when={validPattern()}>
                  <PatternPath pattern={pattern()} />
                </Show>
              }
            >
              <Show when={validLayers()}>
                <Index each={layers()}>
                  {(layer) => (
                    <Show when={find(layer().pattern_id)}>
                      {(item) => (
                        <PatternPath pattern={item()} layer={layer()} />
                      )}
                    </Show>
                  )}
                </Index>
              </Show>
            </Show>
          </svg>
          <p class="text-xs text-neutral-400">
            Geometry preview · Local animation time
          </p>
        </div>
        <fieldset
          class="flex min-w-0 flex-col gap-3 overflow-auto p-4"
          disabled={pending()}
        >
          {props.picker}
          <div class="flex items-center justify-between">
            <h3 class="font-semibold">Layers · {layers().length} / 8</h3>
            <Button
              size="compact"
              disabled={
                !props.fixtureUid ||
                !find(id()) ||
                layers().length >= 8 ||
                !!Object.keys(draft()).length
              }
              onClick={add}
            >
              Add layer
            </Button>
          </div>
          <Index
            each={layers()}
            fallback={
              <p class="text-xs text-neutral-400">
                Select a saved pattern and a projector to add the first layer.
              </p>
            }
          >
            {(layer, i) => (
              <fieldset
                class="grid min-w-0 gap-2 rounded border border-neutral-700 p-2"
                aria-label={`Layer ${i + 1}`}
              >
                <div class="flex items-center gap-1">
                  <span class="mr-auto truncate">
                    {i + 1} ·{" "}
                    {find(layer().pattern_id)?.name ?? "Missing pattern"}
                  </span>
                  <Button
                    size="icon-compact"
                    aria-label="Move up"
                    disabled={!i}
                    onClick={() => move(i, -1)}
                  >
                    <ArrowUpIcon />
                  </Button>
                  <Button
                    size="icon-compact"
                    aria-label="Move down"
                    disabled={i + 1 === layers().length}
                    onClick={() => move(i, 1)}
                  >
                    <ArrowDownIcon />
                  </Button>
                  <Button
                    size="icon-compact"
                    aria-label="Remove layer"
                    onClick={() =>
                      change(layers().filter((_, index) => i !== index))
                    }
                  >
                    <TrashIcon />
                  </Button>
                </div>
                <Show
                  when={cost()?.layers.find((item) => item.id === layer().id)}
                  fallback={
                    <span class="text-xs text-neutral-400">
                      {layer().intensity === 0
                        ? "Muted · 0 points"
                        : "Check drawing"}
                    </span>
                  }
                >
                  {(entry) => (
                    <div
                      class="text-xs tabular-nums text-neutral-400"
                      data-layer-cost={layer().id}
                    >
                      <span class="text-teal-300">{entry().points} pts</span> ·{" "}
                      {entry().blanked} dark incl. {entry().travel} joining ·
                      dwell {entry().dwell}
                    </div>
                  )}
                </Show>
                <div class="grid grid-cols-3 gap-2">
                  <NumberField
                    label="Phase (°)"
                    min={0}
                    max={359}
                    value={layer().phase}
                    update={(phase) => update(i, { phase })}
                  />
                  <NumberField
                    label="Speed (rpm)"
                    min={-60}
                    max={60}
                    value={layer().speed}
                    update={(speed) => update(i, { speed })}
                  />
                  <NumberField
                    label="Intensity (%)"
                    min={0}
                    max={100}
                    value={layer().intensity}
                    update={(intensity) => update(i, { intensity })}
                  />
                </div>
              </fieldset>
            )}
          </Index>
          <Show when={layers().length}>
            <div
              class="text-xs tabular-nums"
              classList={{ "text-amber-300": !fits() }}
            >
              <Show
                when={cost()}
                fallback="Check layer settings and pattern references."
              >
                {(scan) => (
                  <>
                    {!fits() && "Over budget · "}Maximum · {scan().required} /{" "}
                    {scan().budget} points · {scan().refreshHz.toFixed(1)} Hz ·
                    max dwell {scan().maxDwell} pts
                  </>
                )}
              </Show>
            </div>
          </Show>
          <Show when={!pending() && stale()}>
            <p role="alert" class="text-xs text-amber-300">
              The saved layers changed while you were editing. Discard layer
              edits to reload the current stack.
            </p>
          </Show>
          <Button
            variant="primary"
            disabled={!props.fixtureUid || !fits() || stale()}
            onClick={apply}
          >
            Apply layers
          </Button>
          <Show when={currentDraft()}>
            <Button variant="subtle" onClick={() => reset(props.fixtureUid!)}>
              Discard layer edits
            </Button>
          </Show>
          <Show when={unpatched().length}>
            <h3 class="border-t border-neutral-700 pt-3 font-semibold">
              Unpatched projectors
            </h3>
            <For each={unpatched()}>
              {(stack) => (
                <div class="flex items-center gap-2">
                  <div class="min-w-0 flex-1 text-xs">
                    <span class="font-mono">
                      {stack.fixture_uid.slice(0, 8)}
                    </span>
                    <p class="truncate text-neutral-400">
                      {stack.layers
                        .map((layer) => find(layer.pattern_id)?.name)
                        .join(", ")}
                    </p>
                  </div>
                  <Button
                    size="compact"
                    onClick={() =>
                      setClearing({
                        ...stack,
                        layers: stack.layers.map((layer) => ({ ...layer })),
                      })
                    }
                  >
                    Clear layers
                  </Button>
                </div>
              )}
            </For>
          </Show>
        </fieldset>
      </div>
      <DeleteConfirmModal
        isOpen={!!clearing()}
        title="Clear layers"
        message={`Remove all saved layers from unpatched projector ${clearing()?.fixture_uid.slice(0, 8)}? Shared patterns will remain available.`}
        confirmLabel="Clear layers"
        onCancel={() => setClearing(undefined)}
        onConfirm={clearMissing}
      />
      <DeleteConfirmModal
        isOpen={!!deleting()}
        title="Delete pattern"
        message={`Delete “${deleting()?.name}”?`}
        confirmLabel="Delete"
        onCancel={() => setDeleting(undefined)}
        onConfirm={remove}
      />
    </Show>
  );
}
