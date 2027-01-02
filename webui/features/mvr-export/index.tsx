// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { CloudArrowDownIcon } from "@squidlab/phosphor-solid/cloud-arrow-down";
import {
  createMemo,
  createSignal,
  createUniqueId,
  For,
  onCleanup,
  onMount,
  Show,
} from "solid-js";
import { useUiAction } from "../../components/providers/command-registry";
import {
  Dialog,
  DialogBody,
  DialogCancelButton,
  DialogFooter,
} from "../../components/ui/dialog";
import { Checkbox, NativeSelect } from "../../components/ui/form-controls";
import { SegmentedTabs } from "../../components/ui/segmented-tabs";
import { Table } from "../../components/ui/table";
import { Button } from "../../components/ui/visual-language/button";
import { apiUrl, decodeApiProblem } from "../../lib/api";
import { hasDiskStorage } from "../../lib/disk-storage";
import { currentShowfileName } from "../../lib/showfile-loading";
import { isTauriRuntime } from "../../lib/tauri";
import { useStore } from "../../lib/use-nanostore";
import { runtimeCapabilities } from "../../state/appStores";
import {
  type Category,
  defaults,
  plan,
  type Review,
  restore,
  type Settings,
} from "./model";
import { Selection } from "./selection";

const [open, setOpen] = createSignal(false);
const title = "Export Rig to MVR";

/** Both the app menu and command palette create a fresh review. */
export function openRigExport() {
  setOpen(true);
}

/** Make export available wherever the connected engine supports file storage. */
export function RigExport() {
  const capabilities = useStore(runtimeCapabilities);
  return (
    <Show when={hasDiskStorage(capabilities())}>
      <Action />
      <Show when={open()}>
        <ExportDialog />
      </Show>
    </Show>
  );
}

/** Register the action for the lifetime of this disk-backed connection. */
function Action() {
  /** Bind the command on mount so the command registry handles cleanup. */
  onMount(() =>
    useUiAction({
      id: "rig.export",
      name: title,
      description:
        "Save fixtures, patch and scenery for an external visualizer",
      icon: CloudArrowDownIcon,
      execute: openRigExport,
    }),
  );
  return null;
}

/** Save through a native picker or offer the response as a browser download. */
async function save(response: Response, show: string) {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<boolean>(
      "save_mvr",
      new Uint8Array(await response.arrayBuffer()),
    );
  }
  const url = URL.createObjectURL(await response.blob());
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = `${show || "Rig"}.mvr`;
  anchor.click();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
  return true;
}

