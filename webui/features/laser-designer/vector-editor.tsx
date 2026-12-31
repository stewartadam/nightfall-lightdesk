// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createMemo, createSignal, For, Index, Show } from "solid-js";
import { v4 as uuidv4 } from "uuid";
import {
  Checkbox,
  Input,
  NativeSelect,
} from "../../components/ui/form-controls";
import { Button } from "../../components/ui/visual-language/button";
import { inspectLaserLayers } from "../../lib/laser-layer-scan";
import {
  type LaserPattern,
  laserLibrary,
  savePattern,
} from "../../lib/laser-library";
import {
  defaultTiming as defaults,
  inspectVector,
  type LaserScanInspection,
} from "../../lib/laser-scan-inspector";
import { createEffect } from "../../lib/solid-compat";
import { useShallowStore } from "../../lib/use-shallow-store";
import { pushToast } from "../../state/appStores";
import type { LaserTiming, LaserVertex } from "../../types";
import { trace } from "./paths";
import {
  crossfade,
  type Drawing,
  type Generator,
  generateDrawing,
  generators,
  maxVertices,
  prepareMorph,
  vertexCount,
} from "./vector-geometry";
import { fileLimit, readIlda, readSvg } from "./vector-import";

/** Convert packed segment RGB to the CSS and color input representation. */
function hex(value: number) {
  return `#${value.toString(16).padStart(6, "0")}`;
}

/** Collapse identical adjacent pen colors into one path without ever joining across blanking. */
function processedPaths(scan: LaserScanInspection) {
  const paths: { d: string; color: string }[] = [];
  const { samples, colors } = scan;
  let prev = -1;
  for (let i = 3; i < samples.length; i += 3) {
    if (samples[i - 1] || samples[i + 2]) {
      prev = -1;
      continue;
    }
    const rgb = colors
      ? colors[i - 3] * 65536 + colors[i - 2] * 256 + colors[i - 1]
      : 0xffffff;
    if (prev !== rgb)
      paths.push({
        d: `M${samples[i - 3]} ${-samples[i - 2]}`,
        color: hex(rgb),
      });
    paths[paths.length - 1].d += `L${samples[i]} ${-samples[i + 1]}`;
    prev = rgb;
  }
  return paths;
}

