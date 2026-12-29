// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import type {
  GridCell,
  GridSelection,
  Item,
} from "@stewartadam/nightfall-data-grid/types";
import { GridCellKind } from "@stewartadam/nightfall-data-grid/types";
import { createMemo, createSignal, For, Show } from "solid-js";
import { Badge } from "../../../components/ui/badge";
import {
  DropdownMenu,
  DropdownMenuItem,
} from "../../../components/ui/dropdown-menu";
import PanelToolbar from "../../../components/ui/panel-toolbar";
import { ToggleSwitch } from "../../../components/ui/toggle-switch";
import { Button } from "../../../components/ui/visual-language/button";
import ColumnVisibilityMenu from "../../../components/widgets/data-grid-extensions/column-visibility-menu";
import DataGridFilterMenu from "../../../components/widgets/data-grid-extensions/data-grid-filter-menu";
import { createDataGridFilterState } from "../../../components/widgets/data-grid-extensions/model/data-grid-filter-state";
import DataGrid, {
  createKeyedDataGridCellProvider,
} from "../../../components/widgets/nightfall-data-grid";
import {
  createRowSelectionHelpers,
  emptyGridSelection,
  getEditTargetRowIndices,
  getRowsToEdit,
} from "../../../lib/datagrid";
import {
  alwaysVisibleColumnMeta,
  columnVisibilityMeta,
  filterVisibleColumns,
  type VisibilityGridColumn,
} from "../../../lib/datagrid-column-visibility";
import {
  type FilterableGridColumn,
  filterColumnsFromMetadata,
} from "../../../lib/datagrid-filtering";
import type { BasePanelComponentProps } from "../../../lib/panel-registry";
import { useStore } from "../../../lib/use-nanostore";
import {
  midiDeviceProfiles,
  midiDevices,
  midiLastEvent,
  midiMappingDiagnostics,
  midiMappings,
} from "../../../state/appStores";
import {
  ActionInputKind,
  type ActionReference,
  ActionSurface,
  ControlBehavior,
  type InvocationError,
  type MidiDevice,
  type MidiMapping,
} from "../../../types";
import {
  ActionPicker,
  findCatalogEntry,
  formatActionReference,
  useActionTargetNames,
  useBindableActionCatalog,
} from "../../actions";
import { BehaviorSelect } from "../components/behavior-select";
import {
  actionBehaviors,
  actionSupportsBehavior,
  behaviorCell,
  behaviorFilterText,
  editedBehavior,
} from "../model/binding-behaviors";
import {
  editedMidiDevice,
  formatBehavior,
  midiDeviceCell,
  midiDeviceName,
  midiMappingFromEvent,
  midiSourceLabel,
  midiSourceNumber,
  withMidiChannel,
  withMidiNumber,
} from "../model/controller-mapping-builders";
import {
  announceReplacedMappings,
  assignMidiDevice,
  deleteMidiMapping,
  setMidiDeviceFeedback,
  upsertMidiMapping,
} from "../model/controller-mappings";
import {
  diagnosticsByMapping,
  mappingStatusCell,
  mappingStatusText,
} from "../model/mapping-diagnostics";
import { editedLedValue, type LedValueKey, ledValueCell } from "./led-values";

/** Input kinds a MIDI control can drive: notes as buttons, controllers as faders or buttons. */
const MIDI_INPUT_KINDS = [
  ActionInputKind.Trigger,
  ActionInputKind.Momentary,
  ActionInputKind.Absolute,
];

export interface MidiInputPanelProps extends BasePanelComponentProps {}

interface MidiMappingRow {
  mapping: MidiMapping;
  index: number;
  /** Name the mapping's device is shown under. */
  deviceName: string;
  /** Why the mapping cannot currently invoke its action, when the backend diagnosed it. */
  error?: InvocationError;
}

