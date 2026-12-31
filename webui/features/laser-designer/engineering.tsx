// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  createMemo,
  createSignal,
  For,
  Index,
  onCleanup,
  Show,
} from "solid-js";
import {
  Checkbox,
  Input,
  NativeSelect,
} from "../../components/ui/form-controls";
import { Button } from "../../components/ui/visual-language/button";
import {
  type Calibration,
  calibrationError,
  calibrationFor,
  calibrationHistory,
  saveCalibration,
} from "../../lib/laser-calibration";
import { freshLaserFrame, virtualCycle } from "../../lib/laser-frame";
import {
  blackoutLasers,
  laserBlackout,
  laserEvents,
  laserHealth,
  laserInhibition,
  laserPreview,
  resetSimulation,
  virtualLaserCounts,
} from "../../lib/laser-output";
import { inspectVector } from "../../lib/laser-scan-inspector";
import {
  defaultZone,
  type LaserZone,
  mapZone,
  transform,
  zoneError,
} from "../../lib/laser-zones";
import { useShallowStore } from "../../lib/use-shallow-store";
import { trace } from "./paths";

type Point = [number, number];
const corners: Point[] = [
  [-1, -1],
  [1, -1],
  [1, 1],
  [-1, 1],
];
const geometry = [
  ["centerX", "Center X"],
  ["centerY", "Center Y"],
  ["width", "Half width"],
  ["height", "Half height"],
  ["rotation", "Rotation (°)"],
  ["skew", "Skew"],
] as const;
const bounds = ["minX", "maxX", "minY", "maxY"] as const;
const volumeBounds = [...bounds, "minZ", "maxZ"] as const;
const previews = ["Grid", "Boundary", "Axes", "Live scan"] as const;
type Preview = (typeof previews)[number];

/** Use ordered, blank-separated strokes with the same processor as saved artwork. */
function alignment(mode: Preview) {
  const lines: Point[][] = [];
  if (mode === "Boundary") lines.push([...corners, corners[0]]);
  else
    for (const v of mode === "Grid" ? [-0.6, 0, 0.6] : [0]) {
      lines.push(
        [
          [-1, v],
          [1, v],
        ],
        [
          [v, -1],
          [v, 1],
        ],
      );
    }
  const scan = inspectVector(
    lines.map((line) => line.map(([x, y]) => ({ x, y, rgb: 0xffffff }))),
  );
  if (!scan?.samples.length) throw new Error("Alignment scan unavailable");
  return scan.samples;
}

/** Project near and far faces and their joining edges into the scanner's view. */
function boxPath(box: LaserZone["exclusions"][number]) {
  const face = (z: number) =>
    corners.map(([x, y]) =>
      [
        (x < 0 ? box.minX : box.maxX) / z,
        -(y < 0 ? box.minY : box.maxY) / z,
      ].join(" "),
    );
  const near = face(box.minZ),
    far = face(box.maxZ);
  return (
    "M" +
    near.join("L") +
    "Z M" +
    far.join("L") +
    "Z " +
    near.map((xy, i) => "M" + xy + "L" + far[i]).join(" ")
  );
}

/** Display a single editable coordinate without coercing an empty field into a valid zero. */
function Coordinate(props: {
  label: string;
  value: number;
  onEdit: (v: number) => void;
}) {
  return (
    <label class="grid min-w-0 gap-1">
      {props.label}
      <Input
        type="number"
        step="any"
        value={Number.isFinite(props.value) ? props.value : ""}
        onInput={(e) => props.onEdit(e.currentTarget.valueAsNumber)}
      />
    </label>
  );
}

