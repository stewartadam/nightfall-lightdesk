// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The compatible USB DMX devices the host can see, and their client feed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_io::prelude::UsbDmxDeviceInfo;
use serde::Serialize;

use crate::targets::UsbDmxTargetState;

/// Identifies one observed attachment across engine worlds and worker restarts.
/// Only the service issues these IDs. They never appear in showfiles or client messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AttachmentId(u64);

impl AttachmentId {
    /// Allocates a fresh ID even when a replacement reuses the same OS device ID.
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The full device list and the unique physical attachments eligible for output in this snapshot.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct AvailableUsbDmxDevices {
    /// Compatible devices in client display order, including ambiguous selectors.
    pub devices: Vec<UsbDmxDeviceInfo>,
    /// Only selectors that identify exactly one physical adapter can receive frames.
    pub(crate) attachments: HashMap<String, AttachmentId>,
}

impl AvailableUsbDmxDevices {
    /// Returns the device and its live attachment only for an unambiguous selector.
    pub(crate) fn attached(&self, selector: &str) -> Option<(&UsbDmxDeviceInfo, AttachmentId)> {
        let &attachment = self.attachments.get(selector)?;
        let device = self.devices.iter().find(|device| device.id == selector)?;
        Some((device, attachment))
    }
}

/// Latest service snapshot for one engine world. Intermediate updates can be skipped because
/// every reattachment gets a new ID, even when the public device list looks identical.
#[derive(Resource)]
pub(crate) struct UsbInventoryUpdates(pub tokio::sync::watch::Receiver<AvailableUsbDmxDevices>);

/// Copies the device list and its attachment IDs together before targets resolve.
pub(crate) fn refresh_available_usb_dmx_devices(
    mut devices: ResMut<AvailableUsbDmxDevices>,
    mut updates: ResMut<UsbInventoryUpdates>,
) {
    if updates.0.has_changed().unwrap_or(false) {
        devices.set_if_neq(updates.0.borrow_and_update().clone());
    }
}

/// USB DMX device messages sent to clients.
#[derive(Serialize)]
#[serde(tag = "type", content = "data")]
#[typeshare::typeshare]
pub(crate) enum UsbDmxWsMessage<'a> {
    /// Compatible USB DMX devices currently visible to the host.
    AvailableUsbDmxDevices(&'a [UsbDmxDeviceInfo]),
    /// Each saved USB output's status against the attached adapters.
    UsbDmxTargetStates(&'a [UsbDmxTargetState]),
}

impl ResourceFeed for AvailableUsbDmxDevices {
    /// Publishes the compatible USB DMX devices, refreshed on hotplug.
    fn publish(&self, sink: &ClientEventSink) {
        sink.publish(
            DISCRIMINATOR_NON_DROPPABLE,
            &UsbDmxWsMessage::AvailableUsbDmxDevices(&self.devices),
        );
    }
}

#[cfg(test)]
impl AvailableUsbDmxDevices {
    /// Presents the given adapters as newly attached without enumerating host hardware.
    pub(crate) fn fake(devices: &[UsbDmxDeviceInfo]) -> Self {
        Self {
            devices: devices.to_vec(),
            attachments: devices
                .iter()
                .map(|device| (device.id.clone(), AttachmentId::new()))
                .collect(),
        }
    }
}