const columns: FilterableGridColumn<MidiMappingRow, VisibilityGridColumn>[] = [
  {
    title: "Device",
    id: "device",
    width: 150,
    filter: { value: (row) => row.deviceName },
    ...alwaysVisibleColumnMeta("Identity", "Device"),
  },
  {
    title: "Status",
    id: "status",
    width: 200,
    filter: { value: (row) => mappingStatusText(row.error) },
    ...columnVisibilityMeta("Binding", "Status"),
  },
  {
    title: "Control",
    id: "control",
    width: 130,
    filter: { value: (row) => midiSourceLabel(row.mapping.source) },
    ...columnVisibilityMeta("Binding", "Control"),
  },
  {
    title: "Channel",
    id: "channel",
    width: 80,
    filter: {
      kind: "number",
      value: (row) => row.mapping.source.data.channel + 1,
    },
    ...columnVisibilityMeta("Binding", "Channel"),
  },
  {
    title: "Number",
    id: "number",
    width: 80,
    filter: {
      kind: "number",
      value: (row) => midiSourceNumber(row.mapping.source),
    },
    ...columnVisibilityMeta("Binding", "Number"),
  },
  {
    title: "Behavior",
    id: "behavior",
    width: 130,
    filter: {
      value: (row) => behaviorFilterText(formatBehavior(row.mapping.behavior)),
    },
    ...columnVisibilityMeta("Binding", "Behavior"),
  },
  {
    title: "Action",
    id: "action",
    width: 240,
    filter: { value: (row) => row.mapping.action.id },
    ...columnVisibilityMeta("Binding", "Action"),
  },
  {
    title: "LED on",
    id: "led_on",
    width: 140,
    filter: { kind: "number", value: (row) => row.mapping.led?.on },
    ...columnVisibilityMeta("Binding", "LED on"),
  },
  {
    title: "LED off",
    id: "led_off",
    width: 140,
    filter: { kind: "number", value: (row) => row.mapping.led?.off },
    ...columnVisibilityMeta("Binding", "LED off"),
  },
  {
    title: "LED held",
    id: "led_held",
    width: 140,
    filter: { kind: "number", value: (row) => row.mapping.led?.held },
    ...columnVisibilityMeta("Binding", "LED held"),
  },
];

/** LED value each LED column edits, by column id. */
const LED_COLUMN_KEYS: Record<string, LedValueKey> = {
  led_on: "on",
  led_off: "off",
  led_held: "held",
};

