// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createMemo, createSignal, For, type JSX, Show } from "solid-js";
import { Input, NativeSelect } from "../../components/ui/form-controls";
import { Button } from "../../components/ui/visual-language/button";
import {
  commandFailureMessage,
  commandSucceeded,
} from "../../lib/command-result";
import { commandClient } from "../../lib/engine-commands";
import { laserLibrary } from "../../lib/laser-library";
import { useShallowStore } from "../../lib/use-shallow-store";
import { pushToast } from "../../state/appStores";
import type { LayerValue, ProgrammerCommand } from "../../types";
import { PatternPath } from "./library-editor";

const numericControls = [
  { key: "phase", type: "Phase", unit: "°", min: 0, max: 359 },
  { key: "speed", type: "Speed", unit: "rpm", min: -60, max: 60 },
  { key: "intensity", type: "Intensity", unit: "%", min: 0, max: 100 },
] as const;

/** Send individual programmer assertions without changing the pattern library or saved stack. */
export function LivePool(props: { fixtureUid?: string; picker: JSX.Element }) {
  const library = useShallowStore(laserLibrary);
  const [pending, setPending] = createSignal(false);
  const [target, setTarget] = createSignal<{ uid: string; layerId: string }>();
  const [receipt, setReceipt] = createSignal("");
  /** Show only committed layers. Unsaved edits cannot be addressed by cues. */
  const layers = createMemo(
    () =>
      library().projectors.find((p) => p.fixture_uid === props.fixtureUid)
        ?.layers ?? [],
  );
  /** Resolve by identity on every revision so reordering cannot silently redirect a launch. */
  const selected = createMemo(() => {
    const current = target();
    return current && current.uid === props.fixtureUid
      ? layers().find((layer) => layer.id === current.layerId)
      : undefined;
  });
  /** Submit the edit and its selector as one undoable programmer transaction. */
  async function send(value: LayerValue, label: string) {
    const layer = selected();
    const uid = props.fixtureUid;
    if (!uid || !layer || pending()) return false;
    setPending(true);
    setReceipt("");
    try {
      const result = await commandClient.invoke<ProgrammerCommand>(
        "ProgrammerCommand",
        {
          type: "ProgramLayers",
          data: {
            assertions: [{ fixture_uid: uid, layer_id: layer.id, value }],
          },
        },
      );
      if (!commandSucceeded(result)) {
        pushToast("error", commandFailureMessage(result));
        return false;
      }
      if (uid === props.fixtureUid && layer.id === selected()?.id)
        setReceipt(`Sent ${label} to the programmer.`);
      return true;
    } catch {
      pushToast("error", "Could not reach the programmer.");
      return false;
    } finally {
      setPending(false);
    }
  }

  return (
    <fieldset
      class="grid min-h-0 flex-1 grid-cols-[minmax(250px,310px)_minmax(280px,1fr)] overflow-auto bg-[#191b1d]"
      disabled={pending()}
    >
      <section class="flex flex-col gap-4 border-r border-neutral-700 p-4">
        <h3 class="font-semibold">Programmer</h3>
        {props.picker}
        <label class="grid gap-1">
          Layer target
          <NativeSelect
            value={selected()?.id ?? ""}
            disabled={!layers().length}
            onChange={(event) => {
              setReceipt("");
              const uid = props.fixtureUid;
              setTarget(
                uid ? { uid, layerId: event.currentTarget.value } : undefined,
              );
            }}
          >
            <option value="">Choose a saved layer</option>
            <For each={layers()}>
              {(layer, i) => (
                <option value={layer.id}>
                  {i() + 1} ·{" "}
                  {
                    library().patterns.find((p) => p.id === layer.pattern_id)
                      ?.name
                  }
                </option>
              )}
            </For>
          </NativeSelect>
        </label>
        <Show when={props.fixtureUid && !layers().length}>
          <p class="text-xs text-neutral-400">
            In Patterns &amp; layers, add a pattern to this projector and apply
            its layers first.
          </p>
        </Show>
        <Show when={selected()} keyed>
          {(layer) => (
            <>
              <h3 class="border-t border-neutral-700 pt-4 font-semibold">
                Layer overrides
              </h3>
              <For each={numericControls}>
                {(control) => (
                  <form
                    class="flex items-end gap-2"
                    onSubmit={async (event) => {
                      event.preventDefault();
                      const form = event.currentTarget;
                      const value = Number(new FormData(form).get("value"));
                      if (
                        await send(
                          { type: control.type, data: value },
                          `${control.key} ${value}${control.unit}`,
                        )
                      )
                        form.reset();
                    }}
                  >
                    <label class="grid min-w-0 flex-1 gap-1 text-xs">
                      {control.type} ({control.unit})
                      <Input
                        type="number"
                        name="value"
                        min={control.min}
                        max={control.max}
                        step="any"
                        required
                        placeholder={`Default ${layer[control.key]}`}
                      />
                    </label>
                    <Button type="submit" aria-label={`Set ${control.key}`}>
                      Set
                    </Button>
                  </form>
                )}
              </For>
              <p class="text-xs text-neutral-400">
                Store a cue to keep your overrides. Clear values releases the
                programmer.
              </p>
              <p class="text-xs text-teal-300" role="status">
                {receipt()}
              </p>
            </>
          )}
        </Show>
      </section>
      <section class="min-w-0 p-4">
        <h3 class="font-semibold">Live patterns</h3>
        <p class="mb-4 mt-1 text-xs text-neutral-400">
          Select a layer, then press a pattern to trigger it immediately.
          Projector intensity stays unchanged.
        </p>
        <div class="grid grid-cols-[repeat(auto-fill,minmax(150px,1fr))] gap-3">
          <For
            each={library().patterns}
            fallback={
              <p class="col-span-full text-neutral-400">
                Save a pattern in Patterns &amp; layers to add it here.
              </p>
            }
          >
            {(pattern) => (
              <button
                type="button"
                class="nf-laser-pattern min-w-0 disabled:opacity-50"
                disabled={!selected()}
                aria-label={`Trigger ${pattern.name}`}
                onClick={() =>
                  send({ type: "Pattern", data: pattern.id }, pattern.name)
                }
              >
                <svg
                  viewBox="-1.5 -1.5 3 3"
                  class="h-24 w-full"
                  aria-hidden="true"
                >
                  <PatternPath pattern={pattern} thumbnail />
                </svg>
                <span class="block truncate">{pattern.name}</span>
              </button>
            )}
          </For>
        </div>
      </section>
    </fieldset>
  );
}
