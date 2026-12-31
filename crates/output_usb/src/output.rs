// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Hands the composed USB DMX frames to the process-lifetime output worker.

use bevy_ecs::prelude::*;
use nightfall_fixtures::prelude::*;
use nightfall_io::prelude::*;

use crate::{UsbDmxOutputClient, UsbDmxTargetStates};

/// USB DMX has no source priority, so standby must never send alongside the primary.
#[derive(bevy_ecs::system::SystemParam)]
pub(crate) struct UsbOutputPolicy<'w> {
    settings: Res<'w, IoRuntimeSettings>,
    transport_policy: Option<Res<'w, TransportRuntimePolicy>>,
    standby: Option<Res<'w, DmxOutputStandby>>,
}

impl UsbOutputPolicy<'_> {
    /// Combines the show's settings with process and redundancy policy.
    fn enabled(&self) -> bool {
        self.transport_policy
            .as_deref()
            .map_or(self.settings.usb_output_enabled, |policy| {
                policy.usb_output_enabled(&self.settings)
            })
            && self
                .standby
                .as_deref()
                .is_none_or(|standby| standby.allows_unprioritized_output())
    }
}

/// Revoke continuous refresh even on updates that skip rendering.
pub(crate) fn suspend_disabled_output(client: Res<UsbDmxOutputClient>, policy: UsbOutputPolicy) {
    if !policy.enabled() {
        client.publish(Vec::new());
    }
}

