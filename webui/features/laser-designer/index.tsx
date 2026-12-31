// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { XIcon } from "@squidlab/phosphor-solid/x";
import { createMemo, createSignal, For, onMount, Show } from "solid-js";
import {
  Checkbox,
  Input,
  NativeSelect,
} from "../../components/ui/form-controls";
import { SegmentedControl } from "../../components/ui/segmented-control";
import { Button } from "../../components/ui/visual-language/button";
import { applyBuiltinPattern } from "../../lib/laser-library";
import {
  blackoutLasers,
  laserBlackout,
  resetSimulation,
  virtualLaserCounts,
} from "../../lib/laser-output";
import { laserReferenceScan } from "../../lib/laser-reference-scan";
import {
  defaultTiming,
  inspectLaserScan,
} from "../../lib/laser-scan-inspector";
import { useStore } from "../../lib/use-nanostore";
import { loadWasmBridge } from "../../lib/wasm-module";
import { fixtures, pushToast } from "../../state/appStores";
import { workspaceOverlay } from "../../state/layout-switcher";
import { Engineering } from "./engineering";
import { LibraryEditor } from "./library-editor";
import { LivePool } from "./live-pool";
import { patterns, trace } from "./paths";
import { VectorEditor } from "./vector-editor";
import "./laser-designer.css";

/** Plot projector coordinates with Y up, using a moving highlight in the pattern pool. */
function ScanPlot(props: {
  samples: Float32Array;
  thumbnail?: boolean;
  travel?: boolean;
  points?: boolean;
  exclusion?: boolean;
}) {
  /** Reuse the same paths as the operator toggles the overlays. */
  const paths = createMemo(() => trace(props.samples));
  return (
    <svg
      viewBox="-1.15 -1.15 2.3 2.3"
      class="h-full w-full"
      aria-hidden="true"
      fill="none"
    >
      <Show when={!props.thumbnail}>
        <path
          d="M-1 -1H1V1H-1Z M-1 0H1 M0 -1V1"
          stroke="#38505a"
          stroke-width="0.005"
        />
        <path
          d="M-1 -.5H1 M-1 .5H1 M-.5 -1V1 M.5 -1V1"
          stroke="#22343b"
          stroke-width="0.004"
        />
      </Show>
      <Show when={props.exclusion}>
        <rect
          x="-0.2"
          y="-1"
          width="0.4"
          height="2"
          fill="#ef4444"
          fill-opacity="0.2"
          stroke="#ef7777"
          stroke-width="0.005"
        />
      </Show>
      <path
        d={paths().lit}
        stroke="#55e4ed"
        stroke-width={props.thumbnail ? 0.045 : 0.009}
      />
      <Show when={props.thumbnail}>
        <path
          class="nf-laser-highlight"
          d={paths().lit}
          stroke="white"
          stroke-width="0.08"
          pathLength="1"
          stroke-dasharray=".12 .88"
        />
      </Show>
      <Show when={props.travel}>
        <path
          d={paths().travel}
          stroke="#ffb95d"
          stroke-width="0.007"
          stroke-dasharray=".03 .024"
        />
      </Show>
      <Show when={props.points}>
        <For
          each={Array.from(
            { length: props.samples.length / 3 },
            (_, i) => i * 3,
          )}
        >
          {(i) => (
            <Show when={!props.samples[i + 2] || props.travel}>
              <circle
                cx={props.samples[i]}
                cy={-props.samples[i + 1]}
                r="0.009"
                fill={props.samples[i + 2] ? "#ffb95d" : "#c4fbff"}
              />
            </Show>
          )}
        </For>
      </Show>
    </svg>
  );
}

