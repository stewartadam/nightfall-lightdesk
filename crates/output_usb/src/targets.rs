// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Resolves saved USB DMX output targets to the adapters attached right now.
//!
//! Keep live assignments first. When multiple outputs share a serial number, a saved port
//! cannot identify a reconnected unit. Only the last unambiguous pair can reconnect unaided.

use std::collections::HashMap;

use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_io::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    AvailableUsbDmxDevices,
    device_list::{AttachmentId, UsbDmxWsMessage},
};

/// How a saved USB DMX output target relates to the adapters attached right now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
pub enum UsbDmxTargetStatus {
    /// The target outputs to the first uDMX interface no other target claims or waits for.
    Auto {
        /// Selector of the uDMX the target outputs to, or `None` when no free uDMX is attached.
        device: Option<String>,
    },
    /// Output goes to the adapter on the saved port.
    Connected {
        /// Selector of the attached adapter.
        device: String,
    },
    /// The saved adapter is on another port and output follows it there.
    Moved {
        /// Selector of the attached adapter on its new port.
        device: String,
    },
    /// The only attached adapter with the saved serial number could belong to this target or to
    /// another one, so output waits until the operator picks which target it drives.
    NeedsChoice {
        /// Selector of the attached adapter waiting for a target.
        device: String,
    },
    /// Several free adapters could drive this target. The operator must choose one.
    ChoosePort {
        /// Physical selectors of the eligible, unassigned adapters.
        devices: Vec<String>,
    },
    /// No attached adapter matches the saved one.
    Missing,
}

impl UsbDmxTargetStatus {
    /// Returns the selector of the attached adapter that receives this target's output, if any.
    pub fn output_device(&self) -> Option<&str> {
        match self {
            Self::Connected { device } | Self::Moved { device } => Some(device),
            Self::Auto { device } => device.as_deref(),
            _ => None,
        }
    }
}

/// A saved USB DMX output target and its status against the attached adapters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct UsbDmxTargetState {
    /// Target identifier.
    pub target: String,
    /// Status against the attached adapters.
    pub status: UsbDmxTargetStatus,
}

/// Binds a saved USB DMX output target to an attached adapter, saving the adapter's current port.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[typeshare::typeshare]
pub struct UsbDmxDeviceAssignment {
    /// Target identifier.
    pub target: String,
    /// Selector of the attached adapter.
    pub device: String,
}

/// Status of every saved USB DMX output target, and where each target's output goes.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct UsbDmxTargetStates {
    /// Target statuses in saved target order.
    pub states: Vec<UsbDmxTargetState>,
    /// Saved selector to target ID and live attachment. Never serialized with the show.
    outputs: HashMap<String, (String, AttachmentId)>,
}

impl UsbDmxTargetStates {
    /// Resolves a cold inventory in tests without a physical USB service.
    #[cfg(test)]
    pub(crate) fn resolve(targets: &[UsbDmxOutputTarget], devices: &[UsbDmxDeviceInfo]) -> Self {
        Self::default().reconcile(targets, &AvailableUsbDmxDevices::fake(devices))
    }

    /// Confirms an operator selection even when the saved port has not changed.
    pub(crate) fn confirm(&mut self, target: &str, selector: &str, attachment: AttachmentId) {
        self.outputs
            .insert(selector.to_string(), (target.to_string(), attachment));
    }

