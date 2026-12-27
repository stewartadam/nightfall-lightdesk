// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

import { CloudArrowDownIcon } from "@squidlab/phosphor-solid/cloud-arrow-down";
import { CubeIcon } from "@squidlab/phosphor-solid/cube";
import { GearSixIcon } from "@squidlab/phosphor-solid/gear-six";
import { KeyboardIcon } from "@squidlab/phosphor-solid/keyboard";
import { NetworkIcon } from "@squidlab/phosphor-solid/network";
import { PaletteIcon } from "@squidlab/phosphor-solid/palette";
import { PencilSimpleIcon } from "@squidlab/phosphor-solid/pencil-simple";
import { ShieldCheckIcon } from "@squidlab/phosphor-solid/shield-check";
import { UserCircleIcon } from "@squidlab/phosphor-solid/user-circle";
import {
  createMemo,
  createSignal,
  createUniqueId,
  For,
  type JSX,
  onCleanup,
  Show,
} from "solid-js";
import { useAppShell } from "../../components/providers/app-shell";
import { Dialog, DialogBody } from "../../components/ui/dialog";
import { Input, NativeSelect } from "../../components/ui/form-controls";
import { RangeSlider } from "../../components/ui/range-slider";
import { SearchField } from "../../components/ui/search-field";
import { SettingsRow, SettingsSection } from "../../components/ui/settings-row";
import {
  SettingsSearchGroup,
  SettingsSearchItem,
  SettingsSearchRoot,
} from "../../components/ui/settings-search";
import {
  SidebarTabs,
  type SidebarTabsOption,
} from "../../components/ui/sidebar-tabs";
import { ToggleSwitch } from "../../components/ui/toggle-switch";
import { Button } from "../../components/ui/visual-language/button";
import { durationToMs, msToDuration } from "../../lib/duration";
import { commandClient } from "../../lib/engine-commands";
import { getLogger } from "../../lib/logger";
import { setStoreAction } from "../../lib/nanostore-action";
import { createEffect } from "../../lib/solid-compat";
import { useStore } from "../../lib/use-nanostore";
import {
  routeValidationSettings,
  runtimeCapabilities,
} from "../../state/appStores";
import {
  dismissedPrompts,
  resetDismissedPrompts,
} from "../../state/dismissed-prompts";
import {
  $availableAudioDevices,
  $availableNetworkInterfaces,
  $ioSettings,
  $networkInterfaceStatus,
  $settings,
} from "../../state/settings";
import {
  $requestedSettings,
  NETWORK_INTERFACE_SETTING,
  ROUTE_VALIDATION_SETTING,
  type SettingsTab,
} from "../../state/settings-request";
import { compactViewport } from "../../state/viewport";
import type {
  InputSignalLossPolicy,
  IoSettingsCommand,
  NetworkInterfaceInfo,
  NetworkInterfaceStatus,
  RouteValidationMode,
} from "../../types";
import {
  CurrentNetworkInterfaceMode,
  GotoCueFollows,
  InputUniverseVisibilityMode,
  SelectionFlattenPolicy,
  SequenceReorderRenumberPolicy,
  TimeDisplayPreference,
  TimelinePlacementPreference,
} from "../../types";
import { createBeatModelDownload } from "../beat-detection";
import { GdtfShareSettings } from "../gdtf-share";
import { KeybindingsSettings } from "../keybindings";
import {
  DEFAULT_VISUALIZER_LOOK,
  VISUALIZER_LOOK_LIMITS,
  type VisualizerCameraRotationMode,
  type VisualizerLook,
  visualizerCameraRotationMode,
  visualizerDarkness,
  visualizerHighlightSelection,
  visualizerLook,
  visualizerShowOrbitTargetIndicator,
} from "../visualizer";
import { AppearanceSettings } from "./appearance-settings";
import { PrivacySettings } from "./privacy-settings";

const log = getLogger(import.meta.url);

/** Formats exposure stops with an explicit sign, such as "+0.5 EV" or "0 EV". */
function formatExposure(exposureEv: number): string {
  const rounded = Math.round(exposureEv * 10) / 10;
  return `${rounded > 0 ? "+" : ""}${rounded} EV`;
}

/** Formats a look multiplier as a whole percentage, such as "100%". */
function formatPercent(multiplier: number): string {
  return `${Math.round(multiplier * 100)}%`;
}

const DEFAULT_INPUT_SIGNAL_LOSS_TIMEOUT_MS = 2000;
const DEFAULT_SHOWFILE_BACKUP_RETENTION = 20;
/** Largest value a Rust `u32` command field accepts. */
const U32_MAX = 4_294_967_295;
const U16_MAX = 65_535;

/**
 * Sends an IO setting that the backend clamps into range and waits for it to finish, logging a
 * failure. The backend sends no settings change when it clamps back to the value it already
 * had, so callers rewrite their field from the stored setting once this resolves. `undefined`
 * (an empty or invalid field) sends nothing.
 */
async function sendClampedIoSetting(
  command: IoSettingsCommand | undefined,
  description: string,
): Promise<void> {
  if (!command) return;
  await commandClient
    .invoke("IoSettingsCommand", command)
    .catch((error: unknown) =>
      log.warn(`Could not set the ${description}`, error),
    );
}
const ROTATION_MODE_OPTIONS: {
  value: VisualizerCameraRotationMode;
  label: string;
}[] = [
  { value: "camera-locked", label: "Camera-locked" },
  { value: "center-locked", label: "Center-locked" },
];

