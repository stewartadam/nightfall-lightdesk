// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! DMX output through USB DMX interfaces.
//!
//! A process-lifetime worker writes the composed frame for each USB output target to its
//! device. Each device's USB vendor and product ID pick the protocol that drives it.

#![warn(missing_docs)]

use bevy_app::prelude::*;
use bevy_ecs::prelude::*;
use device_list::refresh_available_usb_dmx_devices;
use nightfall_engine::prelude::*;
use nightfall_io::prelude::{IoRuntimeSettings, IoStateSync, TransportRuntimePolicy};

mod command;
mod device_list;
mod discovery;
mod driver;
mod open_dmx;
mod output;
mod serial_port;
mod service;
mod target_alerts;
mod targets;
mod udmx;
mod usb_pro;

pub use command::UsbDmxCommand;
pub use device_list::AvailableUsbDmxDevices;
pub use targets::{
    UsbDmxDeviceAssignment, UsbDmxTargetState, UsbDmxTargetStates, UsbDmxTargetStatus,
};

/// Prelude for ergonomic imports
pub mod prelude {
    pub use crate::{
        AvailableUsbDmxDevices, OutputUsbDmxPlugin, UsbDmxCommand, UsbDmxDeviceAssignment,
        UsbDmxTargetState, UsbDmxTargetStates, UsbDmxTargetStatus,
    };
}

/// Plugin for adding USB DMX output to the app
pub struct OutputUsbDmxPlugin;

/// Retimes the USB DMX output worker whenever IO settings change, including a showfile load
/// replacing them, so USB devices are written on the same ticks as network DMX output.
fn sync_usb_dmx_output_rate(settings: Res<IoRuntimeSettings>) {
    service::process_usb_dmx_output_service().sync_with_settings(&settings);
}

impl Plugin for OutputUsbDmxPlugin {
    /// Registers the USB DMX output worker, hotplug-driven USB discovery refresh, the device
    /// list and output status feeds, the adapter assignment command, and the alerts for outputs
    /// that need an operator to confirm their adapter.
    fn build(&self, app: &mut App) {
        tracing::debug!("Registering OutputUsbDmxPlugin");
        app.init_resource::<TransportRuntimePolicy>();
        let usb_service = service::process_usb_dmx_output_service();
        let _ = usb_service.ensure_started();
        app.init_resource::<AvailableUsbDmxDevices>();
        app.insert_resource(usb_service.subscribe_inventory());
        app.insert_resource(usb_service.client());
        app.init_resource::<UsbDmxTargetStates>();
        register_client_command::<UsbDmxCommand>(app, Undo::Skipped);
        app.add_systems(
            ApplyCommands,
            command::handle_usb_dmx_commands
                .in_set(EventHandling)
                .before(IoStateSync),
        );
        // Resolve targets against one snapshot for the whole update and render.
        app.add_systems(
            Update,
            refresh_available_usb_dmx_devices.after(CommandApplication),
        );
        app.add_systems(
            Update,
            (
                targets::resolve_usb_dmx_target_states,
                target_alerts::announce_usb_dmx_target_changes,
            )
                .chain()
                .after(refresh_available_usb_dmx_devices),
        );
        app.add_systems(
            Update,
            sync_usb_dmx_output_rate
                .after(CommandApplication)
                .run_if(resource_exists_and_changed::<IoRuntimeSettings>),
        );
        app.add_resource_feed::<AvailableUsbDmxDevices>();
        app.add_resource_feed::<UsbDmxTargetStates>();
        app.add_systems(
            Render,
            output::output
                .after(nightfall_fixtures::output_frames::compose_output_frames)
                .in_set(DmxOutput),
        );
    }
}
