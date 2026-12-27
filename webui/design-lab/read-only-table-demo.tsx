// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import {
  CompactSelection,
  type GridCell,
  GridCellKind,
  type GridColumn,
  type GridSelection,
} from "@stewartadam/nightfall-data-grid/types";
import { createMemo, createSignal, For } from "solid-js";
import { NativeSelect } from "../components/ui/form-controls";
import PanelToolbar from "../components/ui/panel-toolbar";
import { Table, TableScroll } from "../components/ui/table";
import { ToggleSwitch } from "../components/ui/toggle-switch";
import DataGrid, {
  createKeyedDataGridCellProvider,
  type DataGridRichCellExtension,
  type DataGridSelectionMode,
} from "../components/widgets/nightfall-data-grid";
import { createEffect } from "../lib/solid-compat";
import { formatSMPTETime } from "../lib/time-format";
import { TimecodeRate } from "../types";

const sourceNames = [
  "Main show",
  "Backup clock",
  "Video playback",
  "House lights",
];
const states = ["Running", "Stopped", "Paused", "Waiting"];
const columns: GridColumn[] = [
  { id: "id", title: "ID", width: 64, sizing: "fixed" },
  { id: "name", title: "Source", width: 180, sizing: "fixed" },
  { id: "timecode", title: "Timecode", width: 140, sizing: "fixed" },
  { id: "rate", title: "Rate", width: 80, sizing: "fixed" },
  { id: "state", title: "Status", width: 120, sizing: "fixed" },
];
interface SourceRow {
  id: number;
  name: string;
  positionMs: number;
  state: string;
}

/** Seeds monitoring samples long enough to exercise scrolling and numeric sorting. */
function sampleSources(): SourceRow[] {
  return Array.from({ length: 24 }, (_, index) => ({
    id: index + 1,
    name: sourceNames[index] ?? `Timecode source ${index + 1}`,
    positionMs: index % 4 === 1 ? 0 : 725400 + index * 43100,
    state: states[index % states.length],
  }));
}

/** Supplies typed sortable values while preserving formatted monitoring text for copy. */
function sourceCell(row: SourceRow, column: GridColumn): GridCell {
  if (column.id === "state")
    return {
      kind: GridCellKind.Custom,
      data: { kind: "monitor-state", state: row.state },
      copyData: row.state,
    };
  if (column.id === "name")
    return {
      kind: GridCellKind.Text,
      data: row.name,
      allowOverlay: true,
      contentAlign: "left",
    };
  const value =
    column.id === "id" ? row.id : column.id === "rate" ? 30 : row.positionMs;
  const display =
    column.id === "id"
      ? String(row.id).padStart(2, "0")
      : column.id === "rate"
        ? "30 fps"
        : formatSMPTETime(row.positionMs, TimecodeRate.Fps30);
  return {
    kind: GridCellKind.Number,
    data: value,
    displayData: display,
    copyData: display,
    allowOverlay: true,
    contentAlign: "left",
  };
}

const statusExtension: DataGridRichCellExtension = {
  id: "monitor-state",
  matches: (cell) =>
    cell.kind === GridCellKind.Custom &&
    (cell.data as { kind?: string }).kind === "monitor-state",
  isEditable: () => false,
  measure: ({ measureText, cell }) => measureText(cell.copyData ?? "") + 20,
  render: ({ cell }) => (
    <span class="monitor-state" data-state={cell.copyData}>
      <i aria-hidden="true" />
      {cell.copyData}
    </span>
  ),
  renderEditor: () => null,
};

/** Number of sources in the static native snapshot, short enough to fit tall panels. */
const SNAPSHOT_ROW_COUNT = 12;

/**
 * Renders a static timecode snapshot with the native shared table, the way the
 * timecode and status displays do, so the lab also shows `TableScroll` with its
 * sticky header and two-axis scroll indicators.
 */