/** Inspect a local draft and explicitly send only its pattern to one virtual projector. */
export function LaserDesigner() {
  const patched = useStore(fixtures);
  const [selected, setSelected] = createSignal(patterns[0]);
  const [pps, setPps] = createSignal("30000");
  const [target, setTarget] = createSignal("30");
  const [travel, setTravel] = createSignal(true);
  const [points, setPoints] = createSignal(false);
  const [exclusion, setExclusion] = createSignal(false);
  const [uid, setUid] = createSignal("");
  const counts = useStore(virtualLaserCounts);
  const blackout = useStore(laserBlackout);
  /** Report the simulation separately from any creative draft in the inspector. */
  const status = createMemo(() => {
    if (blackout()) return "Blackout";
    const values = Object.values(counts());
    if (!values.length) return "Virtual preview";
    if (values.some((count) => count < 0)) return "Simulation inhibited";
    return `Virtual DAC · ${values.filter((count) => count > 0).length}/${values.length} active`;
  });
  const [view, setView] = createSignal<
    "scan" | "edit" | "live" | "vector" | "engineering"
  >("scan");
  const [timing, setTiming] = createSignal(defaultTiming);
  const [ideal, setIdeal] = createSignal(false);
  const [pending, setPending] = createSignal(false);
  const [ready, setReady] = createSignal(false);
  const [error, setError] = createSignal(false);
  /** Initialize the same Rust processor even if no visualizer is mounted. */
  onMount(() => {
    void loadWasmBridge().then(
      () => setReady(true),
      () => setError(true),
    );
  });
  /** Exclude other fixture types, including DMX fixtures with a Pattern attribute. */
  const projectors = createMemo(() =>
    Object.values(patched())
      .filter((fixture) => fixture.layout === "virtual-laser")
      .map((fixture) => fixture.identifiers)
      .sort((a, b) => a.id - b.id),
  );
  /** A removed fixture must never cause silent retargeting. */
  const projector = () =>
    projectors().find((candidate) => candidate.uid === uid());
  /** Clock edits affect the inspection locally and never alter the programmer. */
  const scan = createMemo(() =>
    ready()
      ? inspectLaserScan(
          selected().key,
          Number(pps()),
          Number(target()),
          exclusion(),
          timing(),
        )
      : null,
  );
  /** Preserve the distinction between a fully blocked shape and a rejected point budget. */
  const issue = createMemo(() => {
    const draft = scan();
    if (!draft)
      return "Use whole numbers, positive rates and 0–32 blanking points.";
    if (draft.required > draft.budget) return "Over budget";
    if (!draft.samples.length || draft.blanked === draft.required)
      return "Fully masked";
    return null;
  });
  /** Only unmasked shapes can be represented by the fixture's Pattern control. */
  const canApply = () =>
    !!projector() && !issue() && !exclusion() && !pending();

  /** Bind the single explicit fixture UID so an empty selection cannot affect the current rig. */
  async function applyPattern() {
    const fixture = projector();
    if (!fixture || !canApply()) return;
    const pattern = selected();
    setPending(true);
    try {
      if (await applyBuiltinPattern(fixture.uid, pattern.value))
        pushToast(
          "success",
          `Applied ${pattern.label} to fixture ${fixture.id}.`,
        );
    } catch {
      pushToast("error", "Could not reach the programmer.");
    } finally {
      setPending(false);
    }
  }

  /** Keep the fixture target when changing between draft and programmer views. */
  function ProjectorSelect() {
    return (
      <label class="grid gap-1">
        Virtual projector
        <NativeSelect
          value={projector()?.uid ?? ""}
          disabled={!projectors().length}
          onChange={(e) => setUid(e.currentTarget.value)}
        >
          <option value="">
            {projectors().length
              ? "Choose projector"
              : "No virtual lasers patched"}
          </option>
          <For each={projectors()}>
            {(fixture) => (
              <option value={fixture.uid}>
                {fixture.id} · {fixture.label || "Virtual Laser"}
              </option>
            )}
          </For>
        </NativeSelect>
      </label>
    );
  }

  return (
    <section
      class="flex h-full flex-col overflow-auto text-sm"
      aria-label="Laser Designer"
    >
      <header class="flex flex-wrap items-center gap-3 border-b border-neutral-700 px-4 py-2">
        <h2 class="font-semibold">Laser Designer</h2>
        <span class="mr-auto text-xs text-neutral-400">{status()}</span>
        <Show when={status() === "Simulation inhibited"}>
          <Button variant="subtle" onClick={resetSimulation}>
            Restart simulation
          </Button>
        </Show>
        <Show when={view() !== "engineering"}>
          <Button
            variant="subtle"
            disabled={blackout()}
            onClick={blackoutLasers}
          >
            Blackout all
          </Button>
        </Show>
        <SegmentedControl
          label="Designer view"
          value={view()}
          onChange={setView}
          options={[
            { value: "scan", label: "Scan inspector" },
            { value: "vector", label: "Vector editor" },
            { value: "edit", label: "Patterns & layers" },
            { value: "live", label: "Live pool" },
            { value: "engineering", label: "Engineering" },
          ]}
        />
        <Button
          size="icon"
          variant="subtle"
          aria-label="Close Laser Designer"
          onClick={() => workspaceOverlay.set(null)}
        >
          <XIcon class="size-4" />
        </Button>
      </header>
      <Show
        when={ready()}
        fallback={
          <p class="p-4">
            {error() ? "Could not load scan processor." : "Loading scans…"}
          </p>
        }
      >
        <Show when={view() === "engineering"}>
          <Engineering
            projectors={projectors()}
            uid={uid()}
            onSelect={setUid}
          />
        </Show>
        <VectorEditor active={view() === "vector"} />
        <LibraryEditor
          active={view() === "edit"}
          projectors={projectors()}
          fixtureUid={projector()?.uid}
          initialShape={selected().key}
          picker={<ProjectorSelect />}
        />
        <Show when={view() === "live"}>
          <LivePool
            fixtureUid={projector()?.uid}
            picker={<ProjectorSelect />}
          />
        </Show>
        <div class="nf-laser-workspace" hidden={view() !== "scan"}>
          <div class="overflow-auto p-4">
            <h3 class="mb-3 font-semibold">Pattern pool</h3>
            <div class="grid grid-cols-2 gap-2">
              <For each={patterns}>
                {(pattern) => (
                  <button
                    type="button"
                    class="nf-laser-pattern"
                    aria-pressed={selected() === pattern}
                    onClick={() => setSelected(pattern)}
                  >
                    <div class="h-16">
                      <Show when={laserReferenceScan(pattern.key)}>
                        {(samples) => (
                          <ScanPlot samples={samples()} thumbnail />
                        )}
                      </Show>
                    </div>
                    {pattern.label}
                  </button>
                )}
              </For>
            </div>
          </div>
          <div class="flex min-h-0 flex-col gap-3 bg-[#081116] p-4">
            <h3 class="font-semibold">{selected().label}</h3>
            <div class="relative grid min-h-0 flex-1 grid-cols-1 grid-rows-1 place-items-center">
              <Show when={scan()}>
                {(draft) => (
                  <ScanPlot
                    samples={
                      ideal() && !exclusion() && !issue()
                        ? (laserReferenceScan(selected().key) ??
                          draft().samples)
                        : draft().samples
                    }
                    travel={travel()}
                    points={points()}
                    exclusion={exclusion()}
                  />
                )}
              </Show>
              <Show when={issue()}>
                <span class="absolute rounded bg-neutral-900 px-3 py-2 text-amber-300">
                  {issue()}
                </span>
              </Show>
            </div>
            <div class="flex flex-wrap gap-4 text-xs">
              <label class="flex items-center gap-2 text-amber-300">
                <Checkbox
                  checked={travel()}
                  onChange={(e) => setTravel(e.currentTarget.checked)}
                />
                Blanked travel
              </label>
              <label class="flex items-center gap-2">
                <Checkbox
                  checked={points()}
                  onChange={(e) => setPoints(e.currentTarget.checked)}
                />
                Sample points
              </label>
              <label class="flex items-center gap-2 text-red-300">
                <Checkbox
                  checked={exclusion()}
                  onChange={(e) => setExclusion(e.currentTarget.checked)}
                />
                Preview exclusion
              </label>
              <label class="flex items-center gap-2">
                <Checkbox
                  checked={ideal() && !exclusion() && !issue()}
                  disabled={exclusion() || !!issue()}
                  onChange={(e) => setIdeal(e.currentTarget.checked)}
                />
                Source vertices
              </label>
            </div>
          </div>
          <div class="flex flex-col gap-3 overflow-auto p-4">
            <h3 class="font-semibold">Scan inspector</h3>
            <label class="grid gap-1">
              Points per second
              <Input
                type="number"
                min="1"
                value={pps()}
                onInput={(e) => setPps(e.currentTarget.value)}
              />
            </label>
            <label class="grid gap-1">
              Target refresh (Hz)
              <Input
                type="number"
                min="1"
                value={target()}
                onInput={(e) => setTarget(e.currentTarget.value)}
              />
            </label>
            <details>
              <summary class="cursor-pointer">Timing preview</summary>
              <For each={["blankBefore", "blankAfter"] as const}>
                {(key) => (
                  <label class="grid gap-1">
                    {key === "blankBefore" ? "Blank before" : "Blank after"}{" "}
                    (pts)
                    <Input
                      type="number"
                      min="0"
                      max="32"
                      value={timing()[key]}
                      onInput={(e) =>
                        setTiming({
                          ...timing(),
                          [key]: e.currentTarget.valueAsNumber,
                        })
                      }
                    />
                  </label>
                )}
              </For>
              <label class="flex items-center gap-2">
                <Checkbox
                  checked={timing().cornerDwell}
                  onChange={(e) =>
                    setTiming({
                      ...timing(),
                      cornerDwell: e.currentTarget.checked,
                    })
                  }
                />
                Corner dwell
              </label>
              <Button onClick={() => setTiming(defaultTiming)}>
                Reset timing
              </Button>
            </details>
            <Show when={scan()}>
              {(inspection) => (
                <dl class="nf-laser-metrics">
                  <dt>Point budget</dt>
                  <dd
                    classList={{
                      "text-amber-300":
                        inspection().required > inspection().budget,
                    }}
                  >
                    {inspection().required} / {inspection().budget}
                  </dd>
                  <dt>Blanked points</dt>
                  <dd>{inspection().blanked}</dd>
                  <dt>Timing points</dt>
                  <dd>{inspection().compensation}</dd>
                  <dt>Max dwell</dt>
                  <dd>{inspection().maxDwell} pts</dd>
                  <dt>Cycle time</dt>
                  <dd>{inspection().durationMs.toFixed(2)} ms</dd>
                  <dt>Max refresh</dt>
                  <dd>{inspection().refreshHz.toFixed(1)} Hz</dd>
                </dl>
              )}
            </Show>
            <h3 class="border-t border-neutral-700 pt-3 font-semibold">
              Programmer
            </h3>
            <ProjectorSelect />
            <Button
              variant="primary"
              disabled={!canApply()}
              onClick={applyPattern}
            >
              Apply pattern
            </Button>
            <p class="text-xs text-neutral-400">
              {exclusion()
                ? "The exclusion is a preview only. It changes no output settings. Turn it off to apply the pattern."
                : "Applies the shape only. Layers stay saved and intensity stays unchanged. Rates and timing are for inspection only."}
            </p>
          </div>
        </div>
      </Show>
    </section>
  );
}
