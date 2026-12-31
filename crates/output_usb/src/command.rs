// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Command that binds a saved USB DMX output to an attached adapter.

use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_io::prelude::IoRuntimeSettings;
use serde::{Deserialize, Serialize};

use crate::{
    AvailableUsbDmxDevices,
    targets::{UsbDmxDeviceAssignment, UsbDmxTargetStates, UsbDmxTargetStatus},
};

/// Commands that bind USB DMX outputs to the adapters attached right now.
#[derive(Debug, Clone, Serialize, Deserialize, EnginePayload)]
#[typeshare::typeshare]
#[serde(tag = "type", content = "data")]
#[serde(deny_unknown_fields)]
pub enum UsbDmxCommand {
    /// Point one USB output at an attached adapter, saving the port the adapter is on now.
    AssignDevice(UsbDmxDeviceAssignment),
}

impl IngressCommand for UsbDmxCommand {}

/// Applies USB DMX commands to the showfile's USB outputs and finishes each command.
pub(crate) fn handle_usb_dmx_commands(
    mut commands: MessageReader<CommandEnvelope<UsbDmxCommand>>,
    inventory: Res<AvailableUsbDmxDevices>,
    mut states: ResMut<UsbDmxTargetStates>,
    mut settings: ResMut<IoRuntimeSettings>,
    mut responder: CommandResponder,
) {
    for envelope in commands.read() {
        let response = match &envelope.command {
            UsbDmxCommand::AssignDevice(assignment) => {
                match assign_device(assignment, &inventory, &mut states, &settings) {
                    Ok(updated) => {
                        settings.usb_dmx_outputs = updated;
                        responder.succeed(envelope.command_id)
                    }
                    Err(error) => responder.fail(envelope.command_id, error),
                }
            }
        };
        if let Err(error) = response {
            tracing::error!(
                command_id = %envelope.command_id,
                %error,
                "usb_dmx_command_completion_failed"
            );
        }
    }
}