/** Couple zone, device binding and revision so a projector switch never reuses another draft. */
export function Engineering(props: {
  projectors: { uid: string; id: number; label?: string }[];
  uid: string;
  onSelect: (uid: string) => void;
}) {
  const events = useShallowStore(laserEvents);
  const history = useShallowStore(calibrationHistory);
  const health = useShallowStore(laserHealth);
  const counts = useShallowStore(virtualLaserCounts);
  const blackout = useShallowStore(laserBlackout);
  const inhibit = useShallowStore(laserInhibition);
  const [draft, setDraft] = createSignal<Calibration>();
  const [error, setError] = createSignal("");
  const [mode, setMode] = createSignal<Preview>("Grid");
  const [tick, setTick] = createSignal(0);
  const [frozen, setFrozen] = createSignal<Float32Array>();
  const [cursor, setCursor] = createSignal(0);
  const [travel, setTravel] = createSignal(true);
  const timer = setInterval(() => {
    if (mode() === "Live scan" && !frozen()) setTick((i) => i + 1);
  }, 100);
  onCleanup(() => clearInterval(timer));
  /** Resolve the selected fixture against the current patch before reading local calibration. */
  const uid = createMemo(
    () => props.projectors.find((item) => item.uid === props.uid)?.uid ?? "",
  );
  /** A new revision invalidates an old draft even when the same projector remains selected. */
  const saved = createMemo(() => {
    history();
    return calibrationFor(uid());
  });
  /** Exclude removed fixtures and invalidated revisions from every control. */
  const current = createMemo(() => {
    const local = draft();
    return local && local.uid === uid() && local.revision === saved().revision
      ? local
      : saved();
  });
  /** Read the geometry separately to avoid redrawing on transport health updates. */
  const zone = createMemo(() => current().zone);
  /** Explain draft validation before allowing a save. */
  const issue = createMemo(
    () =>
      zoneError(zone()) ||
      (!current().binding.trim() ? "Enter a virtual binding." : ""),
  );
  /** Never replace the binding identity when changing the mask or zone. */
  function edit(patch: Partial<LaserZone>) {
    setError("");
    setFrozen(undefined);
    setDraft({ ...current(), zone: { ...zone(), ...patch } });
  }
  /** Only explicit confirmation writes the selected projector's complete revision. */
  function save() {
    if (!uid() || issue() || calibrationError) return;
    try {
      saveCalibration(uid(), current().binding.trim(), zone());
      setError("");
      setDraft(undefined);
      setFrozen(undefined);
    } catch (e) {
      setError(
        e instanceof Error ? e.message : "Could not save this calibration.",
      );
    }
  }
  /** Reconstruct from fresh compact state only. Local test artwork never enters playback. */
  const source = createMemo(() => {
    if (mode() !== "Live scan") return alignment(mode());
    tick();
    const preview = laserPreview();
    if (
      !uid() ||
      !preview ||
      !freshLaserFrame(
        preview.frame,
        performance.timeOrigin + performance.now(),
      )
    )
      return new Float32Array();
    return virtualCycle(preview.frame, uid(), preview.assets.library);
  });
  /** Run both local test and live scans through the same mapping, including dark travel. */
  const scan = createMemo<{
    error: string;
    samples?: Float32Array;
    lit?: string;
    travel?: string;
    masked?: number;
  }>(() => {
    if (issue()) return { error: issue() };
    try {
      const points = frozen() ?? source();
      if (!points) throw new Error("Rejected input scan");
      if (!points.length)
        return {
          error:
            "No fresh lit cycle. Choose an alignment pattern for a local test.",
        };
      const result = mapZone(points, zone());
      return { ...result, ...trace(result.samples), error: "" };
    } catch (e) {
      return { error: e instanceof Error ? e.message : "Mapping rejected" };
    }
  });
  /** Keep optical coordinates Y-up and mark the start of the ordered boundary. */
  const outline = createMemo(() =>
    corners
      .map(([x, y]) => {
        const [u, v] = transform(x, y, zone());
        return u + " " + -v;
      })
      .join(" "),
  );
  /** Step through a private scan copy with stable sample coordinates. */
  const point = createMemo(() => {
    const samples = scan().samples;
    if (!samples || !frozen()) return null;
    const i = cursor() * 3;
    return i < samples.length
      ? { x: samples[i], y: samples[i + 1], dark: !!samples[i + 2] }
      : null;
  });
  /** Freeze only the diagnostic feed. The virtual transport and status continue to advance. */
  function freeze() {
    setCursor(0);
    setFrozen(frozen() ? undefined : source()?.slice());
  }
  /** Explain each projector state independently of preview and draft validation. */
  function state(id: string) {
    if (blackout()) return inhibit() || "Blackout";
    return (
      health()[id]?.reason ||
      (counts()[id] === undefined
        ? "Waiting for frame"
        : counts()[id] < 0
          ? "Inhibited"
          : counts()[id]
            ? "Scanning"
            : "Dark")
    );
  }
  const aside =
    "flex min-h-0 flex-col gap-3 overflow-auto p-4 text-xs [&>*]:shrink-0";
  return (
    <div data-testid="engineering" class="nf-laser-workspace">
      <div class={aside}>
        <h3 class="text-sm font-semibold">Calibration</h3>
        <label class="grid gap-1">
          Virtual projector
          <NativeSelect
            value={uid()}
            disabled={!props.projectors.length}
            onChange={(e) => {
              setError("");
              setDraft(undefined);
              setFrozen(undefined);
              props.onSelect(e.currentTarget.value);
            }}
          >
            <option value="">
              {props.projectors.length
                ? "Choose projector"
                : "No virtual lasers patched"}
            </option>
            <For each={props.projectors}>
              {(item) => (
                <option value={item.uid}>
                  {item.id} · {item.label || "Virtual Laser"}
                </option>
              )}
            </For>
          </NativeSelect>
        </label>
        <Show
          when={uid()}
          fallback={
            <p class="text-neutral-400">
              Select a projector to edit its zone. The alignment preview uses
              the full field until then.
            </p>
          }
        >
          <label class="grid gap-1">
            Virtual binding
            <Input
              value={current().binding}
              onInput={(e) => {
                setError("");
                setDraft({ ...current(), binding: e.currentTarget.value });
              }}
            />
          </label>
          <label class="grid gap-1">
            Zone name
            <Input
              value={zone().name}
              onInput={(e) => edit({ name: e.currentTarget.value })}
            />
          </label>
          <div class="grid grid-cols-2 gap-2">
            <For each={geometry}>
              {([key, label]) => (
                <Coordinate
                  label={label}
                  value={zone()[key]}
                  onEdit={(value) => edit({ [key]: value })}
                />
              )}
            </For>
            <label class="flex items-center gap-2">
              <Checkbox
                checked={zone().flipX}
                onChange={(e) => edit({ flipX: e.currentTarget.checked })}
              />
              Flip X
            </label>
            <label class="flex items-center gap-2">
              <Checkbox
                checked={zone().flipY}
                onChange={(e) => edit({ flipY: e.currentTarget.checked })}
              />
              Flip Y
            </label>
          </div>
          <p class="text-neutral-400">
            Scanner coordinates run from −1 to +1. Save to apply to the virtual
            DAC and latch blackout.
          </p>
          <Show when={issue() || error()}>
            <p role="alert" class="text-amber-300">
              {issue() || error()}
            </p>
          </Show>
          <Button
            variant="primary"
            disabled={!!issue() || !!calibrationError || current() === saved()}
            onClick={save}
          >
            Save calibration
          </Button>
          <div class="flex flex-wrap gap-2">
            <Button
              size="compact"
              onClick={() => {
                setDraft(undefined);
                setFrozen(undefined);
                setError("");
              }}
            >
              Discard draft
            </Button>
            <Button size="compact" onClick={() => edit(defaultZone())}>
              Full field
            </Button>
          </div>
        </Show>
      </div>
      <div class="flex min-h-0 flex-col gap-3 overflow-auto border-x border-neutral-700 p-4 text-xs">
        <div class="flex flex-wrap items-center gap-2">
          <h3 class="mr-auto text-sm font-semibold">Scanner field</h3>
          <NativeSelect
            aria-label="Alignment preview"
            value={mode()}
            onChange={(e) => {
              setFrozen(undefined);
              setMode(e.currentTarget.value as Preview);
            }}
          >
            <For each={previews}>{(value) => <option>{value}</option>}</For>
          </NativeSelect>
          <Button
            size="compact"
            onClick={freeze}
            disabled={!frozen() && !scan().samples?.length}
          >
            {frozen() ? "Resume scan" : "Freeze scan"}
          </Button>
        </div>
        <div class="relative min-h-56 flex-1 rounded-md bg-[#081116]">
          <svg
            viewBox="-1.12 -1.12 2.24 2.24"
            role="img"
            aria-label="Mapped scan"
            class="h-full w-full"
            fill="none"
          >
            <path
              d="M-1 -1H1V1H-1Z M-1 0H1 M0 -1V1 M-1 -.5H1 M-1 .5H1 M-.5 -1V1 M.5 -1V1"
              stroke="#294450"
              stroke-width=".005"
            />
            <Show when={!issue()}>
              <polygon
                points={outline()}
                stroke="#8c9ba5"
                stroke-width=".006"
                stroke-dasharray=".012 .024"
              />
              <For each={zone().masks}>
                {(m) => (
                  <rect
                    x={m.minX}
                    y={-m.maxY}
                    width={m.maxX - m.minX}
                    height={m.maxY - m.minY}
                    fill="#fb7185"
                    fill-opacity=".2"
                    stroke="#fb7185"
                    stroke-width=".007"
                  />
                )}
              </For>
              <For each={zone().exclusions}>
                {(box) => (
                  <path d={boxPath(box)} stroke="#c4a4ff" stroke-width=".007" />
                )}
              </For>
              <Show when={travel()}>
                <path
                  d={scan().travel}
                  stroke="#ffb443"
                  stroke-width=".006"
                  stroke-dasharray=".02 .016"
                />
              </Show>
              <path d={scan().lit} stroke="#55e4ed" stroke-width=".009" />
              <Show when={point()}>
                {(p) => (
                  <circle
                    cx={p().x}
                    cy={-p().y}
                    r=".026"
                    stroke="#fff"
                    stroke-width=".009"
                    fill={p().dark ? "#ffa235" : "#55e4ed"}
                  />
                )}
              </Show>
            </Show>
          </svg>
        </div>
        <Show when={point()}>
          {(p) => (
            <div class="grid gap-1 tabular-nums">
              <input
                aria-label="Scan sample"
                type="range"
                min="0"
                max={(scan().samples?.length ?? 0) / 3 - 1}
                step="1"
                value={cursor()}
                onInput={(e) => setCursor(e.currentTarget.valueAsNumber)}
              />
              <span>
                #{cursor() + 1} · {(cursor() / 30).toFixed(3)} ms ·{" "}
                {p().dark ? "Dark" : "Lit"} · X {p().x.toFixed(4)} · Y{" "}
                {p().y.toFixed(4)}
              </span>
            </div>
          )}
        </Show>
        <div class="flex flex-wrap items-center gap-3">
          <span class="text-cyan-300">Lit</span>
          <label class="flex items-center gap-1 text-amber-300">
            <Checkbox
              checked={travel()}
              onChange={(e) => setTravel(e.currentTarget.checked)}
            />
            Travel
          </label>
          <span class="text-rose-300">Mask</span>
          <span class="text-violet-300">3D box</span>
          <Show when={scan().samples}>
            {(samples) => (
              <span class="ml-auto tabular-nums">
                {samples().length / 3} / 1,000 pts · {scan().masked} masked
              </span>
            )}
          </Show>
        </div>
        <p class="text-neutral-400">
          {scan().error ||
            "Local draft preview · 30,000 pts/s · no test pattern is sent to output."}
        </p>
        <Show when={uid()}>
          <div class="flex flex-wrap items-center gap-2">
            <h3 class="mr-auto text-sm font-semibold">Exclusions</h3>
            <Button
              size="compact"
              onClick={() =>
                edit({
                  masks: [
                    ...zone().masks,
                    { minX: -0.15, maxX: 0.15, minY: -1, maxY: 1 },
                  ],
                })
              }
            >
              Add mask
            </Button>
            <Button
              size="compact"
              onClick={() =>
                edit({
                  exclusions: [
                    ...zone().exclusions,
                    {
                      minX: 0.5,
                      maxX: 1.5,
                      minY: -1,
                      maxY: 1,
                      minZ: 2,
                      maxZ: 4,
                    },
                  ],
                })
              }
            >
              Add 3D exclusion
            </Button>
          </div>
          <div class="grid max-h-48 shrink-0 gap-3 overflow-auto">
            <Index each={zone().masks}>
              {(m, i) => (
                <fieldset class="grid gap-1">
                  <div class="flex items-center justify-between">
                    <span class="text-rose-300">
                      Mask {i + 1} · scanner space
                    </span>
                    <Button
                      size="compact"
                      aria-label={"Remove mask " + (i + 1)}
                      onClick={() =>
                        edit({ masks: zone().masks.filter((_, j) => j !== i) })
                      }
                    >
                      Remove
                    </Button>
                  </div>
                  <div class="grid grid-cols-4 gap-2">
                    <For each={bounds}>
                      {(k) => (
                        <Coordinate
                          label={k}
                          value={m()[k]}
                          onEdit={(value) =>
                            edit({
                              masks: zone().masks.map((b, j) =>
                                i === j ? { ...b, [k]: value } : b,
                              ),
                            })
                          }
                        />
                      )}
                    </For>
                  </div>
                </fieldset>
              )}
            </Index>
            <Index each={zone().exclusions}>
              {(box, i) => (
                <fieldset class="grid gap-1">
                  <div class="flex items-center justify-between">
                    <span class="text-violet-300">
                      Box {i + 1} · projector metres · +Z forward
                    </span>
                    <Button
                      size="compact"
                      aria-label={"Remove box " + (i + 1)}
                      onClick={() =>
                        edit({
                          exclusions: zone().exclusions.filter(
                            (_, j) => j !== i,
                          ),
                        })
                      }
                    >
                      Remove
                    </Button>
                  </div>
                  <div class="grid grid-cols-3 gap-2 xl:grid-cols-6">
                    <For each={volumeBounds}>
                      {(k) => (
                        <Coordinate
                          label={k}
                          value={box()[k]}
                          onEdit={(value) =>
                            edit({
                              exclusions: zone().exclusions.map((b, j) =>
                                i === j ? { ...b, [k]: value } : b,
                              ),
                            })
                          }
                        />
                      )}
                    </For>
                  </div>
                </fieldset>
              )}
            </Index>
          </div>
        </Show>
      </div>
      <div class={aside}>
        <h3 class="text-sm font-semibold">Device monitor</h3>
        <Button variant="danger" onClick={() => blackoutLasers()}>
          Blackout all
        </Button>
        <Show when={blackout() || calibrationError || inhibit()}>
          <p class="text-amber-300" role="status">
            {calibrationError || inhibit() || "Blackout latched"}
          </p>
        </Show>
        <Button disabled={!!calibrationError} onClick={() => resetSimulation()}>
          Reset simulation
        </Button>
        <p class="text-neutral-400">
          Virtual only. Reset clears simulated faults and waits for a fresh
          frame. Physical output stays disabled.
        </p>
        <details>
          <summary class="cursor-pointer">Simulation events</summary>
          <For
            each={events().filter((e) => !e.uid || !uid() || e.uid === uid())}
            fallback={<p>No faults recorded.</p>}
          >
            {(e) => (
              <p class="mt-2 text-neutral-400">
                {new Date(e.at).toLocaleTimeString()} · #{e.seq} ·{" "}
                {e.uid ? "r" + e.revision + " · " : ""}
                {e.reason}
              </p>
            )}
          </For>
        </details>
        <For each={props.projectors}>
          {(item) => (
            <div class="grid gap-1 border-t border-neutral-700 pt-2">
              <div class="flex justify-between gap-2 font-semibold">
                <span class="truncate">
                  {item.id} · {item.label || "Virtual Laser"}
                </span>
                <span class="shrink-0">
                  {Math.max(0, counts()[item.uid] ?? 0)} pts
                </span>
              </div>
              <div
                classList={{
                  "text-amber-300": blackout() || counts()[item.uid] < 0,
                  "text-teal-300": !blackout() && counts()[item.uid] > 0,
                }}
              >
                {state(item.uid)}
              </div>
              <Show when={health()[item.uid]}>
                {(detail) => (
                  <div class="text-neutral-400 tabular-nums">
                    #{detail().seq} · {detail().latency.toFixed(1)} ms ·{" "}
                    {detail().masked} masked
                  </div>
                )}
              </Show>
            </div>
          )}
        </For>
        <Show when={uid()}>
          <h3 class="mt-2 border-t border-neutral-700 pt-3 text-sm font-semibold">
            Calibration history
          </h3>
          <For
            each={history()
              .filter((change) => change.uid === uid())
              .sort((a, b) => b.revision - a.revision)}
            fallback={<p class="text-neutral-400">Using the default zone.</p>}
          >
            {(change) => (
              <div class="grid gap-1 break-words">
                <span>
                  Revision {change.revision} · {change.zone.name}
                </span>
                <span class="text-neutral-400">{change.binding}</span>
                <span class="text-neutral-400">
                  {new Date(change.at).toLocaleString()}
                </span>
                <Button
                  size="compact"
                  onClick={() => {
                    setError("");
                    setFrozen(undefined);
                    setDraft({
                      ...saved(),
                      binding: change.binding,
                      zone: change.zone,
                    });
                  }}
                >
                  Load draft
                </Button>
              </div>
            )}
          </For>
        </Show>
      </div>
    </div>
  );
}