    /// Preserves continuous assignments, then considers only unclaimed adapters.
    pub(crate) fn reconcile(
        &self,
        targets: &[UsbDmxOutputTarget],
        inventory: &AvailableUsbDmxDevices,
    ) -> Self {
        let devices = &inventory.devices;
        let mut free = inventory.attachments.clone();
        let mut resolved = Self::default();
        let mut statuses = HashMap::new();
        let mut groups = HashMap::<String, Vec<&UsbDmxOutputTarget>>::new();
        for target in targets {
            let saved = target.device.trim();
            if saved == DEFAULT_USB_DMX_DEVICE_SELECTOR {
                continue;
            }
            let key = identity(saved);
            groups.entry(key.to_owned()).or_default().push(target);
            if let Some((previous, id)) = self.outputs.get(saved)
                && previous == &target.id
                && let Some(device) = devices
                    .iter()
                    .find(|device| free.get(&device.id) == Some(id))
            {
                free.remove(&device.id);
                statuses.insert(&target.id, connected_status(saved, &device.id));
            }
        }
        for (key, group) in groups {
            let waiting = group
                .iter()
                .copied()
                .filter(|target| !statuses.contains_key(&target.id))
                .collect::<Vec<_>>();
            if waiting.is_empty() {
                continue;
            }
            let candidates = devices
                .iter()
                .filter(|device| free.contains_key(&device.id) && identity(&device.id) == key)
                .map(|device| device.id.clone())
                .collect::<Vec<_>>();
            // Only a single configured target can rely on its saved physical port.
            // With twins, an unplugged pair could have returned in either order.
            if let [target] = waiting.as_slice() {
                let saved = target.device.trim();
                let only = match candidates.as_slice() {
                    [device] => Some(device),
                    _ if group.len() == 1 => candidates.iter().find(|id| id.as_str() == saved),
                    _ => None,
                };
                if let Some(device) = only {
                    free.remove(device);
                    statuses.insert(&target.id, connected_status(saved, device));
                    continue;
                }
            }
            // Reserve every pending choice before the automatic target gets its turn.
            for device in &candidates {
                free.remove(device);
            }
            for target in waiting {
                let status = match candidates.as_slice() {
                    [] => UsbDmxTargetStatus::Missing,
                    [device] => UsbDmxTargetStatus::NeedsChoice {
                        device: device.clone(),
                    },
                    _ => UsbDmxTargetStatus::ChoosePort {
                        devices: candidates.clone(),
                    },
                };
                statuses.insert(&target.id, status);
            }
        }
        for target in targets {
            let saved = target.device.trim();
            let status = statuses.remove(&target.id).unwrap_or_else(|| {
                let device = devices
                    .iter()
                    .find(|device| {
                        device.vendor_id == UDMX_VENDOR_ID
                            && device.product_id == UDMX_PRODUCT_ID
                            && free.contains_key(&device.id)
                    })
                    .map(|device| device.id.clone());
                UsbDmxTargetStatus::Auto { device }
            });
            if let Some(device) = status.output_device() {
                resolved.confirm(&target.id, saved, inventory.attachments[device]);
            }
            resolved.states.push(UsbDmxTargetState {
                target: target.id.clone(),
                status,
            });
        }
        resolved
    }

    /// The render pass uses the attachment we resolved, even if a port is later reused.
    pub(crate) fn output_attachment(&self, saved: &str) -> Option<AttachmentId> {
        self.outputs.get(saved.trim()).map(|(_, id)| *id)
    }

    /// Returns the status of one target.
    pub fn status(&self, target: &str) -> Option<&UsbDmxTargetStatus> {
        self.states
            .iter()
            .find(|state| state.target == target)
            .map(|state| &state.status)
    }
}

/// Recomputes every USB output's adapter status when the saved outputs or the attached adapters
/// change.
pub(crate) fn resolve_usb_dmx_target_states(
    targets: Res<UsbDmxOutputTargets>,
    inventory: Res<AvailableUsbDmxDevices>,
    mut states: ResMut<UsbDmxTargetStates>,
) {
    if !targets.is_changed() && !inventory.is_changed() {
        return;
    }
    let next = states.reconcile(&targets.targets, &inventory);
    states.set_if_neq(next);
}

impl ResourceFeed for UsbDmxTargetStates {
    /// Publishes each saved USB output's adapter status, refreshed when outputs or adapters
    /// change.
    fn publish(&self, sink: &ClientEventSink) {
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &UsbDmxWsMessage::UsbDmxTargetStates(&self.states),
        );
    }
}

/// Returns the USB port named by a selector, such as `02:1` for `...,port-02:1`.
pub fn usb_dmx_selector_port(selector: &str) -> Option<&str> {
    selector
        .split(',')
        .map(str::trim)
        .find_map(|field| field.strip_prefix("port-"))
}

/// Groups a serial-bearing selector by hardware ID and serial, including legacy serial-only
/// selectors. Without a serial the full location is the only identity available.
fn identity(selector: &str) -> &str {
    if selector.contains(",serial-") {
        selector
            .rsplit_once(',')
            .filter(|(_, tail)| tail.starts_with("port-") || tail.starts_with("addr-"))
            .map_or(selector, |(key, _)| key)
    } else {
        selector
    }
}