function MonitorTableSnapshot(props: {
  compact: boolean;
  columnGuides: boolean;
}) {
  const snapshot = sampleSources().slice(0, SNAPSHOT_ROW_COUNT);
  return (
    <TableScroll
      aria-label="Timecode table scroll area"
      class="lab-monitor-scroll"
    >
      <Table
        aria-label="Timecode table snapshot"
        class="lab-monitor-table"
        density={props.compact ? "compact" : "comfortable"}
        columnGuides={props.columnGuides}
      >
        <thead>
          <tr>
            <th scope="col">ID</th>
            <th scope="col">Source</th>
            <th scope="col">Timecode</th>
            <th scope="col">Rate</th>
            <th scope="col">State</th>
          </tr>
        </thead>
        <tbody>
          <For each={snapshot}>
            {(row) => (
              <tr>
                <td>{String(row.id).padStart(2, "0")}</td>
                <td>{row.name}</td>
                <td class="monitor-timecode">
                  {formatSMPTETime(row.positionMs, TimecodeRate.Fps30)}
                </td>
                <td>30 fps</td>
                <td>
                  <span class="monitor-state" data-state={row.state}>
                    <i aria-hidden="true" />
                    {row.state}
                  </span>
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </Table>
    </TableScroll>
  );
}

/** Demonstrates live read-only values using the production grid's sorting, resizing and selection. */
export function ReadOnlyTableDemo(props: {
  compact: boolean;
  columnGuides: boolean;
  active: boolean;
}) {
  const [sources, setSources] = createSignal(sampleSources());
  const [live, setLive] = createSignal(true);
  const [selectionMode, setSelectionMode] =
    createSignal<DataGridSelectionMode>("cell");
  const [selection, setSelection] = createSignal<GridSelection>({
    rows: CompactSelection.empty(),
    columns: CompactSelection.empty(),
  });
  /** Resolves the selected source through the grid's source-coordinate callback contract. */
  const selectedSource = createMemo(() => {
    const current = selection().current;
    return current ? sources()[current.cell[1]]?.name : undefined;
  });
  /** Advances only running sample clocks while the monitoring tab is visible. */
  createEffect(
    () => props.active && live(),
    (ticking) => {
      if (!ticking) return;
      const timer = window.setInterval(
        () =>
          setSources((rows) =>
            rows.map((row) =>
              row.state === "Running"
                ? { ...row, positionMs: row.positionMs + 1000 }
                : row,
            ),
          ),
        1000,
      );
      return () => window.clearInterval(timer);
    },
  );
  /** Exposes stable source IDs independently of sorting and live clock updates. */
  const provider = createMemo(() =>
    createKeyedDataGridCellProvider({
      rows: sources(),
      columns,
      rowKey: (row) => row.id,
      columnKey: (column) => column.id!,
      getCellContent: ({ row, column }) => sourceCell(row, column),
    }),
  );
  return (
    <div class="data-grid-demo lab-panel">
      <PanelToolbar
        left={
          <>
            <ToggleSwitch
              label="Live updates"
              ariaLabel="Live updates"
              checked={live()}
              onChange={setLive}
            />
            <NativeSelect
              aria-label="Selection mode"
              density="compact"
              class="w-auto"
              value={selectionMode()}
              onChange={(event) =>
                setSelectionMode(
                  event.currentTarget.value as DataGridSelectionMode,
                )
              }
            >
              <option value="cell">Cell selection</option>
              <option value="row">Row selection</option>
              <option value="text">Text selection</option>
              <option value="none">No selection</option>
            </NativeSelect>
          </>
        }
        right={<span class="toolbar-readout">{sources().length} sources</span>}
      />
      <div class="lab-data-grid">
        <DataGrid
          ariaLabel="Timecode source status"
          readOnly
          selectionMode={selectionMode()}
          columns={columns}
          rows={sources().length}
          cellProvider={provider}
          sortableColumns={columns.map((column) => column.id!)}
          richCellExtensions={[statusExtension]}
          density={props.compact ? "compact" : "comfortable"}
          columnGuides={props.columnGuides}
          gridSelection={selection()}
          onGridSelectionChange={setSelection}
        />
      </div>
      <MonitorTableSnapshot
        compact={props.compact}
        columnGuides={props.columnGuides}
      />
      <div class="panel-footnote">
        <span>
          {selectedSource()
            ? `${selectedSource()} selected`
            : "Click a header to sort. Select cells to copy them."}
        </span>
      </div>
    </div>
  );
}