/** Renders MIDI devices, the last received message, and editable controller mappings. */
export default function MidiInputPanel(props: MidiInputPanelProps) {
  const $midiDevices = useStore(midiDevices);
  const $midiDeviceProfiles = useStore(midiDeviceProfiles);
  const $midiMappings = useStore(midiMappings);
  const $midiLastEvent = useStore(midiLastEvent);
  const $midiMappingDiagnostics = useStore(midiMappingDiagnostics);
  const $actionCatalog = useBindableActionCatalog();
  const targetNames = useActionTargetNames();
  const [lastEventAction, setLastEventAction] = createSignal<
    ActionReference | undefined
  >();
  const [chosenBehavior, setLastEventBehavior] = createSignal(
    ControlBehavior.Press,
  );
  /** Returns the catalog entry of the action chosen for the last input. */
  const lastEventEntry = createMemo(() => {
    const action = lastEventAction();
    return action ? findCatalogEntry($actionCatalog(), action.id) : undefined;
  });
  /** Returns the chosen behavior, or Press when the chosen action does not support it. */
  const lastEventBehavior = () =>
    actionBehaviors(lastEventEntry()).includes(chosenBehavior())
      ? chosenBehavior()
      : ControlBehavior.Press;
  const panelId = props.id;
  /** Controller profiles of connected and saved devices, by model, for naming LED colors. */
  const profilesByModel = createMemo(
    () =>
      new Map($midiDeviceProfiles().map((profile) => [profile.model, profile])),
  );
  /** Returns the controller profile of the device with ID `id`, if its model has one. */
  const deviceProfile = (id: string) => {
    const device = $midiDevices().find((candidate) => candidate.id === id);
    return device ? profilesByModel().get(device.model) : undefined;
  };
  /**
   * Returns the saved devices a connected new unit can be recognized as: every one that is
   * not plugged in, those of the unit's model first. Other models are offered too, since
   * another computer may have named the same model differently. Saved or unplugged rows get
   * none.
   */
  const assignableDevices = (unit: MidiDevice) => {
    if (unit.saved || !unit.connected) {
      return [];
    }
    const free = $midiDevices().filter(
      (device) => device.saved && !device.connected,
    );
    return [
      ...free.filter((device) => device.model === unit.model),
      ...free.filter((device) => device.model !== unit.model),
    ];
  };

  const [selection, setSelection] = createSignal<GridSelection>(
    emptyGridSelection(),
  );
  const [gridSelection, setGridSelection] = createSignal<
    GridSelection | undefined
  >(undefined);
  const displayColumns = createMemo(() => {
    return filterVisibleColumns(columns, panelId);
  });
  /** Pairs each mapping with its backend diagnostic, if it cannot currently run. */
  const mappingRows = createMemo<MidiMappingRow[]>(() => {
    const errorFor = diagnosticsByMapping($midiMappingDiagnostics());
    return $midiMappings().map((mapping, index) => ({
      mapping,
      index,
      deviceName: midiDeviceName($midiDevices(), mapping.device),
      error: errorFor(mapping.id),
    }));
  });
  const filterColumns = createMemo(() => filterColumnsFromMetadata(columns));
  const { clearSelection } = createRowSelectionHelpers(selection, setSelection);
  /** Returns MIDI mapping rows targeted by row markers, active cells, or cell ranges. */
  const selectedRows = (): number[] =>
    getEditTargetRowIndices(selection(), displayRows().length);

  /** Clears both the tracked row selection and the grid's visible selection. */
  const clearGridSelection = () => {
    clearSelection();
    setGridSelection(emptyGridSelection());
  };
  const {
    filters: tableFilters,
    filteredRows: displayRows,
    setFilters: setTableFilters,
  } = createDataGridFilterState({
    scope: panelId,
    rows: mappingRows,
    columns: filterColumns,
    onFiltersChange: clearGridSelection,
  });

  const cellProvider = createMemo(() =>
    createKeyedDataGridCellProvider({
      rows: displayRows(),
      columns: displayColumns(),
      rowKey: (row) => row.mapping.id,
      columnKey: (column) => String(column.id),
      getCellContent: ({ row, column }): GridCell => {
        const mapping = row.mapping;
        switch (column.id) {
          case "device":
            return midiDeviceCell(mapping.device, $midiDevices());
          case "control": {
            const label = midiSourceLabel(mapping.source);
            return {
              kind: GridCellKind.Text,
              allowOverlay: false,
              readonly: true,
              displayData: label,
              data: label,
            };
          }
          case "channel":
            return {
              kind: GridCellKind.Number,
              data: mapping.source.data.channel + 1,
              displayData: String(mapping.source.data.channel + 1),
              allowOverlay: true,
            };
          case "number": {
            const value = midiSourceNumber(mapping.source);
            if (value === undefined) {
              return {
                kind: GridCellKind.Text,
                data: "",
                displayData: "",
                allowOverlay: false,
                readonly: true,
              };
            }
            return {
              kind: GridCellKind.Number,
              data: value,
              displayData: String(value),
              allowOverlay: true,
            };
          }
          case "behavior":
            return behaviorCell(
              formatBehavior(mapping.behavior),
              findCatalogEntry($actionCatalog(), mapping.action.id),
            );
          case "action": {
            const label = formatActionReference(
              mapping.action,
              $actionCatalog(),
              targetNames,
            );
            return {
              kind: GridCellKind.Text,
              data: label,
              displayData: label,
              allowOverlay: false,
              readonly: true,
            };
          }
          case "status":
            return mappingStatusCell(row.error);
          case "led_on":
          case "led_off":
          case "led_held":
            return ledValueCell(
              mapping.led,
              LED_COLUMN_KEYS[column.id],
              deviceProfile(mapping.device),
            );
          default:
            return {
              kind: GridCellKind.Loading,
              allowOverlay: false,
            };
        }
      },
    }),
  );

  /**
   * Applies one edited cell to every targeted mapping and upserts each result. A behavior
   * skips rows whose action does not support it.
   */
  const handleCellEdited = (cell: Item, newValue: GridCell) => {
    const [col, row] = cell;
    const colId = displayColumns()[col]?.id;
    const visibleRows = displayRows();
    if (row >= visibleRows.length) return;

    const rowsToEdit = getRowsToEdit(
      gridSelection(),
      col,
      row,
      visibleRows.length,
    );
    const behavior =
      colId === "behavior" ? editedBehavior(newValue) : undefined;
    for (const targetRow of rowsToEdit) {
      const mapping = visibleRows[targetRow]?.mapping;
      if (!mapping) continue;
      if (
        behavior &&
        !actionSupportsBehavior(
          findCatalogEntry($actionCatalog(), mapping.action.id),
          behavior,
        )
      ) {
        continue;
      }
      const edited = editedMapping(mapping, colId, newValue);
      if (edited) void upsertMidiMapping(edited).then(announceReplacedMappings);
    }
  };

  /** Deletes every selected mapping by ID. */
  const deleteSelected = () => {
    const visibleRows = displayRows();
    const ids = selectedRows()
      .map((index) => visibleRows[index]?.mapping.id)
      .filter((id): id is string => id !== undefined);
    clearGridSelection();
    for (const id of ids) void deleteMidiMapping(id);
  };

  /** Binds, with the chosen behavior, the control that sent the last MIDI message to the chosen action. */
  const applyLastEvent = () => {
    const event = $midiLastEvent();
    const action = lastEventAction();
    if (!event || !action) return;
    const mapping = midiMappingFromEvent(event, action, lastEventBehavior());
    if (mapping) void upsertMidiMapping(mapping).then(announceReplacedMappings);
  };

  /** Returns the single selected mapping row, when exactly one is selected. */
  const selectedMapping = createMemo(() => {
    const rows = selectedRows();
    if (rows.length !== 1) return undefined;
    return displayRows()[rows[0]];
  });

  /** Replaces the action of the selected mapping. */
  const updateSelectedAction = (action: ActionReference) => {
    const row = selectedMapping();
    if (row) {
      void upsertMidiMapping({ ...row.mapping, action }).then(
        announceReplacedMappings,
      );
    }
  };

  return (
    <div class="flex flex-col h-full">
      <div class="p-3 border-b border-gray-700">
        <h3 class="text-sm font-medium text-gray-300 mb-2">MIDI Devices</h3>
        <Show
          when={$midiDevices().length > 0}
          fallback={
            <div class="text-gray-500 text-sm">No MIDI devices connected</div>
          }
        >
          <div class="space-y-1">
            <For each={$midiDevices()}>
              {(device) => (
                <div
                  class="flex items-center justify-between gap-3 bg-gray-800 rounded px-3 py-2"
                  data-testid="midi-device"
                >
                  <div class="min-w-0">
                    <div class="flex items-center gap-2">
                      <span class="truncate text-sm">{device.name}</span>
                      <Show when={!device.saved}>
                        <Badge tone="info" size="xs">
                          New
                        </Badge>
                      </Show>
                      <Show when={!device.connected}>
                        <Badge size="xs">Not connected</Badge>
                      </Show>
                    </div>
                    <Show when={profilesByModel().get(device.model)}>
                      {(profile) => (
                        <div
                          class="text-xs text-gray-400"
                          data-testid="midi-device-profile"
                          title={profile().hint ?? undefined}
                        >
                          {profile().name}
                          <Show when={device.feedback && profile().hint}>
                            {(hint) => (
                              <span class="block text-gray-500">{hint()}</span>
                            )}
                          </Show>
                        </div>
                      )}
                    </Show>
                  </div>
                  <div class="flex shrink-0 items-center gap-2">
                    <Show when={assignableDevices(device).length > 0}>
                      <DropdownMenu
                        trigger="Assign to…"
                        triggerSize="compact"
                        triggerVariant="secondary"
                        triggerTitle="Use the mappings of a saved device for this unit"
                        placement="below"
                        align="end"
                        contentLabel={`Saved devices ${device.name} can be`}
                      >
                        <For each={assignableDevices(device)}>
                          {(saved) => (
                            <DropdownMenuItem
                              onClick={() =>
                                void assignMidiDevice(device.id, saved.id)
                              }
                            >
                              {saved.name}
                            </DropdownMenuItem>
                          )}
                        </For>
                      </DropdownMenu>
                    </Show>
                    <Show when={device.connected}>
                      <Show
                        when={device.has_output}
                        fallback={
                          <span class="text-xs text-gray-500">
                            No LED output
                          </span>
                        }
                      >
                        <ToggleSwitch
                          class="text-xs"
                          ariaLabel={`LED feedback for ${device.name}`}
                          label="LED feedback"
                          checked={device.feedback}
                          onChange={(enabled) =>
                            void setMidiDeviceFeedback(device.id, enabled)
                          }
                        />
                      </Show>
                    </Show>
                  </div>
                </div>
              )}
            </For>
          </div>
        </Show>

        <Show when={$midiLastEvent()}>
          {(event) => (
            <div class="mt-3 p-2 bg-gray-800 rounded border border-gray-600">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <div class="text-xs text-gray-400">
                  Last Input:{" "}
                  <span class="font-mono text-green-400">
                    {event().device_name}{" "}
                    {event().source
                      ? midiSourceLabel(event().source!)
                      : `Status ${event().channel}`}{" "}
                    Value {event().velocity}
                  </span>
                </div>
                <Show when={event().source}>
                  <div class="flex flex-wrap items-center gap-2">
                    <ActionPicker
                      label="Action for last input"
                      value={lastEventAction()}
                      inputKinds={MIDI_INPUT_KINDS}
                      surface={ActionSurface.Midi}
                      includeUiActions
                      onChange={setLastEventAction}
                      onIncomplete={() => setLastEventAction(undefined)}
                    />
                    <BehaviorSelect
                      value={lastEventBehavior()}
                      behaviors={actionBehaviors(lastEventEntry())}
                      inputKind={lastEventEntry()?.descriptor.input}
                      onChange={setLastEventBehavior}
                    />
                    <Button
                      size="compact"
                      variant="primary"
                      disabled={!lastEventAction()}
                      onClick={applyLastEvent}
                    >
                      Add Mapping
                    </Button>
                  </div>
                </Show>
              </div>
            </div>
          )}
        </Show>
      </div>

      <div class="flex-1 flex flex-col min-h-0">
        <PanelToolbar
          leftClass="min-w-0 flex-1"
          rightClass="flex h-8 shrink-0 items-center gap-2"
          left={
            <div class="min-w-0">
              <h3 class="text-sm font-medium text-gray-300">MIDI Mappings</h3>
              <p class="truncate text-xs text-gray-500">
                Edit cells to change the control. Select one mapping to change
                its action.
              </p>
            </div>
          }
          right={
            <>
              <Show when={selectedRows().length > 0}>
                <Button
                  size="compact"
                  variant="danger"
                  type="button"
                  class="flex items-center gap-1"
                  onClick={deleteSelected}
                >
                  <span>Delete</span>
                  <span class="rounded bg-red-900 px-1.5 py-0.5 text-xs">
                    {selectedRows().length}
                  </span>
                </Button>
              </Show>
              <DataGridFilterMenu
                columns={filterColumns()}
                filters={tableFilters()}
                visibleRows={displayRows().length}
                totalRows={mappingRows().length}
                onFiltersChange={setTableFilters}
              />
              <ColumnVisibilityMenu scope={panelId} columns={columns} />
            </>
          }
        />

        <Show when={selectedMapping()}>
          {(row) => (
            <div class="flex items-center gap-2 border-b border-gray-700 px-3 py-2">
              <span class="text-xs text-gray-400">Selected action</span>
              <ActionPicker
                label="Selected mapping action"
                value={row().mapping.action}
                inputKinds={MIDI_INPUT_KINDS}
                surface={ActionSurface.Midi}
                includeUiActions
                onChange={updateSelectedAction}
              />
            </div>
          )}
        </Show>

        <div class="flex-1 min-h-0">
          <DataGrid
            rows={displayRows().length}
            columns={displayColumns()}
            cellProvider={cellProvider}
            onCellEdited={handleCellEdited}
            rowMarkers="checkbox"
            gridSelection={gridSelection()}
            onGridSelectionChange={(nextSelection) => {
              setGridSelection(nextSelection);
              setSelection(nextSelection);
            }}
            width="100%"
            height="100%"
            freezeColumns={1}
          />
        </div>

        <Show when={mappingRows().length === 0}>
          <div class="p-4 text-center text-gray-500 text-sm">
            No mappings configured. Press a MIDI control, choose an action, and
            click "Add Mapping" to create one.
          </div>
        </Show>
      </div>
    </div>
  );
}