/// Publishes every composed USB DMX wire frame for its selected device.
///
/// Frames come from [`OutputDmxFrames`], which already combines routed console windows,
/// direct fixture output, and input passthrough for each USB device. Each frame goes to the
/// adapter [`UsbDmxTargetStates`] resolved its saved selector to, and nothing is published for
/// an output whose adapter is missing or still to be chosen. The output worker writes
/// whatever was published last on the shared tick grid, sending each device only the channels
/// that changed. While USB output is disabled, or this node is a standby backup, nothing is
/// published, so devices keep their last values.
pub(crate) fn output(
    usb_client: Option<Res<UsbDmxOutputClient>>,
    mut last_effective_output_enabled: Local<Option<bool>>,
    policy: UsbOutputPolicy,
    frames: Res<OutputDmxFrames>,
    target_states: Res<UsbDmxTargetStates>,
) {
    let usb_output_enabled = policy.enabled();
    if *last_effective_output_enabled != Some(usb_output_enabled) {
        if !usb_output_enabled {
            tracing::info!("USB DMX output is disabled by effective USB output state");
        }
        *last_effective_output_enabled = Some(usb_output_enabled);
    }
    let Some(usb_client) = usb_client else {
        return;
    };
    if !usb_output_enabled {
        usb_client.publish(Vec::new());
        return;
    }

    usb_client.publish(
        frames
            .iter()
            .filter_map(|frame| {
                let OutputTransport::Usb { device } = &frame.transport else {
                    return None;
                };
                Some((target_states.output_attachment(device)?, frame.channels))
            })
            .collect(),
    );
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use bevy_app::App;
    use nightfall_dmx::prelude::MAX_CHANNELS_PER_UNIVERSE;

    use super::*;
    use crate::AvailableUsbDmxDevices;
    use crate::service::UsbDmxFrame;
    use crate::targets::test_support::{target, udmx_device};

    /// Builds a composed frame whose first channel holds `first`.
    fn frame(transport: OutputTransport, first: u8) -> OutputDmxFrame {
        let mut channels = [0u8; MAX_CHANNELS_PER_UNIVERSE];
        channels[0] = first;
        OutputDmxFrame {
            transport,
            universe: 1,
            channels,
        }
    }

    /// Runs one output pass with the supplied transport policy and adapter assignments.
    fn submit_frames(
        settings: IoRuntimeSettings,
        frames: Vec<OutputDmxFrame>,
        standby: DmxOutputStandby,
        target_states: UsbDmxTargetStates,
    ) -> Vec<UsbDmxFrame> {
        let mut app = App::new();
        let client = UsbDmxOutputClient::default();
        client.activate();
        app.insert_resource(client.clone());
        app.insert_resource(settings);
        app.insert_resource(standby);
        app.insert_resource(target_states);
        app.init_resource::<OutputDmxFrames>();
        app.world_mut()
            .resource_mut::<OutputDmxFrames>()
            .set(frames);

        app.add_systems(bevy_app::Update, output);
        app.update();

        client.published().as_ref().clone()
    }

    /// Verifies distinct USB transports publish frames for their selected devices and frames
    /// composed for other transports are ignored.
    #[test]
    fn output_routes_each_usb_transport_to_its_selected_device() {
        let devices = [udmx_device("1.2"), udmx_device("1.3")];
        let targets = [target("left", "1.2"), target("right", "1.3")];
        let inventory = AvailableUsbDmxDevices::fake(&devices);
        let mut states = UsbDmxTargetStates::default();
        states.confirm(
            "left",
            &targets[0].device,
            inventory.attachments[&devices[0].id],
        );
        let sent = submit_frames(
            IoRuntimeSettings::default(),
            vec![
                frame(targets[0].output_transport(), 11),
                frame(targets[1].output_transport(), 22),
                frame(
                    OutputTransport::Sacn {
                        mode: SacnDelivery::Multicast,
                    },
                    33,
                ),
            ],
            DmxOutputStandby(false),
            states.reconcile(&targets, &inventory),
        );

        assert_eq!(sent.len(), 2);
        let sent_by_device = sent
            .iter()
            .map(|frame| (frame.binding.attachment, frame.data[0]))
            .collect::<HashMap<_, _>>();
        assert_eq!(sent_by_device[&inventory.attachments[&devices[0].id]], 11);
        assert_eq!(sent_by_device[&inventory.attachments[&devices[1].id]], 22);
    }

    /// Verifies disabled USB output publishes nothing for the USB DMX worker.
    #[test]
    fn output_does_not_send_when_usb_output_is_disabled() {
        let target = target("left", "1");
        let sent = submit_frames(
            IoRuntimeSettings {
                usb_output_enabled: false,
                ..Default::default()
            },
            vec![frame(target.output_transport(), 42)],
            DmxOutputStandby(false),
            UsbDmxTargetStates::resolve(&[target], &[udmx_device("1")]),
        );

        assert!(sent.is_empty());
    }

    /// A standby change can happen on an input-only update with no render pass.
    #[test]
    fn standby_revokes_a_copied_frame_without_rendering() {
        let client = UsbDmxOutputClient::default();
        client.activate();
        let frame = UsbDmxFrame::test([42; MAX_CHANNELS_PER_UNIVERSE]);
        client.publish(vec![(frame.binding.attachment, frame.data)]);
        let pending = client.published();
        let mut app = App::new();
        app.insert_resource(client.clone())
            .init_resource::<IoRuntimeSettings>()
            .insert_resource(DmxOutputStandby(true))
            .add_systems(bevy_app::PostUpdate, suspend_disabled_output);
        app.update();
        assert!(!pending[0].binding.is_live());
        assert!(client.published().is_empty());
    }

    /// Verifies a standby backup keeps USB DMX silent, since USB DMX has no priority to let the
    /// primary win.
    #[test]
    fn output_does_not_send_on_a_standby_backup() {
        let target = target("left", "1");
        let sent = submit_frames(
            IoRuntimeSettings::default(),
            vec![frame(target.output_transport(), 42)],
            DmxOutputStandby(true),
            UsbDmxTargetStates::resolve(&[target], &[udmx_device("1")]),
        );

        assert!(sent.is_empty());
    }

    /// Verifies frames go to the adapter each saved selector resolved to, and outputs whose
    /// adapter must still be chosen publish nothing.
    #[test]
    fn output_sends_to_resolved_adapters_only() {
        let moved = UsbDmxDeviceInfo {
            id: "id-16c0:05dc,serial-0002,port-20:4".to_string(),
            serial_number: Some("0002".to_string()),
            ..udmx_device("4")
        };
        let targets = vec![
            target("left", "1"),
            target("right", "2"),
            UsbDmxOutputTarget {
                id: "spare".to_string(),
                device: "id-16c0:05dc,serial-0002,port-20:1".to_string(),
                device_label: None,
            },
        ];
        let inventory = AvailableUsbDmxDevices::fake(&[udmx_device("3"), moved.clone()]);
        let states = UsbDmxTargetStates::default().reconcile(&targets, &inventory);
        let frames = targets
            .iter()
            .enumerate()
            .map(|(index, target)| frame(target.output_transport(), index as u8))
            .collect();

        let sent = submit_frames(
            IoRuntimeSettings::default(),
            frames,
            DmxOutputStandby(false),
            states,
        );

        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].binding.attachment, inventory.attachments[&moved.id]);
        assert_eq!(
            sent[0].data,
            frame(targets[2].output_transport(), 2).channels
        );
    }
}