const SETTINGS_TABS: SidebarTabsOption<SettingsTab>[] = [
  { key: "general", label: "General", icon: GearSixIcon },
  { key: "appearance", label: "Appearance", icon: PaletteIcon },
  { key: "editors", label: "Editors", icon: PencilSimpleIcon },
  { key: "network", label: "Network", icon: NetworkIcon },
  { key: "visualizer", label: "Visualizer", icon: CubeIcon },
  { key: "keyboard", label: "Keyboard", icon: KeyboardIcon },
  { key: "accounts", label: "Accounts", icon: UserCircleIcon },
  { key: "privacy", label: "Privacy", icon: ShieldCheckIcon },
];

/** Returns the human-readable interface name, falling back to the system name. */
const interfaceDisplayName = (iface: NetworkInterfaceInfo): string =>
  iface.friendly_name?.trim() || iface.name;

/** Formats a network interface for settings controls and status text. */
const formatNetworkInterface = (iface?: NetworkInterfaceInfo): string => {
  if (!iface) return "Unavailable";

  const displayName = interfaceDisplayName(iface);
  const details = [
    ...(displayName === iface.name ? [] : [iface.name]),
    ...iface.addresses,
  ];

  return `${displayName}${details.length > 0 ? ` (${details.join(", ")})` : ""}`;
};

/** Describes how many prompts "Don't show this again" turned off on this device. */
const hiddenPromptsDescription = (count: number): string => {
  const intro =
    "Prompts turned off with “Don't show this again” on this device.";
  if (count === 0) return `${intro} None are hidden.`;
  return `${intro} ${count} ${count === 1 ? "is" : "are"} hidden.`;
};

const systemDefaultLabel = (status: NetworkInterfaceStatus): string => {
  if (!status.default_interface) {
    return "System Default";
  }

  return `System Default (${formatNetworkInterface(status.default_interface)})`;
};

const configuredInterfaceDescription = (
  status: NetworkInterfaceStatus,
  selectedInterface?: string,
): string => {
  if (status.current_interface) {
    if (
      status.current_interface_mode ===
      CurrentNetworkInterfaceMode.SystemDefault
    ) {
      return `Configured interface: System default (${formatNetworkInterface(status.current_interface)})`;
    }
    return `Configured interface: ${formatNetworkInterface(status.current_interface)}`;
  }

  if (status.selected_interface_missing && selectedInterface) {
    return `Configured interface unavailable: ${selectedInterface}`;
  }

  return "Configured interface unavailable";
};