/** Load an immutable engine snapshot and remember only completed exports on this device. */
function ExportDialog() {
  const [review, setReview] = createSignal<Review>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const controller = new AbortController();
  const endpoint = apiUrl("/mvr/export");
  const show = currentShowfileName.get() || "";
  const key = `nightfall.mvr-export.v1.${show}`;
  /** Cancel requests if the user dismisses the dialog. */
  onCleanup(() => controller.abort());
  /** Request the review only once per open. */
  onMount(async () => {
    try {
      const response = await fetch(`${endpoint}/preview`, {
        method: "POST",
        signal: controller.signal,
      });
      if (!response.ok)
        throw new Error(
          (await decodeApiProblem(response))?.detail ||
            "Could not read the current rig.",
        );
      setReview(await response.json());
    } catch (e) {
      setError(String(e));
    }
  });
  /** Submit explicit UIDs so the server can reproduce what the review showed. */
  async function submit(
    request: ReturnType<typeof plan>["request"],
    settings: Settings,
  ) {
    if (busy()) return;
    setBusy(true);
    setError("");
    try {
      const response = await fetch(endpoint, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(request),
        signal: controller.signal,
      });
      if (!response.ok)
        throw new Error(
          (await decodeApiProblem(response))?.detail || "Export failed",
        );
      if (!(await save(response, show))) return;
      try {
        localStorage.setItem(key, JSON.stringify(settings));
      } catch {
        /* Storage may be disabled. */
      }
      setOpen(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  /** Local preferences are optional in restricted browser sessions. */
  function saved() {
    try {
      return localStorage.getItem(key);
    } catch {
      return null;
    }
  }
  return (
    <Dialog
      kind="task"
      title={title}
      isOpen
      closeLabel="Close export dialog"
      class="max-w-5xl max-h-[90vh]"
      busy={busy()}
      onDismiss={() => {
        if (!busy()) setOpen(false);
      }}
    >
      <Show when={error()}>
        <p
          class="mx-5 rounded border border-red-800 p-3 text-sm text-red-200"
          role="alert"
        >
          {error()}
        </p>
      </Show>
      <Show
        when={review()}
        keyed
        fallback={<DialogBody>{!error() && "Reading rig…"}</DialogBody>}
      >
        {(data) => (
          <Contents
            data={data}
            initial={restore(saved(), data)}
            busy={busy()}
            submit={submit}
          />
        )}
      </Show>
    </Dialog>
  );
}

type Tab = Category | "overview" | "types" | "issues";

/** Keep every tab synchronized through one settings object and a derived download plan. */
function Contents(props: {
  data: Review;
  initial: Settings;
  busy: boolean;
  submit: (
    request: ReturnType<typeof plan>["request"],
    settings: Settings,
  ) => void;
}) {
  const [settings, setSettings] = createSignal(props.initial);
  const [tab, setTab] = createSignal<Tab>("overview");
  const id = createUniqueId();
  /** Recalculate counts, warnings and resources after each change. */
  const exportPlan = createMemo(() => plan(props.data, settings()));
  /** Show category selections even while temporarily disabled. */
  function count(key: Category) {
    return settings().selected[key]?.length ?? props.data[key].length;
  }
  /** Show only the active scope in the final export totals. */
  const totals = () => exportPlan().request;
  /** The tabs remain available even with an empty selection. */
  const tabs = (): { key: Tab; label: string }[] => [
    { key: "overview", label: "Overview" },
    { key: "fixtures", label: `Fixtures (${count("fixtures")})` },
    {
      key: "types",
      label: `Fixture types (${exportPlan().profiles.length})`,
    },
    { key: "scenery", label: `Scenery (${count("scenery")})` },
    { key: "issues", label: `Issues (${exportPlan().issues.length})` },
  ];
  return (
    <>
      <DialogBody class="flex h-[min(55vh,32rem)] min-h-0 flex-col gap-4 overflow-auto text-sm">
        <SegmentedTabs
          id={id}
          label="Export contents"
          density="compact"
          contentId={`${id}-content`}
          options={tabs()}
          value={tab()}
          onChange={setTab}
        />
        <div
          role="tabpanel"
          id={`${id}-content`}
          aria-labelledby={`${id}-${tab()}`}
          class="flex min-h-0 flex-1 flex-col gap-3"
        >
          <Show when={tab() === "overview"}>
            <div class="space-y-4 overflow-auto">
              <h3 class="text-xs font-semibold uppercase tracking-wider text-neutral-400">
                Export contents
              </h3>
              <For each={["fixtures", "scenery"] as const}>
                {(category) => (
                  <div class="flex items-center gap-3 border-b border-neutral-700 pb-3">
                    <label class="flex items-center gap-2 font-medium">
                      <Checkbox
                        checked={settings().enabled[category]}
                        onChange={(e) =>
                          setSettings({
                            ...settings(),
                            enabled: {
                              ...settings().enabled,
                              [category]: e.currentTarget.checked,
                            },
                          })
                        }
                      />
                      {category === "fixtures" ? "Fixtures" : "Scenery"}
                    </label>
                    <span class="ml-auto text-neutral-400">
                      {count(category)} of {props.data[category].length}{" "}
                      selected
                    </span>
                    <Button onClick={() => setTab(category)}>
                      Edit selection
                    </Button>
                  </div>
                )}
              </For>
              <label class="flex items-center gap-2">
                <Checkbox
                  checked={settings().patch}
                  disabled={!settings().enabled.fixtures}
                  onChange={(e) =>
                    setSettings({
                      ...settings(),
                      patch: e.currentTarget.checked,
                    })
                  }
                />
                Include DMX patch
              </label>
              <div class="flex flex-wrap items-center gap-3">
                <label class="flex items-center gap-3">
                  <span class="whitespace-nowrap">Missing definitions</span>
                  <NativeSelect
                    value={settings().generate ? "generate" : "omit"}
                    onChange={(e) =>
                      setSettings({
                        ...settings(),
                        generate: e.currentTarget.value === "generate",
                        overrides: {},
                      })
                    }
                  >
                    <option value="generate">
                      Generate GDTF when supported
                    </option>
                    <option value="omit">Omit for external matching</option>
                  </NativeSelect>
                </label>
                <Button class="ml-auto" onClick={() => setTab("types")}>
                  Review types
                </Button>
              </div>
              <Show when={exportPlan().issues.length}>
                <div class="rounded-lg border border-amber-700/50 bg-amber-950/20 p-3 text-amber-200">
                  <p>{exportPlan().issues[0]}</p>
                  <button
                    type="button"
                    class="mt-2 underline"
                    onClick={() => setTab("issues")}
                  >
                    View all issues ({exportPlan().issues.length})
                  </button>
                </div>
              </Show>
            </div>
          </Show>
          <For each={["fixtures", "scenery"] as const}>
            {(category) => (
              <Show when={tab() === category}>
                <Show when={!settings().enabled[category]}>
                  <p class="text-amber-200">
                    Disabled on Overview. Your selection will be preserved.
                  </p>
                </Show>
                <Selection
                  category={category}
                  review={props.data}
                  selected={settings().selected[category]}
                  change={(ids) =>
                    setSettings({
                      ...settings(),
                      selected: { ...settings().selected, [category]: ids },
                    })
                  }
                />
              </Show>
            )}
          </For>
          <Show when={tab() === "types"}>
            <div class="overflow-auto">
              <Table aria-label="Fixture definitions">
                <thead>
                  <tr>
                    <th>Fixture type</th>
                    <th>Quantity</th>
                    <th>Definition</th>
                  </tr>
                </thead>
                <tbody>
                  <For
                    each={exportPlan().profiles}
                    fallback={
                      <tr>
                        <td colspan="3">No fixtures included</td>
                      </tr>
                    }
                  >
                    {(p) => (
                      <tr>
                        <td>
                          {p.name}
                          <Show when={p.error}>
                            <div class="text-xs text-amber-200">{p.error}</div>
                          </Show>
                        </td>
                        <td>{p.count}</td>
                        <td>
                          <Show when={!p.original} fallback="Embed original">
                            <NativeSelect
                              aria-label={p.name}
                              disabled={!!p.error}
                              value={p.generate ? "generate" : "omit"}
                              onChange={(e) =>
                                setSettings({
                                  ...settings(),
                                  overrides: {
                                    ...settings().overrides,
                                    [p.key]:
                                      e.currentTarget.value === "generate",
                                  },
                                })
                              }
                            >
                              <option value="generate">Generate GDTF</option>
                              <option value="omit">Omit definition</option>
                            </NativeSelect>
                          </Show>
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </Table>
            </div>
          </Show>
          <Show when={tab() === "issues"}>
            <div class="overflow-auto">
              <For each={exportPlan().issues} fallback="No issues found.">
                {(issue) => (
                  <p class="border-b border-neutral-700 py-3 text-amber-200">
                    {issue}
                  </p>
                )}
              </For>
            </div>
          </Show>
        </div>
      </DialogBody>
      <DialogFooter>
        <Button
          onClick={() => {
            setSettings(defaults());
            setTab("overview");
          }}
        >
          Reset to defaults
        </Button>
        <span class="mr-auto text-sm text-neutral-400">
          {totals().fixtures.length}{" "}
          {totals().fixtures.length === 1 ? "fixture" : "fixtures"} ·{" "}
          {totals().scenery.length}{" "}
          {totals().scenery.length === 1 ? "scene object" : "scene objects"}
        </span>
        <DialogCancelButton />
        <Button
          variant="primary"
          disabled={
            props.busy || !(totals().fixtures.length + totals().scenery.length)
          }
          onClick={() => props.submit(totals(), settings())}
        >
          {props.busy ? "Exporting…" : "Export MVR"}
        </Button>
      </DialogFooter>
    </>
  );
}