/** Keep local path edits separate from the shared library until the operator saves. */
export function VectorEditor(props: { active: boolean }) {
  const library = useShallowStore(laserLibrary);
  const [id, setId] = createSignal("");
  const [name, setName] = createSignal("Pentagon");
  const [shape, setShape] = createSignal<Generator>("Polygon");
  const [count, setCount] = createSignal(5);
  const [rgb, setRgb] = createSignal(0xffffff);
  const [drawing, setDrawing] = createSignal<Drawing>(
    generateDrawing("Polygon", 5, 0xffffff),
  );
  const [stroke, setStroke] = createSignal(0);
  const [timing, setTiming] = createSignal<LaserTiming>(defaults);
  const [processed, setProcessed] = createSignal(false);
  const [pending, setPending] = createSignal(false);
  const [history, setHistory] = createSignal<Drawing[]>([]);
  const [target, setTarget] = createSignal("");
  const [morph, setMorph] = createSignal(false);
  const [frame, setFrame] = createSignal(0);
  const [playing, setPlaying] = createSignal(false);
  let drag: { pointer: number; index: number; initial: Drawing } | undefined;
  let file!: HTMLInputElement;

  /** Only vector assets can be edited and interpolated by control point. */
  const pool = createMemo(() =>
    library().patterns.filter((p) => p.shape === "vector"),
  );
  /** Preserve the saved fixture-independent scale and orientation on edit. */
  const original = createMemo(() => pool().find((p) => p.id === id()));
  /** Draft shape can include an empty stroke while drawing. */
  const active = () => drawing()[stroke()] ?? [];
  /** Reflect the selected stroke across imports, undo and library changes. */
  const strokeColor = () => active()[0]?.rgb ?? rgb();
  /** Return an editable candidate without mutating a saved projector's geometry. */
  const draft = createMemo<LaserPattern>(() => ({
    id: id(),
    name: name().trim(),
    shape: "vector",
    strokes: drawing(),
    timing: timing(),
    scale: original()?.scale ?? 100,
    rotation: original()?.rotation ?? 0,
  }));
  /** Calculate scanner cost in the same profile as virtual playback. */
  const scan = createMemo(() =>
    props.active && drawing().length && drawing().every((s) => s.length >= 2)
      ? inspectVector(drawing(), 30000, 30, timing())
      : null,
  );
  /** Prevent a shared edit from pushing a multi-layer projector beyond its budget. */
  const conflict = createMemo(() => {
    if (!scan() || !id()) return false;
    if (!original()) return true;
    const proposal = {
      ...library(),
      patterns: library().patterns.map((p) => (p.id === id() ? draft() : p)),
    };
    return proposal.projectors.some((projector) => {
      if (!projector.layers.some((layer) => layer.pattern_id === id()))
        return false;
      const updated = inspectLaserLayers(proposal, projector.layers, 0);
      return !updated || updated.required > updated.budget;
    });
  });
  /** A preview is discrete at 30 Hz. Check every displayed frame including overlap travel before playing. */
  const transition = createMemo(() => {
    const b = pool().find((p) => p.id === target())?.strokes;
    if (!b || !scan() || !props.active) return null;
    const a = drawing();
    const blend = morph()
      ? prepareMorph(a, b)
      : (t: number) => crossfade(a, b, t);
    if (!blend) return null;
    const frames: LaserScanInspection[] = [];
    for (let i = 0; i <= 30; i++) {
      const result = inspectVector(blend(i / 30), 30000, 30, timing());
      if (!result?.samples.length || result.required > result.budget)
        return null;
      frames.push(result);
    }
    return frames;
  });
  /** Stop preview on hidden tabs or invalid geometry. */
  createEffect(
    () => playing() && props.active && !!transition(),
    (running) => {
      if (!running) {
        setPlaying(false);
        return;
      }
      const timer = setInterval(
        () => setFrame((index) => (index + 1) % 31),
        1000 / 30,
      );
      return () => clearInterval(timer);
    },
  );
  /** A transition is transient, independent of the stored vector. */
  const preview = createMemo(() => transition()?.[frame()] ?? scan());
  /** Cache expensive path runs while toggling between the two views. */
  const paths = createMemo(() => {
    const current = preview();
    return current?.samples.length
      ? { lit: processedPaths(current), travel: trace(current.samples).travel }
      : null;
  });
  /** Keep a bounded history of complete drawing gestures. */
  function remember(previous: Drawing) {
    setHistory((stack) => [...stack.slice(-39), previous]);
  }
  /** Switch back to source geometry when making a drawing edit. */
  function replace(next: Drawing, index = 0) {
    remember(drawing());
    setTarget("");
    setFrame(0);
    setProcessed(false);
    setDrawing(next);
    setStroke(index);
  }
  /** Edit just one stroke; moving points never reorders the scan. */
  function update(line: LaserVertex[]) {
    replace(
      drawing().map((s, i) => (i === stroke() ? line : s)),
      stroke(),
    );
  }
  /** Reset all local history when switching saved assets. */
  function load(selected?: LaserPattern) {
    replace(selected?.strokes ?? [[]]);
    setHistory([]);
    setId(selected?.id ?? "");
    setName(selected?.name ?? "");
    setTiming(selected?.timing ?? defaults);
  }
  /** Convert pointer coordinates through the viewBox and letterboxing, with Y up. */
  function point(event: PointerEvent, svg: SVGSVGElement) {
    const matrix = svg.getScreenCTM();
    if (!matrix) return null;
    const p = new DOMPoint(event.clientX, event.clientY).matrixTransform(
      matrix.inverse(),
    );
    return {
      x: Math.min(1, Math.max(-1, p.x)),
      y: Math.min(1, Math.max(-1, -p.y)),
    };
  }
  /** Capture a vertex for dragging, or append a point on empty canvas. */
  function start(event: PointerEvent & { currentTarget: SVGSVGElement }) {
    if (processed() || target() || pending() || event.button !== 0 || drag)
      return;
    const svg = event.currentTarget;
    const p = point(event, svg);
    if (!p) return;
    const handle = (event.target as SVGElement).dataset.vertex;
    if (handle === undefined) {
      if (vertexCount(drawing()) >= maxVertices) return;
      const line = active();
      update([...line, { ...p, rgb: line[line.length - 1]?.rgb ?? rgb() }]);
      return;
    }
    svg.setPointerCapture(event.pointerId);
    drag = {
      pointer: event.pointerId,
      index: Number(handle),
      initial: drawing(),
    };
  }
  /** Keep both coincident endpoints attached when dragging a closed stroke. */
  function move(event: PointerEvent & { currentTarget: SVGSVGElement }) {
    if (!drag || drag.pointer !== event.pointerId) return;
    const p = point(event, event.currentTarget);
    if (!p) return;
    const line = active();
    const last = line.length - 1;
    const index = drag.index;
    const linked =
      (index === 0 || index === last) &&
      line[0].x === line[last].x &&
      line[0].y === line[last].y;
    const next = line.map((v, i) =>
      i === index || (linked && (i === 0 || i === last)) ? { ...v, ...p } : v,
    );
    setDrawing(drawing().map((s, i) => (i === stroke() ? next : s)));
  }
  /** Record a completed drag as one undo step. */
  function finish(event: PointerEvent) {
    if (drag && event.pointerId === drag.pointer) {
      if (drag.initial !== drawing()) remember(drag.initial);
      drag = undefined;
    }
  }
  /** Replace a local draft on successful import only. Never modify an existing asset implicitly. */
  async function importFile() {
    const chosen = file.files?.[0];
    file.value = "";
    if (!chosen) return;
    setPending(true);
    try {
      if (chosen.size > fileLimit)
        throw new Error("Choose a file up to 128 KiB.");
      const data = /\.svg$/i.test(chosen.name)
        ? await readSvg(await chosen.text())
        : readIlda(await chosen.arrayBuffer());
      load();
      setDrawing(data);
      setName(chosen.name.replace(/\.[^.]+$/, "").slice(0, 80));
    } catch (error) {
      pushToast(
        "error",
        error instanceof Error ? error.message : "Could not import outline.",
      );
    } finally {
      setPending(false);
    }
  }
  /** Generate a stable identifier only when storing a new pattern. */
  async function save() {
    const candidate = { ...draft(), id: id() || uuidv4().replace(/-/g, "") };
    setPending(true);
    try {
      if (await savePattern(candidate)) {
        setId(candidate.id);
        pushToast("success", "Vector saved. Assign it in Patterns & layers.");
      }
    } finally {
      setPending(false);
    }
  }

  return (
    <div class="nf-laser-workspace" hidden={!props.active}>
      <fieldset
        class="flex min-h-0 flex-col gap-3 overflow-auto border-r border-neutral-700 p-4 text-xs"
        disabled={pending()}
      >
        <h3 class="text-sm font-semibold">Vector patterns</h3>
        <label class="grid gap-1">
          Saved vector
          <NativeSelect
            value={id()}
            onChange={(e) =>
              load(pool().find((p) => p.id === e.currentTarget.value))
            }
          >
            <option value="">New vector</option>
            <For each={pool()}>
              {(p) => <option value={p.id}>{p.name}</option>}
            </For>
          </NativeSelect>
        </label>
        <label class="grid gap-1">
          Vector name
          <Input
            value={name()}
            maxLength={80}
            onInput={(e) => setName(e.currentTarget.value)}
          />
        </label>
        <Button
          variant="primary"
          disabled={
            !name().trim() ||
            !scan()?.samples.length ||
            conflict() ||
            !!target()
          }
          onClick={save}
        >
          Save vector
        </Button>
        <Show when={conflict()}>
          <p class="text-amber-300">
            Check assigned layer budgets or reload this vector before saving.
          </p>
        </Show>
        <Button onClick={() => load()}>New drawing</Button>
        <h3 class="mt-2 border-t border-neutral-700 pt-3 text-sm font-semibold">
          Generator
        </h3>
        <NativeSelect
          aria-label="Generator"
          value={shape()}
          onChange={(e) => setShape(e.currentTarget.value as Generator)}
        >
          <For each={generators}>{(s) => <option>{s}</option>}</For>
        </NativeSelect>
        <label class="grid gap-1">
          Divisions
          <Input
            type="number"
            min="3"
            max="12"
            value={count()}
            onInput={(e) => setCount(e.currentTarget.valueAsNumber)}
          />
        </label>
        <Button
          disabled={!Number.isInteger(count()) || count() < 3 || count() > 12}
          onClick={() =>
            replace(generateDrawing(shape(), count(), strokeColor()))
          }
        >
          Generate
        </Button>
        <h3 class="mt-2 border-t border-neutral-700 pt-3 text-sm font-semibold">
          Import drawing
        </h3>
        <input
          ref={file}
          type="file"
          accept=".svg,.ild,.ilda"
          hidden
          onChange={importFile}
        />
        <Button onClick={() => file.click()}>Open SVG or ILDA</Button>
        <p class="text-neutral-400">
          Simple SVG outlines or one true-color 2D ILDA frame (format 5).
          Imports open as new drawings. Blanked travel is regenerated.
        </p>
      </fieldset>
      <div class="flex min-h-0 flex-col gap-3 overflow-auto p-4 text-xs">
        <div class="flex flex-wrap items-center gap-2">
          <h3 class="mr-auto text-sm font-semibold">
            {target()
              ? "Transition preview"
              : processed()
                ? "Processed scan"
                : "Drawing"}
          </h3>
          <Button
            size="compact"
            disabled={!history().length || pending()}
            onClick={() => {
              const last = history()[history().length - 1];
              if (!last) return;
              setDrawing(last);
              setStroke(Math.min(stroke(), last.length - 1));
              setHistory((h) => h.slice(0, -1));
              setTarget("");
              setProcessed(false);
            }}
          >
            Undo edit
          </Button>
          <Button
            size="compact"
            disabled={!!target() || (!processed() && !paths())}
            onClick={() => setProcessed(!processed())}
          >
            {processed() ? "Edit paths" : "View scan"}
          </Button>
        </div>
        <svg
          viewBox="-1.12 -1.12 2.24 2.24"
          role="img"
          aria-label="Vector drawing"
          class="min-h-48 w-full flex-1 touch-none rounded-md bg-[#081116]"
          fill="none"
          onPointerDown={start}
          onPointerMove={move}
          onLostPointerCapture={finish}
        >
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
          <Show
            when={processed() || target()}
            fallback={
              <Index each={drawing()}>
                {(line, i) => (
                  <g opacity={i === stroke() ? 1 : 0.6}>
                    <Index each={line()}>
                      {(v, j) => (
                        <Show when={j > 0}>
                          <line
                            stroke={hex(line()[j - 1]?.rgb ?? 0xffffff)}
                            stroke-width="0.009"
                            x1={line()[j - 1]?.x}
                            y1={-line()[j - 1]?.y}
                            x2={v().x}
                            y2={-v().y}
                          />
                        </Show>
                      )}
                    </Index>
                    <Show when={i === stroke()}>
                      <Index each={line()}>
                        {(v, j) => (
                          <circle
                            data-vertex={j}
                            cx={v().x}
                            cy={-v().y}
                            r="0.018"
                            fill={j === 0 ? "#fbbf24" : "#55e3ca"}
                            stroke="#081116"
                            stroke-width="0.005"
                            class="cursor-move"
                          />
                        )}
                      </Index>
                    </Show>
                  </g>
                )}
              </Index>
            }
          >
            <path
              d={paths()?.travel}
              stroke="#fbbf24"
              stroke-dasharray=".025 .018"
              stroke-width=".005"
            />
            <For each={paths()?.lit}>
              {(path) => (
                <path d={path.d} stroke={path.color} stroke-width=".009" />
              )}
            </For>
          </Show>
        </svg>
        <p class="text-neutral-400">
          {target()
            ? "Preview only · 30 frames/s · untransformed paths with draft timing"
            : processed()
              ? "Dashed lines show blanked travel."
              : "Click to add a vertex. Drag handles to move. Start a new stroke for a blanked jump."}
        </p>
        <fieldset
          class="flex flex-wrap items-center gap-2"
          disabled={pending() || !!target()}
        >
          <NativeSelect
            aria-label="Stroke"
            class="max-w-40"
            value={String(stroke())}
            onChange={(e) => {
              setProcessed(false);
              setStroke(Number(e.currentTarget.value));
            }}
          >
            <Index each={drawing()}>
              {(line, i) => (
                <option value={i}>
                  Stroke {i + 1} · {line().length} pts
                </option>
              )}
            </Index>
          </NativeSelect>
          <Button
            size="compact"
            disabled={
              active().length < 2 || vertexCount(drawing()) > maxVertices - 2
            }
            onClick={() => replace([...drawing(), []], drawing().length)}
          >
            New stroke
          </Button>
          <Button
            size="compact"
            disabled={active().length < 2}
            onClick={() =>
              update(
                [...active()]
                  .reverse()
                  .map((p, i, a) => ({ ...p, rgb: a[i + 1]?.rgb ?? p.rgb })),
              )
            }
          >
            Reverse stroke
          </Button>
          <Button
            size="compact"
            disabled={!active().length}
            onClick={() => update(active().slice(0, -1))}
          >
            Remove last point
          </Button>
          <Button
            size="compact"
            disabled={drawing().length === 1 && !active().length}
            onClick={() =>
              replace(
                drawing().length === 1
                  ? [[]]
                  : drawing().filter((_, i) => i !== stroke()),
              )
            }
          >
            Delete stroke
          </Button>
          <label class="flex items-center gap-2">
            Stroke color
            <input
              type="color"
              value={hex(strokeColor())}
              onChange={(e) => {
                setRgb(Number.parseInt(e.currentTarget.value.slice(1), 16));
                if (active().length)
                  update(active().map((p) => ({ ...p, rgb: rgb() })));
              }}
            />
          </label>
        </fieldset>
      </div>
      <fieldset
        class="flex min-h-0 flex-col gap-3 overflow-auto border-l border-neutral-700 p-4 text-xs"
        disabled={pending()}
      >
        <h3 class="text-sm font-semibold">Virtual scan</h3>
        <p class="text-neutral-400">30,000 points/s · 30 Hz</p>
        <dl class="nf-laser-metrics">
          <dt>Vertices</dt>
          <dd>
            {vertexCount(drawing())} / {maxVertices}
          </dd>
          <Show when={preview()}>
            {(item) => (
              <>
                <dt>Cycle points</dt>
                <dd>
                  {item().required} / {item().budget}
                </dd>
                <dt>Blanked</dt>
                <dd>{item().blanked}</dd>
                <dt>Timing points</dt>
                <dd>{item().compensation ?? 0}</dd>
                <dt>Max dwell</dt>
                <dd>{item().maxDwell} pts</dd>
                <dt>Refresh</dt>
                <dd>{item().refreshHz.toFixed(1)} Hz</dd>
              </>
            )}
          </Show>
        </dl>
        <Show when={!scan()?.samples.length}>
          <p class="text-amber-300">
            {scan()
              ? "Over budget. Shorten the path or reduce blanking."
              : "Use at least two distinct points per stroke. Avoid stationary runs."}
          </p>
        </Show>
        <h3 class="mt-2 border-t border-neutral-700 pt-3 text-sm font-semibold">
          Timing per stroke
        </h3>
        <For each={["blankBefore", "blankAfter"] as const}>
          {(key) => (
            <label class="grid gap-1">
              {key === "blankBefore" ? "Blank before" : "Blank after"}
              <Input
                type="number"
                min="0"
                max="32"
                value={timing()[key]}
                onChange={(e) => {
                  const v = e.currentTarget.valueAsNumber;
                  if (Number.isInteger(v) && v >= 0 && v <= 32)
                    setTiming({ ...timing(), [key]: v });
                  else e.currentTarget.value = String(timing()[key]);
                }}
              />
            </label>
          )}
        </For>
        <label class="flex gap-2">
          <Checkbox
            checked={timing().cornerDwell}
            onChange={(e) =>
              setTiming({ ...timing(), cornerDwell: e.currentTarget.checked })
            }
          />
          Corner dwell
        </label>
        <h3 class="mt-2 border-t border-neutral-700 pt-3 text-sm font-semibold">
          Transition preview
        </h3>
        <NativeSelect
          aria-label="Transition target"
          value={target()}
          onChange={(e) => {
            setFrame(0);
            setPlaying(false);
            setTarget(e.currentTarget.value);
            setProcessed(false);
          }}
        >
          <option value="">No transition</option>
          <For each={pool()}>
            {(p) => <option value={p.id}>{p.name}</option>}
          </For>
        </NativeSelect>
        <Show when={target()}>
          <NativeSelect
            aria-label="Transition type"
            value={morph() ? "Morph" : "Crossfade"}
            onChange={(e) => {
              setMorph(e.currentTarget.value === "Morph");
              setFrame(0);
              setPlaying(false);
            }}
          >
            <option>Crossfade</option>
            <option>Morph</option>
          </NativeSelect>
          <Show
            when={transition()}
            fallback={
              <p class="text-amber-300">
                Transition rejected. Check cycle budget and stroke direction.
                Morph requires matching stroke order, closure and one color per
                stroke.
              </p>
            }
          >
            <input
              aria-label="Transition frame"
              type="range"
              min="0"
              max="30"
              value={frame()}
              onInput={(e) => {
                setPlaying(false);
                setFrame(e.currentTarget.valueAsNumber);
              }}
            />
            <Button onClick={() => setPlaying(!playing())}>
              {playing() ? "Pause transition" : "Preview transition"}
            </Button>
          </Show>
        </Show>
      </fieldset>
    </div>
  );
}
