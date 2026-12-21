// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { createMemo, createSignal, For, Show } from "solid-js";
import { Checkbox } from "../../components/ui/form-controls";
import { Table, TableScroll } from "../../components/ui/table";
import { Button } from "../../components/ui/visual-language/button";
import { createEffect } from "../../lib/solid-compat";
import { type Category, edit, type Review } from "./model";

/** A category editor with independent visibility filters and permanent membership edits. */
export function Selection(props: {
  category: Category;
  review: Review;
  selected: string[] | null;
  change: (ids: string[] | null) => void;
}) {
  const [query, setQuery] = createSignal("");
  const [collapsed, setCollapsed] = createSignal(false);
  const [excluded, setExcluded] = createSignal(false);
  const [filter, setFilter] = createSignal<string[]>();
  /** Current rows in ID order. */
  const rows = () => props.review[props.category];
  /** Identify the current subset without storing any group state. */
  const members = createMemo(
    () => new Set(props.selected ?? rows().map((r) => r.uid)),
  );
  /** Derive quick filters from the inventory, including overlapping memberships. */
  const sections = createMemo(() => {
    const categories = new Map<string, string[]>();
    const universes = new Map<string, string[]>();
    for (const row of rows()) {
      const ids = categories.get(row.category) ?? [];
      ids.push(row.uid);
      categories.set(row.category, ids);
      for (const u of new Set(row.patch.map((a) => a.split(".")[0]))) {
        const list = universes.get(u) ?? [];
        list.push(row.uid);
        universes.set(u, list);
      }
    }
    const known = new Set(rows().map((r) => r.uid));
    return [
      {
        title: "Groups",
        items:
          props.category === "fixtures"
            ? props.review.groups
                .map((g) => ({
                  name: g.name,
                  members: g.members.filter((id) => known.has(id)),
                }))
                .filter((g) => g.members.length)
            : [],
      },
      {
        title: props.category === "fixtures" ? "Fixture types" : "Categories",
        items: Array.from(categories, ([name, members]) => ({ name, members })),
      },
      {
        title: "Universes",
        items: Array.from(universes, ([name, members]) => ({ name, members })),
      },
    ].filter((s) => s.items.length);
  });
  /** Filtering never changes which objects are included. */
  const visible = createMemo(() => {
    const subset = filter() && new Set(filter());
    const needle = query().toLowerCase().trim();
    return rows().filter(
      (r) =>
        (!subset || subset.has(r.uid)) &&
        (!excluded() || !members().has(r.uid)) &&
        [r.id, r.name, r.category, ...r.patch]
          .join(" ")
          .toLowerCase()
          .includes(needle),
    );
  });
  /** Apply one edit to the given IDs, leaving hidden rows untouched. */
  function apply(ids: string[], state: boolean) {
    props.change(edit(rows(), props.selected, ids, state));
  }
  /** Show derived membership and include all members on a mixed click. */
  function Bulk(p: { ids: string[]; label: string }) {
    let input: HTMLInputElement | undefined;
    /** Count only the members of this action. */
    const count = createMemo(
      () => p.ids.filter((id) => members().has(id)).length,
    );
    /** The mixed state lives on the input property, outside its HTML attributes. */
    createEffect(
      () => count() > 0 && count() < p.ids.length,
      (mixed) => {
        if (input) input.indeterminate = mixed;
      },
    );
    return (
      <Checkbox
        aria-label={p.label}
        checked={!!p.ids.length && count() === p.ids.length}
        disabled={!p.ids.length}
        ref={input}
        onChange={() => apply(p.ids, count() !== p.ids.length)}
      />
    );
  }
  let anchor: string | undefined;
  return (
    <div class="flex min-h-0 flex-1 flex-col gap-3">
      <div class="flex flex-wrap items-center gap-3">
        <Button onClick={() => setCollapsed(!collapsed())}>
          {collapsed() ? "Show filters" : "Hide filters"}
        </Button>
        <input
          class="min-w-32 flex-1 rounded border border-neutral-700 bg-neutral-900 px-3 py-1.5"
          type="search"
          placeholder="Search by name, ID, type or patch"
          value={query()}
          onInput={(e) => setQuery(e.currentTarget.value)}
        />
        <label class="flex items-center gap-2">
          <Checkbox
            checked={excluded()}
            onChange={(e) => setExcluded(e.currentTarget.checked)}
          />
          Excluded only
        </label>
        <Button
          onClick={() => {
            setFilter(undefined);
            setExcluded(false);
            setQuery("");
          }}
        >
          Clear filters
        </Button>
      </div>
      <div class="flex min-h-0 flex-1 gap-4">
        <Show when={!collapsed()}>
          <aside class="w-52 shrink-0 space-y-4 overflow-auto border-r border-neutral-700 pr-3">
            <div class="flex items-center gap-2">
              <Bulk label="Include all" ids={rows().map((r) => r.uid)} />
              <button type="button" onClick={() => setFilter(undefined)}>
                All {props.category}
              </button>
            </div>
            <For each={sections()}>
              {(s) => (
                <section>
                  <h4 class="mb-2 text-xs font-semibold uppercase tracking-wider text-neutral-400">
                    {s.title}
                  </h4>
                  <For each={s.items}>
                    {(item) => (
                      <div class="flex items-center gap-2 py-1">
                        <Bulk
                          ids={item.members}
                          label={`Include ${item.name}`}
                        />
                        <button
                          type="button"
                          class="truncate text-left hover:underline"
                          classList={{
                            "text-blue-400": filter() === item.members,
                          }}
                          title={item.name}
                          onClick={() =>
                            setFilter(
                              filter() === item.members
                                ? undefined
                                : item.members,
                            )
                          }
                        >
                          {item.name}
                        </button>
                        <span class="ml-auto text-xs text-neutral-400">
                          {item.members.length}
                        </span>
                      </div>
                    )}
                  </For>
                </section>
              )}
            </For>
          </aside>
        </Show>
        <TableScroll aria-label="Matching items" class="min-w-0 flex-1">
          <Table aria-label={props.category}>
            <thead>
              <tr>
                <th>
                  <Bulk
                    ids={visible().map((r) => r.uid)}
                    label="Include matching"
                  />
                </th>
                <th>ID</th>
                <th>Name</th>
                <th>Type</th>
                <Show when={props.category === "fixtures"}>
                  <th>Patch</th>
                </Show>
              </tr>
            </thead>
            <tbody>
              <For each={visible()}>
                {(row, index) => (
                  <tr>
                    <td>
                      <Checkbox
                        aria-label={`Include ${row.id}`}
                        checked={members().has(row.uid)}
                        onClick={(event) => {
                          const start = event.shiftKey
                            ? visible().findIndex((r) => r.uid === anchor)
                            : -1;
                          const end = index();
                          const range =
                            start < 0
                              ? [row]
                              : visible().slice(
                                  Math.min(start, end),
                                  Math.max(start, end) + 1,
                                );
                          anchor = row.uid;
                          apply(
                            range.map((r) => r.uid),
                            event.currentTarget.checked,
                          );
                        }}
                      />
                    </td>
                    <td>{row.id}</td>
                    <td>{row.name || "—"}</td>
                    <td>{row.category}</td>
                    <Show when={props.category === "fixtures"}>
                      <td>{row.patch.join(", ") || "—"}</td>
                    </Show>
                  </tr>
                )}
              </For>
            </tbody>
          </Table>
          <Show when={!visible().length}>
            <p class="p-4 text-neutral-400">No matching items</p>
          </Show>
        </TableScroll>
      </div>
      <div class="flex items-center gap-3 text-neutral-400">
        <span class="mr-auto">
          {members().size} of {rows().length} selected
        </span>
        <Button
          onClick={() =>
            apply(
              visible().map((r) => r.uid),
              true,
            )
          }
        >
          Include matching
        </Button>
        <Button
          onClick={() =>
            apply(
              visible().map((r) => r.uid),
              false,
            )
          }
        >
          Exclude matching
        </Button>
      </div>
    </div>
  );
}