/** Presents application, editor, transport, and local appearance preferences. */
export function SettingsOverlay() {
  const { isSettingsOpen, closeSettings } = useAppShell();
  const settings = useStore($settings);
  const ioSettings = useStore($ioSettings);
  const patchValidationSettings = useStore(routeValidationSettings);
  const networkInterfaces = useStore($availableNetworkInterfaces);
  const networkInterfaceStatus = useStore($networkInterfaceStatus);
  /**
   * Names the chosen interface while it is disconnected, so the selector keeps showing it instead
   * of appearing to have switched to System default.
   */
  const missingNetworkInterface = createMemo(() => {
    const selected = ioSettings().network_interface;
    return selected &&
      !networkInterfaces().some((item) => item.name === selected)
      ? selected
      : undefined;
  });
  const audioDevices = useStore($availableAudioDevices);
  const capabilities = useStore(runtimeCapabilities);
  const modelDownload = createBeatModelDownload();
  const highlightSelection = useStore(visualizerHighlightSelection);
  const rotationMode = useStore(visualizerCameraRotationMode);
  const showOrbitTargetIndicator = useStore(visualizerShowOrbitTargetIndicator);
  const darkness = useStore(visualizerDarkness);
  const look = useStore(visualizerLook);
  /** Stores one changed look value, keeping the others, as one undoable settings action. */
  const setLookValue = (
    key: keyof VisualizerLook,
    value: number,
    name: string,
  ) =>
    setStoreAction(visualizerLook, `Set Visualizer ${name}`, {
      ...look(),
      [key]: value,
    });
  const dismissed = useStore(dismissedPrompts);
  const [chosenTab, setActiveTab] = createSignal<SettingsTab>("general");
  /** Tabs with something to show on this engine; Accounts holds only GDTF Share for now. */
  const visibleTabs = createMemo(() =>
    SETTINGS_TABS.filter(
      (tab) => tab.key !== "accounts" || capabilities()?.gdtf_share,
    ),
  );
  /**
   * The tab shown: the one chosen, or General when the chosen tab has nothing to show on
   * this engine, such as Accounts after connecting to one without GDTF Share.
   */
  const activeTab = createMemo(() =>
    visibleTabs().some((tab) => tab.key === chosenTab())
      ? chosenTab()
      : "general",
  );
  const [query, setQuery] = createSignal("");
  const [hasResults, setHasResults] = createSignal(true);
  /** Whether a search is running, which lists matches from every tab instead of one tab. */
  const searching = () => query().trim().length > 0;
  const requested = useStore($requestedSettings);
  const tabId = createUniqueId();
  const compact = useStore(compactViewport);
  /** On phones, whether a category's page is open instead of the category list. */
  const [pageOpen, setPageOpen] = createSignal(false);
  /**
   * Switches to the tab another surface asked for, ending any search, and focuses the requested
   * setting's control once the tab has rendered. Then forgets the request.
   */
  createEffect(
    () => (isSettingsOpen() ? requested() : undefined),
    (target) => {
      if (!target) return;
      setQuery("");
      setActiveTab(target.tab);
      setPageOpen(compact());
      $requestedSettings.set(null);
      const { setting } = target;
      if (!setting) return;
      // Waits past the dialog's own opening focus, which lands on the search field.
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          const control = document
            .getElementById(`${tabId}-content`)
            ?.querySelector<HTMLElement>(
              `[data-setting="${CSS.escape(setting)}"] :is(input, select, textarea, button)`,
            );
          control?.scrollIntoView({ block: "nearest" });
          control?.focus();
        }),
      );
    },
  );
  /** Starts each visit to settings without the previous visit's search or open page. */
  createEffect(isSettingsOpen, (open) => {
    if (open) return;
    setQuery("");
    setPageOpen(false);
  });

  /**
   * Renders one tab's settings: alone while its tab is selected, or, during a search, under its
   * tab name alongside the other tabs' matches, in tab order.
   */
  const TabPane = (props: { tab: SettingsTab; children: JSX.Element }) => {
    const index = SETTINGS_TABS.findIndex((tab) => tab.key === props.tab);
    return (
      <Show when={searching() || activeTab() === props.tab}>
        <SettingsSearchGroup
          title={SETTINGS_TABS[index].label}
          showTitle={searching()}
          class="space-y-4"
          style={{ order: index }}
        >
          {props.children}
        </SettingsSearchGroup>
      </Show>
    );
  };
  let dmxOutputRateInput: HTMLInputElement | undefined;
  /** Writes the saved DMX output rate into the rate field, replacing whatever the user typed. */
  const showDmxOutputRate = () => {
    if (dmxOutputRateInput) {
      dmxOutputRateInput.value = String($ioSettings.get().dmx_output_rate_hz);
    }
  };
  onCleanup($ioSettings.listen(showDmxOutputRate));
  let sacnSyncUniverseInput: HTMLInputElement | undefined;
  /** Writes the saved sACN sync universe into its field, replacing whatever the user typed. */
  const showSacnSyncUniverse = () => {
    if (sacnSyncUniverseInput) {
      sacnSyncUniverseInput.value = String(
        $ioSettings.get().sacn_sync_universe,
      );
    }
  };
  onCleanup($ioSettings.listen(showSacnSyncUniverse));
  let sacnPriorityInput: HTMLInputElement | undefined;
  /** Writes the saved sACN priority into its field, replacing whatever the user typed. */
  const showSacnPriority = () => {
    if (sacnPriorityInput) {
      sacnPriorityInput.value = String($ioSettings.get().sacn_priority);
    }
  };
  onCleanup($ioSettings.listen(showSacnPriority));

  /** Refresh cached model information on entry and stop polling when settings closes. */
  createEffect(
    () => isSettingsOpen() && capabilities()?.runtime_mode !== "EmbeddedDemo",
    (polling) => {
      if (polling) void modelDownload.refresh();
      else modelDownload.close();
    },
  );

  const setProgrammerAutoSelect = (value: boolean) => {
    commandClient.emit("ProgrammingSettingsCommand", {
      type: "SetAutoSelect",
      data: value,
    });
  };

  /** Chooses whether clients receive only changed parameter values or every value each frame. */
  const setParameterKeyframesOnly = (value: boolean) => {
    commandClient.emit("ParameterStreamSettingsCommand", {
      type: "SetKeyframesOnly",
      data: value,
    });
  };

  const setNetworkInterface = (value: string | null) => {
    commandClient.emit("IoSettingsCommand", {
      type: "SetNetworkInterface",
      data: value,
    });
  };

  const setAudioDevice = (value: string | null) => {
    commandClient.emit("AudioSettingsCommand", {
      type: "SetOutputDevice",
      data: value,
    });
  };

  const setInputSignalLossPolicy = (value: InputSignalLossPolicy) => {
    commandClient.emit("IoSettingsCommand", {
      type: "SetInputSignalLossPolicy",
      data: value,
    });
  };

  const setInputUniverseVisibilityMode = (
    value: InputUniverseVisibilityMode,
  ) => {
    commandClient.emit("IoSettingsCommand", {
      type: "SetInputUniverseVisibilityMode",
      data: value,
    });
  };

  const setSequenceReorderRenumberPolicy = (
    value: SequenceReorderRenumberPolicy,
  ) => {
    commandClient.emit("UiPreferencesCommand", {
      type: "SetSequenceReorderRenumberPolicy",
      data: value,
    });
  };

  /** Chooses whether saved Go to cue jumps follow their cue or its step when cues move. */
  const setGotoCueFollows = (value: GotoCueFollows) => {
    commandClient.emit("CueSettingsCommand", {
      type: "SetGotoFollows",
      data: value,
    });
  };

  const setSelectionFlattenPolicy = (value: SelectionFlattenPolicy) => {
    commandClient.emit("ProgrammingSettingsCommand", {
      type: "SetSelectionFlattenPolicy",
      data: value,
    });
  };

  const setTimeDisplayPreference = (value: TimeDisplayPreference) => {
    commandClient.emit("UiPreferencesCommand", {
      type: "SetTimeDisplay",
      data: value,
    });
  };

  const setTimelinePlacementPreference = (
    value: TimelinePlacementPreference,
  ) => {
    commandClient.emit("UiPreferencesCommand", {
      type: "SetTimelinePlacement",
      data: value,
    });
  };

  /** Sends the configured showfile backup retention count to the backend. */
  const setShowfileBackupRetention = (value: number) => {
    const retention = Number.isFinite(value)
      ? Math.max(0, Math.trunc(value))
      : DEFAULT_SHOWFILE_BACKUP_RETENTION;
    commandClient.emit("ShowfileSettingsCommand", {
      type: "SetBackupRetention",
      data: retention,
    });
  };

  const setRouteValidationMode = (value: RouteValidationMode) => {
    commandClient.emit("RouteValidationCommand", {
      type: "SetMode",
      data: value,
    });
  };

  const inputSignalLossPolicy = (): InputSignalLossPolicy =>
    ioSettings().input_signal_loss_policy ?? { type: "Hold" };

  const sequenceReorderRenumberPolicy = (): SequenceReorderRenumberPolicy =>
    settings().ui.sequence_reorder_renumber_policy ??
    SequenceReorderRenumberPolicy.Preserve;

  /** Returns what saved Go to cue jumps land on after their sequence's cues are reordered. */
  const gotoCueFollows = (): GotoCueFollows =>
    settings().cues.goto_follows ?? GotoCueFollows.Cue;

  const inputUniverseVisibilityMode = (): InputUniverseVisibilityMode =>
    ioSettings().input_universe_visibility_mode ??
    InputUniverseVisibilityMode.ExternalOnly;

  const selectionFlattenPolicy = (): SelectionFlattenPolicy =>
    settings().programming.selection_flatten_policy ??
    SelectionFlattenPolicy.Silent;

  const timeDisplayPreference = (): TimeDisplayPreference =>
    settings().ui.time_display ?? TimeDisplayPreference.Auto;

  const timelinePlacementPreference = (): TimelinePlacementPreference =>
    settings().ui.timeline_placement ?? TimelinePlacementPreference.Playhead;

  /** Returns the current showfile backup retention count for the settings input. */
  const showfileBackupRetention = (): number =>
    settings().showfile.backup_retention ?? DEFAULT_SHOWFILE_BACKUP_RETENTION;

  const inputSignalLossTimeoutMs = (): number => {
    const timeout = ioSettings().input_signal_loss_timeout;
    return timeout
      ? durationToMs(timeout)
      : DEFAULT_INPUT_SIGNAL_LOSS_TIMEOUT_MS;
  };

  const setInputSignalLossPolicyType = (
    value: "Hold" | "ClearAfterTimeout",
  ) => {
    if (value === "Hold") {
      setInputSignalLossPolicy({ type: "Hold" });
      return;
    }
    setInputSignalLossPolicy({ type: "ClearAfterTimeout", data: {} });
  };

  /** Sends the requested network DMX output rate; the backend clamps it to its supported range. */
  const setDmxOutputRate = async (value: number) => {
    await sendClampedIoSetting(
      Number.isFinite(value)
        ? {
            type: "SetDmxOutputRate",
            data: Math.min(Math.max(Math.trunc(value), 0), U32_MAX),
          }
        : undefined,
      "DMX output rate",
    );
    showDmxOutputRate();
  };

  /** Turns ArtSync on or off for Art-Net output. */
  const setArtNetSyncEnabled = (enabled: boolean) => {
    commandClient.emit("IoSettingsCommand", {
      type: "SetArtNetSyncEnabled",
      data: enabled,
    });
  };

  /** Turns universe synchronization on or off for sACN output. */
  const setSacnSyncEnabled = (enabled: boolean) => {
    commandClient.emit("IoSettingsCommand", {
      type: "SetSacnSyncEnabled",
      data: enabled,
    });
  };

  /** Sends the requested sACN sync universe; the backend clamps it to 1-63999. */
  const setSacnSyncUniverse = async (value: number) => {
    await sendClampedIoSetting(
      Number.isFinite(value)
        ? {
            type: "SetSacnSyncUniverse",
            data: Math.min(Math.max(Math.trunc(value), 0), U16_MAX),
          }
        : undefined,
      "sACN sync universe",
    );
    showSacnSyncUniverse();
  };

  /** Sends the requested sACN priority; the backend clamps it to 1-200. */
  const setSacnPriority = async (value: number) => {
    await sendClampedIoSetting(
      Number.isFinite(value)
        ? {
            type: "SetSacnPriority",
            data: Math.min(Math.max(Math.trunc(value), 0), 255),
          }
        : undefined,
      "sACN priority",
    );
    showSacnPriority();
  };

  const setInputSignalLossTimeout = (value: number) => {
    commandClient.emit("IoSettingsCommand", {
      type: "SetInputSignalLossTimeout",
      data: msToDuration(value),
    });
  };

  return (
    <SettingsSearchRoot query={query()} onResults={setHasResults}>
      <Dialog
        kind="info"
        isOpen={isSettingsOpen()}
        title="Settings"
        label="Settings"
        closeLabel="Close settings"
        onDismiss={closeSettings}
        class="max-w-[760px]"
        // A fixed height keeps the dialog still while categories of different lengths swap.
        style={{ height: "min(640px, 80vh)" }}
      >
        <Show when={!(compact() && pageOpen() && !searching())}>
          <div class="px-4 pt-3">
            <SearchField
              label="Search settings"
              // Ready for typing on open, except on phones, where focus would raise the keyboard.
              autofocus={!compact()}
              value={query()}
              onInput={setQuery}
              data-testid="settings-search"
            />
          </div>
        </Show>

        <SidebarTabs
          id={tabId}
          label="Settings categories"
          backLabel="Back to Settings"
          options={visibleTabs()}
          value={activeTab()}
          onChange={setActiveTab}
          stacked={compact()}
          pageOpen={pageOpen()}
          onPageOpenChange={setPageOpen}
          hideNavigation={searching()}
        >
          {(panel) => (
            <DialogBody
              class="flex flex-col gap-4"
              id={panel().id}
              role={panel().role}
              aria-label={
                searching() ? "Search results" : panel()["aria-label"]
              }
              aria-labelledby={panel()["aria-labelledby"]}
            >
              <Show when={searching() && !hasResults()}>
                <p class="py-6 text-center text-sm text-gray-400" role="status">
                  No settings match “{query().trim()}”.
                </p>
              </Show>
              <TabPane tab="appearance">
                <AppearanceSettings />
              </TabPane>
              <Show when={capabilities()?.gdtf_share}>
                <TabPane tab="accounts">
                  <GdtfShareSettings />
                </TabPane>
              </Show>
              <TabPane tab="privacy">
                <PrivacySettings />
              </TabPane>
              <TabPane tab="keyboard">
                <SettingsSearchItem keywords="Keybindings keyboard shortcuts keys hotkeys MIDI OSC">
                  <KeybindingsSettings />
                </SettingsSearchItem>
              </TabPane>
              <TabPane tab="general">
                <SettingsSection title="Programmer">
                  <SettingsRow
                    label="Auto-select on attribute set"
                    description="Setting an attribute value also updates the programmer selection."
                  >
                    {(field) => (
                      <ToggleSwitch
                        id={field.id}
                        describedBy={field.describedBy}
                        ariaLabel="Auto-select on attribute set"
                        layout="switch-only"
                        checked={settings().programming.auto_select}
                        onChange={setProgrammerAutoSelect}
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="Selection flatten behavior"
                    description="Whether to ask before an action replaces a selection expression with the fixtures it currently matches."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={selectionFlattenPolicy()}
                        onChange={(e) =>
                          setSelectionFlattenPolicy(
                            e.currentTarget.value as SelectionFlattenPolicy,
                          )
                        }
                      >
                        <option value="Silent">Silent</option>
                        <option value="Prompt">Prompt before flattening</option>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                </SettingsSection>
                <Show when={capabilities()?.runtime_mode !== "EmbeddedDemo"}>
                  <SettingsSection title="Audio">
                    <SettingsRow
                      label="Output Device"
                      description="Where timeline audio plays."
                    >
                      {(field) => (
                        <NativeSelect
                          id={field.id}
                          aria-describedby={field.describedBy}
                          value={settings().audio.output_device ?? ""}
                          onChange={(e) =>
                            setAudioDevice(e.currentTarget.value || null)
                          }
                        >
                          <option value="">System Default</option>
                          <For
                            each={Object.entries(audioDevices())}
                            fallback={null}
                          >
                            {([id, name]) => <option value={id}>{name}</option>}
                          </For>
                        </NativeSelect>
                      )}
                    </SettingsRow>
                  </SettingsSection>
                </Show>
                <SettingsSection title="Showfile">
                  <SettingsRow
                    label="Backups to keep"
                    description="Timestamped backups kept after each save. 0 keeps every backup."
                  >
                    {(field) => (
                      <Input
                        id={field.id}
                        aria-describedby={field.describedBy}
                        type="number"
                        min="0"
                        step="1"
                        value={showfileBackupRetention()}
                        onChange={(e) =>
                          setShowfileBackupRetention(
                            e.currentTarget.valueAsNumber,
                          )
                        }
                      />
                    )}
                  </SettingsRow>
                </SettingsSection>
                <SettingsSection title="Patch">
                  <SettingsRow
                    setting={ROUTE_VALIDATION_SETTING}
                    label="Overlap validation mode"
                    description="Strict blocks overlapping patches. Permissive allows overlaps but still requires unique console addresses."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={patchValidationSettings().mode}
                        onChange={(e) =>
                          setRouteValidationMode(
                            e.currentTarget.value as RouteValidationMode,
                          )
                        }
                      >
                        <option value="Strict">Strict Mode</option>
                        <option value="Permissive">Permissive Mode</option>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                </SettingsSection>
                <SettingsSection title="Notifications">
                  <SettingsRow
                    label="Hidden prompts"
                    labelControl={false}
                    keywords="don't show this again dismissed reset toasts"
                    description={
                      <span role="status">
                        {hiddenPromptsDescription(dismissed().length)}
                      </span>
                    }
                  >
                    {() => (
                      <Button
                        size="compact"
                        disabled={dismissed().length === 0}
                        onClick={resetDismissedPrompts}
                        data-testid="reset-dismissed-prompts"
                      >
                        Show again
                      </Button>
                    )}
                  </SettingsRow>
                </SettingsSection>
              </TabPane>

              <TabPane tab="editors">
                <SettingsSection title="Cue / Sequence Authoring">
                  <SettingsRow
                    label="Reorder cue renumber behavior"
                    description="What happens to cue numbers after you reorder a sequence's cues."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={sequenceReorderRenumberPolicy()}
                        onChange={(e) =>
                          setSequenceReorderRenumberPolicy(
                            e.currentTarget
                              .value as SequenceReorderRenumberPolicy,
                          )
                        }
                      >
                        <option value="Preserve">Preserve cue IDs</option>
                        <option value="AutoRenumber">
                          Auto-renumber after reorder
                        </option>
                        <option value="Prompt">Prompt each time</option>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="Go to cue after reorder"
                    description="What a saved Go to cue lands on after cues are inserted or reordered in its sequence."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={gotoCueFollows()}
                        onChange={(e) =>
                          setGotoCueFollows(
                            e.currentTarget.value as GotoCueFollows,
                          )
                        }
                      >
                        <option value="Cue">The same cue</option>
                        <option value="Position">
                          The cue now in its position
                        </option>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="Timing display units"
                    description="Unit for editable times such as fades and delays. Auto picks a compact unit for each value."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={timeDisplayPreference()}
                        onChange={(e) =>
                          setTimeDisplayPreference(
                            e.currentTarget.value as TimeDisplayPreference,
                          )
                        }
                      >
                        <option value="Auto">Auto</option>
                        <option value="Seconds">Seconds</option>
                        <option value="Milliseconds">Milliseconds</option>
                        <option value="Bpm">BPM</option>
                        <option value="Hertz">Hz</option>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                </SettingsSection>

                <SettingsSection title="Timeline">
                  <Show when={capabilities()?.runtime_mode !== "EmbeddedDemo"}>
                    <SettingsRow
                      label="Beat detection model"
                      labelControl={false}
                      description={
                        <span role="status">
                          <Show
                            when={modelDownload.status()?.phase === "ready"}
                            fallback={
                              !modelDownload.status() ||
                              ["unchecked", "checking"].includes(
                                modelDownload.status()!.phase,
                              )
                                ? "Checking beat detection model…"
                                : modelDownload.status()?.phase === "deleting"
                                  ? "Deleting beat detection model…"
                                  : "The optional Beat This model will enable offline and automatic beatgrid detection."
                            }
                          >
                            <span class="text-[var(--accent)]">Beat This</span>{" "}
                            ·{" "}
                            {(
                              (modelDownload.status()?.total_bytes ?? 0) /
                              1000000
                            ).toFixed(1)}{" "}
                            MB · Installed and available offline
                          </Show>
                        </span>
                      }
                      details={
                        modelDownload.error() ? (
                          <p role="alert" class="text-xs text-red-400">
                            {modelDownload.error()}
                          </p>
                        ) : undefined
                      }
                    >
                      {() => (
                        <Show
                          when={modelDownload.status()?.phase === "ready"}
                          fallback={
                            <Button
                              size="compact"
                              disabled={
                                modelDownload.busy() ||
                                !modelDownload.status() ||
                                ["unchecked", "checking", "deleting"].includes(
                                  modelDownload.status()!.phase,
                                )
                              }
                              onClick={() => modelDownload.request()}
                            >
                              <CloudArrowDownIcon class="size-4" aria-hidden />
                              Download
                            </Button>
                          }
                        >
                          <Button
                            size="compact"
                            disabled={modelDownload.busy()}
                            onClick={() => void modelDownload.remove()}
                          >
                            Delete model
                          </Button>
                        </Show>
                      )}
                    </SettingsRow>
                  </Show>
                  <SettingsRow
                    label="Insert and paste position"
                    description="Where new and pasted timeline items land."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={timelinePlacementPreference()}
                        onChange={(e) =>
                          setTimelinePlacementPreference(
                            e.currentTarget
                              .value as TimelinePlacementPreference,
                          )
                        }
                      >
                        <option value="Playhead">Playhead</option>
                        <option value="Cursor">Cursor</option>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                </SettingsSection>
              </TabPane>

              <TabPane tab="network">
                <SettingsSection title="Network">
                  <SettingsRow
                    label="Interface"
                    setting={NETWORK_INTERFACE_SETTING}
                    description={
                      <>
                        <p>
                          {configuredInterfaceDescription(
                            networkInterfaceStatus(),
                            ioSettings().network_interface,
                          )}
                        </p>
                        <p>
                          System default interface:{" "}
                          {formatNetworkInterface(
                            networkInterfaceStatus().default_interface,
                          )}
                        </p>
                      </>
                    }
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={ioSettings().network_interface ?? ""}
                        onChange={(e) =>
                          setNetworkInterface(e.currentTarget.value || null)
                        }
                      >
                        <option value="">
                          {systemDefaultLabel(networkInterfaceStatus())}
                        </option>
                        <Show when={missingNetworkInterface()}>
                          {(name) => (
                            <option value={name()}>
                              {name()} (unavailable)
                            </option>
                          )}
                        </Show>
                        <For each={networkInterfaces()}>
                          {(iface) => (
                            <option value={iface.name}>
                              {iface.name} ({iface.addresses.join(", ")})
                            </option>
                          )}
                        </For>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                </SettingsSection>
                <SettingsSection title="Output">
                  <SettingsRow
                    label="DMX output rate (Hz)"
                    description="Art-Net and sACN packets sent per universe each second. Wired DMX512 refreshes at most 44 times per second."
                  >
                    {(field) => (
                      <Input
                        ref={dmxOutputRateInput}
                        id={field.id}
                        aria-describedby={field.describedBy}
                        type="number"
                        min="1"
                        max="60"
                        step="1"
                        value={ioSettings().dmx_output_rate_hz}
                        onChange={(e) =>
                          void setDmxOutputRate(e.currentTarget.valueAsNumber)
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="Art-Net sync"
                    description="Sends ArtSync after each round of universes, so nodes that support it update all their outputs at once. Nodes without sync support ignore it."
                  >
                    {(field) => (
                      <ToggleSwitch
                        id={field.id}
                        describedBy={field.describedBy}
                        ariaLabel="Art-Net sync"
                        layout="switch-only"
                        checked={ioSettings().artnet_sync_enabled ?? false}
                        onChange={setArtNetSyncEnabled}
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="sACN sync"
                    description="Uses E1.31 universe synchronization, so receivers that support it update all their universes at once. Receivers that support sync hold new data until the sync packet arrives."
                  >
                    {(field) => (
                      <ToggleSwitch
                        id={field.id}
                        describedBy={field.describedBy}
                        ariaLabel="sACN sync"
                        layout="switch-only"
                        checked={ioSettings().sacn_sync_enabled ?? false}
                        onChange={setSacnSyncEnabled}
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="sACN sync universe"
                    description="Universe the sync packets are sent on. Receivers join it on their own."
                  >
                    {(field) => (
                      <Input
                        ref={sacnSyncUniverseInput}
                        id={field.id}
                        aria-describedby={field.describedBy}
                        type="number"
                        min="1"
                        max="63999"
                        step="1"
                        disabled={!ioSettings().sacn_sync_enabled}
                        value={ioSettings().sacn_sync_universe}
                        onChange={(e) =>
                          void setSacnSyncUniverse(
                            e.currentTarget.valueAsNumber,
                          )
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="sACN priority"
                    description="Receivers follow the source with the highest priority. A backup server sends one step lower."
                  >
                    {(field) => (
                      <Input
                        ref={sacnPriorityInput}
                        id={field.id}
                        aria-describedby={field.describedBy}
                        type="number"
                        min="1"
                        max="200"
                        step="1"
                        value={ioSettings().sacn_priority}
                        onChange={(e) =>
                          void setSacnPriority(e.currentTarget.valueAsNumber)
                        }
                        data-testid="settings-sacn-priority"
                      />
                    )}
                  </SettingsRow>
                </SettingsSection>
                <SettingsSection title="Input">
                  <SettingsRow
                    label="Input visibility"
                    description="All detected also lists local loopback frames, such as Nightfall's own output."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={inputUniverseVisibilityMode()}
                        onChange={(e) =>
                          setInputUniverseVisibilityMode(
                            e.currentTarget
                              .value as InputUniverseVisibilityMode,
                          )
                        }
                      >
                        <option value="ExternalOnly">External only</option>
                        <option value="AllDetected">All detected</option>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="Input signal loss policy"
                    description="What input channels do when their source stops sending."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={inputSignalLossPolicy().type}
                        onChange={(e) =>
                          setInputSignalLossPolicyType(
                            e.currentTarget.value as
                              | "Hold"
                              | "ClearAfterTimeout",
                          )
                        }
                      >
                        <option value="Hold">Hold last values</option>
                        <option value="ClearAfterTimeout">
                          Clear after timeout
                        </option>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="Input stale timeout (ms)"
                    description="How long an input can go quiet before it counts as lost."
                  >
                    {(field) => (
                      <Input
                        id={field.id}
                        aria-describedby={field.describedBy}
                        type="number"
                        min="0"
                        step="100"
                        value={inputSignalLossTimeoutMs()}
                        onChange={(e) =>
                          setInputSignalLossTimeout(
                            e.currentTarget.valueAsNumber,
                          )
                        }
                      />
                    )}
                  </SettingsRow>
                </SettingsSection>
                <SettingsSection title="UI updates">
                  <SettingsRow
                    label="Send only changed parameters (recommended)"
                    description="Sending every parameter in full each frame may be more reliable, but uses more network bandwidth and processing power."
                  >
                    {(field) => (
                      <ToggleSwitch
                        id={field.id}
                        describedBy={field.describedBy}
                        ariaLabel="Send only changed parameters (recommended)"
                        layout="switch-only"
                        checked={!settings().parameterStream.keyframes_only}
                        onChange={(enabled) =>
                          setParameterKeyframesOnly(!enabled)
                        }
                      />
                    )}
                  </SettingsRow>
                </SettingsSection>
              </TabPane>

              <TabPane tab="visualizer">
                <SettingsSection
                  title="Visualizer"
                  footer="Tool mode, grid, emitter debug, and snap-point toggles are available in the visualizer toolbar."
                >
                  <SettingsRow
                    label="Highlight selection"
                    description="Outlines selected fixtures in the 3D view."
                  >
                    {(field) => (
                      <ToggleSwitch
                        id={field.id}
                        describedBy={field.describedBy}
                        ariaLabel="Highlight selection"
                        layout="switch-only"
                        checked={highlightSelection()}
                        onChange={(enabled) =>
                          setStoreAction(
                            visualizerHighlightSelection,
                            "Set Visualizer Highlight Selection",
                            enabled,
                          )
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="Show current orbit target"
                    description="Marks the point the camera orbits around."
                  >
                    {(field) => (
                      <ToggleSwitch
                        id={field.id}
                        describedBy={field.describedBy}
                        ariaLabel="Show current orbit target"
                        layout="switch-only"
                        checked={showOrbitTargetIndicator()}
                        onChange={(enabled) =>
                          setStoreAction(
                            visualizerShowOrbitTargetIndicator,
                            "Set Visualizer Orbit Target Indicator",
                            enabled,
                          )
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label={`Darkness (${darkness()}%)`}
                    labelControl={false}
                    description="Lower for a visible rig; higher for a dark stage. Fixture brightness is unchanged."
                  >
                    {(field) => (
                      <RangeSlider
                        value={darkness()}
                        ariaLabel="Darkness"
                        describedBy={field.describedBy}
                        showPips={false}
                        showInputs={false}
                        containerClass="w-56"
                        onChange={(value) =>
                          setStoreAction(
                            visualizerDarkness,
                            "Set Visualizer Darkness",
                            value,
                          )
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label={`Exposure (${formatExposure(look().exposureEv)})`}
                    labelControl={false}
                    description="Brightens or darkens the whole image. Each stop doubles or halves it."
                  >
                    {(field) => (
                      <RangeSlider
                        value={look().exposureEv}
                        min={VISUALIZER_LOOK_LIMITS.exposureEv.min}
                        max={VISUALIZER_LOOK_LIMITS.exposureEv.max}
                        step={0.1}
                        format={formatExposure}
                        detents={[DEFAULT_VISUALIZER_LOOK.exposureEv]}
                        ariaLabel="Exposure"
                        describedBy={field.describedBy}
                        showPips={false}
                        showInputs={false}
                        containerClass="w-56"
                        onChange={(value) =>
                          setLookValue("exposureEv", value, "Exposure")
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label={`Haze (${formatPercent(look().haze)})`}
                    labelControl={false}
                    description="How strongly beams show in the air. At 0% only lit surfaces and lenses remain."
                  >
                    {(field) => (
                      <RangeSlider
                        value={look().haze * 100}
                        max={VISUALIZER_LOOK_LIMITS.haze.max * 100}
                        detents={[DEFAULT_VISUALIZER_LOOK.haze * 100]}
                        ariaLabel="Haze"
                        describedBy={field.describedBy}
                        showPips={false}
                        showInputs={false}
                        containerClass="w-56"
                        onChange={(value) =>
                          setLookValue("haze", value / 100, "Haze")
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label={`Haze variation (${formatPercent(look().hazeVariation)})`}
                    labelControl={false}
                    description="How uneven the haze is. At 0% it is perfectly smooth; higher values add drifting clouds."
                  >
                    {(field) => (
                      <RangeSlider
                        value={look().hazeVariation * 100}
                        max={VISUALIZER_LOOK_LIMITS.hazeVariation.max * 100}
                        detents={[DEFAULT_VISUALIZER_LOOK.hazeVariation * 100]}
                        ariaLabel="Haze variation"
                        describedBy={field.describedBy}
                        showPips={false}
                        showInputs={false}
                        containerClass="w-56"
                        onChange={(value) =>
                          setLookValue(
                            "hazeVariation",
                            value / 100,
                            "Haze Variation",
                          )
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label={`Glow (${formatPercent(look().bloom)})`}
                    labelControl={false}
                    description="The soft halo around bright lenses and beams."
                  >
                    {(field) => (
                      <RangeSlider
                        value={look().bloom * 100}
                        max={VISUALIZER_LOOK_LIMITS.bloom.max * 100}
                        detents={[DEFAULT_VISUALIZER_LOOK.bloom * 100]}
                        ariaLabel="Glow"
                        describedBy={field.describedBy}
                        showPips={false}
                        showInputs={false}
                        containerClass="w-56"
                        onChange={(value) =>
                          setLookValue("bloom", value / 100, "Glow")
                        }
                      />
                    )}
                  </SettingsRow>
                  <SettingsRow
                    label="Rotation mode"
                    description="Camera-locked orbits the current target; Center-locked orbits the world origin."
                  >
                    {(field) => (
                      <NativeSelect
                        id={field.id}
                        aria-describedby={field.describedBy}
                        value={rotationMode()}
                        onInput={(e) =>
                          setStoreAction(
                            visualizerCameraRotationMode,
                            "Set Visualizer Camera Rotation Mode",
                            e.currentTarget
                              .value as VisualizerCameraRotationMode,
                          )
                        }
                      >
                        <For each={ROTATION_MODE_OPTIONS}>
                          {(option) => (
                            <option value={option.value}>{option.label}</option>
                          )}
                        </For>
                      </NativeSelect>
                    )}
                  </SettingsRow>
                </SettingsSection>
              </TabPane>
            </DialogBody>
          )}
        </SidebarTabs>
      </Dialog>
      {modelDownload.dialog()}
    </SettingsSearchRoot>
  );
}