/** Returns a mapping with one grid cell edit applied, or undefined for invalid input. */
function editedMapping(
  mapping: MidiMapping,
  columnId: string | undefined,
  value: GridCell,
): MidiMapping | undefined {
  switch (columnId) {
    case "device": {
      const device = editedMidiDevice(value);
      return device === undefined ? undefined : { ...mapping, device };
    }
    case "channel": {
      if (value.kind !== GridCellKind.Number) return undefined;
      const channel = Number(value.data);
      if (!Number.isInteger(channel) || channel < 1 || channel > 16) {
        return undefined;
      }
      return {
        ...mapping,
        source: withMidiChannel(mapping.source, channel - 1),
      };
    }
    case "number": {
      if (value.kind !== GridCellKind.Number) return undefined;
      const number = Number(value.data);
      if (!Number.isInteger(number) || number < 0 || number > 127) {
        return undefined;
      }
      return { ...mapping, source: withMidiNumber(mapping.source, number) };
    }
    case "behavior": {
      const behavior = editedBehavior(value);
      return behavior === undefined ? undefined : { ...mapping, behavior };
    }
    case "led_on":
    case "led_off":
    case "led_held": {
      const led = editedLedValue(value);
      if (led === undefined) return undefined;
      const key = LED_COLUMN_KEYS[columnId];
      return {
        ...mapping,
        led: { ...mapping.led, [key]: led ?? undefined },
      };
    }
    default:
      return undefined;
  }
}