/// Reports a port change only when the saved selector included a different location.
fn connected_status(saved: &str, device: &str) -> UsbDmxTargetStatus {
    if saved == device || saved == identity(device) {
        UsbDmxTargetStatus::Connected {
            device: device.to_owned(),
        }
    } else {
        UsbDmxTargetStatus::Moved {
            device: device.to_owned(),
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// Builds an attached uDMX identity with serial `0001` on the given port.
    pub(crate) fn udmx_identity(location_key: &str) -> UsbDmxDeviceIdentity<'_> {
        UsbDmxDeviceIdentity {
            vendor_id: UDMX_VENDOR_ID,
            product_id: UDMX_PRODUCT_ID,
            serial_number: Some("0001"),
            location_key: Some(location_key),
            fallback_id: "fallback",
        }
    }

    /// Builds attached uDMX device info with serial `0001` on port `20:<port>`.
    pub(crate) fn udmx_device(port: &str) -> UsbDmxDeviceInfo {
        let location_key = format!("port:20:{port}");
        UsbDmxDeviceInfo {
            id: udmx_identity(&location_key).selector(),
            label: "uDMX".to_string(),
            vendor_id: UDMX_VENDOR_ID,
            product_id: UDMX_PRODUCT_ID,
            manufacturer: None,
            product: None,
            serial_number: Some("0001".to_string()),
            location: Some(format!("bus 20 port {port}")),
        }
    }

    /// Builds a target saved for the uDMX with serial `0001` on port `20:<port>`.
    pub(crate) fn target(id: &str, port: &str) -> UsbDmxOutputTarget {
        UsbDmxOutputTarget {
            id: id.to_string(),
            device: format!("id-16c0:05dc,serial-0001,port-20:{port}"),
            device_label: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{test_support::*, *};

    /// Returns each target's status in saved order.
    fn statuses(
        targets: &[UsbDmxOutputTarget],
        devices: &[UsbDmxDeviceInfo],
    ) -> Vec<UsbDmxTargetStatus> {
        UsbDmxTargetStates::resolve(targets, devices)
            .states
            .into_iter()
            .map(|state| state.status)
            .collect()
    }

    /// Verifies the saved selector names both serial and physical location.
    #[test]
    fn usb_dmx_device_selector_includes_serial_and_location() {
        assert_eq!(
            udmx_identity("port:20:1.2").selector(),
            "id-16c0:05dc,serial-0001,port-20:1.2"
        );
    }

    /// A saved port keeps its adapter even when a clone appears first in the inventory.
    #[test]
    fn saved_port_wins_when_clone_attaches() {
        let targets = [target("left", "1")];
        let devices = [udmx_device("2"), udmx_device("1")];
        let states = UsbDmxTargetStates::resolve(&targets, &devices);

        assert_eq!(
            states.status("left").unwrap().output_device(),
            Some(devices[1].id.as_str())
        );
    }

    /// A serial-only target needs a unique adapter and publishes its full selector.
    #[test]
    fn serial_only_target_requires_a_unique_adapter() {
        let mut saved = target("left", "1");
        saved.device = "id-16c0:05dc,serial-0001".to_string();
        let targets = [saved];
        let devices = [udmx_device("1"), udmx_device("2")];

        let unique = UsbDmxTargetStates::resolve(&targets, &devices[..1]);
        assert_eq!(
            unique.status("left").unwrap().output_device(),
            Some(devices[0].id.as_str())
        );
        let ambiguous = UsbDmxTargetStates::resolve(&targets, &devices);
        assert_eq!(ambiguous.output_attachment(&targets[0].device), None);
    }

    /// Verifies a lone adapter on neither saved port is not handed to whichever twin target was
    /// saved first; both targets wait for the operator to choose.
    #[test]
    fn lone_twin_on_new_port_needs_a_choice() {
        let targets = [target("left", "1"), target("right", "2")];
        let devices = [udmx_device("3")];
        let device = devices[0].id.clone();

        assert_eq!(
            statuses(&targets, &devices),
            vec![
                UsbDmxTargetStatus::NeedsChoice {
                    device: device.clone()
                },
                UsbDmxTargetStatus::NeedsChoice { device },
            ]
        );
        let states = UsbDmxTargetStates::resolve(&targets, &devices);
        assert_eq!(states.output_attachment(&targets[0].device), None);
        assert_eq!(states.output_attachment(&targets[1].device), None);
    }

    /// A saved port cannot settle a choice between two disconnected targets.
    #[test]
    fn saved_port_never_breaks_a_tie_between_configured_twins() {
        let mut targets = [target("left", "1"), target("right", "2")];
        for saved in [
            "id-16c0:05dc,serial-0001",
            "id-16c0:05dc,serial-0001,port-20:1",
        ] {
            targets[0].device = saved.to_owned();
            let devices = [udmx_device("2")];
            assert!(
                statuses(&targets, &devices)
                    .iter()
                    .all(|status| matches!(status, UsbDmxTargetStatus::NeedsChoice { .. }))
            );
        }
    }

    /// A manual choice resolves only one of three targets until just one option remains.
    #[test]
    fn choosing_one_of_three_does_not_guess_the_rest() {
        let targets = [
            target("left", "1"),
            target("middle", "2"),
            target("right", "3"),
        ];
        let inventory =
            AvailableUsbDmxDevices::fake(&[udmx_device("3"), udmx_device("2"), udmx_device("1")]);
        let mut states = UsbDmxTargetStates::default().reconcile(&targets, &inventory);
        assert!(states.outputs.is_empty());
        for (index, id) in [0, 1].into_iter().enumerate() {
            let saved = &targets[id].device;
            states.confirm(&targets[id].id, saved, inventory.attachments[saved]);
            states = states.reconcile(&targets, &inventory);
            assert_eq!(states.outputs.len(), if index == 0 { 1 } else { 3 });
        }
    }

    /// Verifies a unique adapter on a new port is followed and output goes to its new selector.
    #[test]
    fn unique_adapter_on_new_port_moves() {
        let targets = [target("left", "1")];
        let devices = [udmx_device("4")];

        let states = UsbDmxTargetStates::resolve(&targets, &devices);
        assert_eq!(
            states.status("left"),
            Some(&UsbDmxTargetStatus::Moved {
                device: devices[0].id.clone()
            })
        );
        assert!(states.output_attachment(&targets[0].device).is_some());
    }

    /// Verifies the automatic target outputs to the first free uDMX.
    #[test]
    fn default_selector_takes_first_free_udmx() {
        let mut targets = UsbDmxOutputTargets::default().targets;
        targets.push(target("left", "1"));
        let devices = [udmx_device("1"), udmx_device("2")];

        let states = UsbDmxTargetStates::resolve(&targets, &devices);
        assert_eq!(
            states.status("udmx"),
            Some(&UsbDmxTargetStatus::Auto {
                device: Some(devices[1].id.clone())
            })
        );
        assert!(
            states
                .output_attachment(DEFAULT_USB_DMX_DEVICE_SELECTOR)
                .is_some()
        );
    }

    /// Verifies the automatic target leaves alone a twin that saved outputs wait on, so it stays
    /// off until the operator says which output it drives.
    #[test]
    fn default_selector_skips_adapter_waiting_for_a_choice() {
        let mut targets = UsbDmxOutputTargets::default().targets;
        targets.extend([target("left", "1"), target("right", "2")]);

        let states = UsbDmxTargetStates::resolve(&targets, &[udmx_device("3")]);
        assert_eq!(
            states.status("udmx"),
            Some(&UsbDmxTargetStatus::Auto { device: None })
        );
        assert_eq!(
            states.output_attachment(DEFAULT_USB_DMX_DEVICE_SELECTOR),
            None
        );
    }

    /// Verifies the port is read from a saved selector.
    #[test]
    fn selector_port_reads_port_field() {
        assert_eq!(
            usb_dmx_selector_port("id-16c0:05dc,serial-0001,port-20:1.2"),
            Some("20:1.2")
        );
        assert_eq!(usb_dmx_selector_port("id-16c0:05dc,serial-0001"), None);
    }
}