/// Applies only a choice still offered to this output. Old notifications must not
/// reassign an adapter once an operator or a new inventory has resolved the choice.
fn assign_device(
    assignment: &UsbDmxDeviceAssignment,
    inventory: &AvailableUsbDmxDevices,
    states: &mut UsbDmxTargetStates,
    settings: &IoRuntimeSettings,
) -> Result<nightfall_io::prelude::UsbDmxOutputTargets, CommandError> {
    let Some((device, &attachment)) = inventory
        .devices
        .iter()
        .find(|device| device.id == assignment.device)
        .zip(inventory.attachments.get(&assignment.device))
    else {
        return Err(CommandError::new(
            "usb_dmx.device_not_attached",
            "That USB DMX adapter is no longer attached",
        ));
    };
    let mut targets = settings.usb_dmx_outputs.sanitized();
    let Some(index) = targets
        .targets
        .iter()
        .position(|target| target.id == assignment.target)
    else {
        return Err(CommandError::new(
            "usb_dmx.unknown_target",
            format!("There is no USB output named {}", assignment.target),
        ));
    };
    if states.states.iter().any(|state| {
        state.target != assignment.target && state.status.output_device() == Some(&device.id)
    }) {
        return Err(CommandError::new(
            "usb_dmx.device_in_use",
            "Another USB output already uses that adapter",
        ));
    }
    let offered = match states.status(&assignment.target) {
        Some(UsbDmxTargetStatus::ChoosePort { devices }) => devices.contains(&device.id),
        Some(
            UsbDmxTargetStatus::NeedsChoice { device: choice }
            | UsbDmxTargetStatus::Moved { device: choice },
        ) => choice == &device.id,
        _ => false,
    };
    if !offered {
        return Err(CommandError::new(
            "usb_dmx.assignment_changed",
            "The USB DMX assignments have changed. Check the current adapters in I/O Transports.",
        ));
    }
    // A free port can still be another twin's saved hint. Swap hints to keep both
    // selectors unique without disturbing a live assignment on a different port.
    if let Some(other) = targets
        .targets
        .iter()
        .position(|target| target.id != assignment.target && target.device == device.id)
    {
        targets.targets[other].device = targets.targets[index].device.clone();
        targets.targets[other].device_label = targets.targets[index].device_label.clone();
        let other = &targets.targets[other];
        if let Some(&id) = states
            .status(&other.id)
            .and_then(UsbDmxTargetStatus::output_device)
            .and_then(|selector| inventory.attachments.get(selector))
        {
            states.confirm(&other.id, &other.device, id);
        }
    }
    let target = &mut targets.targets[index];
    target.device = device.id.clone();
    target.device_label = Some(device.friendly_name());
    states.confirm(&target.id, &target.device, attachment);
    *states = states.reconcile(&targets.targets, inventory);
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use nightfall_io::prelude::{
        UDMX_PRODUCT_ID, UDMX_VENDOR_ID, UsbDmxDeviceInfo, UsbDmxOutputTarget, UsbDmxOutputTargets,
    };

    use super::*;

    /// Builds attached uDMX info with serial `0001` on port `20:<port>`.
    fn twin(port: &str) -> UsbDmxDeviceInfo {
        UsbDmxDeviceInfo {
            id: format!("id-16c0:05dc,serial-0001,port-20:{port}"),
            label: "Anyma uDMX".to_string(),
            vendor_id: UDMX_VENDOR_ID,
            product_id: UDMX_PRODUCT_ID,
            manufacturer: Some("Anyma".to_string()),
            product: Some("uDMX".to_string()),
            serial_number: Some("0001".to_string()),
            location: Some(format!("bus 20 port {port}")),
        }
    }

    /// Builds settings with outputs `left` and `right` saved for twins on ports 1 and 2.
    fn settings() -> IoRuntimeSettings {
        let target = |id: &str, port: &str| UsbDmxOutputTarget {
            id: id.to_string(),
            device: format!("id-16c0:05dc,serial-0001,port-20:{port}"),
            device_label: None,
        };
        IoRuntimeSettings {
            usb_dmx_outputs: UsbDmxOutputTargets {
                targets: vec![target("left", "1"), target("right", "2")],
            },
            ..Default::default()
        }
    }

    /// Resolves the outputs in [`settings`] against `devices`.
    fn states(devices: &[UsbDmxDeviceInfo]) -> UsbDmxTargetStates {
        UsbDmxTargetStates::resolve(&settings().usb_dmx_outputs.targets, devices)
    }

    /// Builds an assignment of `device` to `target`.
    fn assignment(target: &str, device: &UsbDmxDeviceInfo) -> UsbDmxDeviceAssignment {
        UsbDmxDeviceAssignment {
            target: target.to_string(),
            device: device.id.clone(),
        }
    }

    /// Verifies assigning an attached adapter saves its current port and name on the output.
    #[test]
    fn assign_saves_the_adapters_current_port() {
        let device = twin("3");
        let devices = std::slice::from_ref(&device);
        let targets = assign_device(
            &assignment("left", &device),
            &AvailableUsbDmxDevices::fake(devices),
            &mut states(devices),
            &settings(),
        )
        .expect("assignment applies");

        let left = targets.get("left").expect("left output is kept");
        assert_eq!(left.device, device.id);
        assert_eq!(left.device_label.as_deref(), Some("Anyma uDMX"));
        assert_eq!(
            targets.get("right").map(|target| target.device.as_str()),
            Some("id-16c0:05dc,serial-0001,port-20:2")
        );
    }

    /// Verifies adapters that are gone or saved on another output, and unknown outputs, are
    /// refused without changing anything.
    #[test]
    fn assign_refuses_missing_taken_and_unknown() {
        let attached = [twin("2"), twin("3")];
        let inventory = AvailableUsbDmxDevices::fake(&attached);
        let mut current = states(&attached);
        assign_device(
            &assignment("right", &attached[0]),
            &inventory,
            &mut current,
            &settings(),
        )
        .unwrap();
        let mut refused = |assignment: UsbDmxDeviceAssignment| {
            assign_device(&assignment, &inventory, &mut current, &settings())
                .expect_err("assignment is refused")
                .code
        };

        assert_eq!(
            refused(assignment("left", &twin("4"))),
            "usb_dmx.device_not_attached"
        );
        assert_eq!(
            refused(assignment("left", &attached[0])),
            "usb_dmx.device_in_use"
        );
        assert_eq!(
            refused(assignment("spare", &attached[1])),
            "usb_dmx.unknown_target"
        );
    }

    /// A manual choice can cross saved ports and still preserve both output IDs.
    #[test]
    fn choosing_the_other_saved_port_assigns_the_last_twin_too() {
        let twins = [twin("1"), twin("2")];
        let inventory = AvailableUsbDmxDevices::fake(&twins);
        let mut current = states(&twins);
        let saved = assign_device(
            &assignment("left", &twins[1]),
            &inventory,
            &mut current,
            &settings(),
        )
        .unwrap();
        assert_eq!(saved.sanitized().get("right").unwrap().device, twins[0].id);
        for (target, device) in [("left", &twins[1]), ("right", &twins[0])] {
            assert_eq!(
                current.status(target).unwrap().output_device(),
                Some(device.id.as_str())
            );
        }
    }

    /// A late click must not undo the operator's more recent assignment.
    #[test]
    fn stale_choice_cannot_replace_a_live_assignment() {
        let devices = [twin("1"), twin("2"), twin("3")];
        let inventory = AvailableUsbDmxDevices::fake(&devices);
        let mut current = states(&devices);
        let mut settings = settings();
        settings.usb_dmx_outputs = assign_device(
            &assignment("left", &devices[0]),
            &inventory,
            &mut current,
            &settings,
        )
        .unwrap();
        let error = assign_device(
            &assignment("left", &devices[1]),
            &inventory,
            &mut current,
            &settings,
        )
        .expect_err("left already has a live assignment");
        assert_eq!(error.code, "usb_dmx.assignment_changed");
        assert_eq!(
            current.status("left").unwrap().output_device(),
            Some(devices[0].id.as_str())
        );
    }

    /// Verifies an adapter another output follows to a new port is refused, so assigning it
    /// elsewhere never silently stops that output.
    #[test]
    fn assign_refuses_adapter_another_output_follows() {
        let moved = UsbDmxDeviceInfo {
            id: "id-16c0:05dc,serial-0002,port-20:4".to_string(),
            serial_number: Some("0002".to_string()),
            ..twin("4")
        };
        let mut settings = settings();
        settings.usb_dmx_outputs.targets.push(UsbDmxOutputTarget {
            id: "stage".to_string(),
            device: "id-16c0:05dc,serial-0002,port-20:1".to_string(),
            device_label: None,
        });
        let devices = std::slice::from_ref(&moved);
        let mut states = UsbDmxTargetStates::resolve(&settings.usb_dmx_outputs.targets, devices);

        let error = assign_device(
            &assignment("left", &moved),
            &AvailableUsbDmxDevices::fake(devices),
            &mut states,
            &settings,
        )
        .expect_err("a followed adapter is refused");
        assert_eq!(error.code, "usb_dmx.device_in_use");
    }
}
