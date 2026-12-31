// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! sACN DMX output, by multicast or unicast.
//!
//! Each render, the composed frames for every sACN output target are handed to a
//! process-lifetime worker, which sends them on the shared schedule of DMX send times.

#![warn(missing_docs)]

use bevy_app::prelude::*;
use bevy_ecs::prelude::*;
use nightfall_engine::prelude::*;
use nightfall_io::SacnOutputIdentity;
use nightfall_io::prelude::{
    DmxOutputStandby, IoRuntimeSettings, NetworkInterfaceState, TransportRuntimePolicy,
    effective_sacn_priority,
};

pub mod output_sacn;
mod service;

/// Prelude for ergonomic imports
pub mod prelude {
    pub use crate::OutputSacnPlugin;
}

/// Withdraws cached frames before the host waits for the service on a background thread.
pub fn withdraw_output() -> impl FnOnce() + Send + 'static {
    let service = service::process_sacn_output_service();
    service.client().publish(Vec::new());
    move || service.shutdown()
}

fn sync_sacn_output_identity(
    sacn_client: Option<Res<service::SacnOutputClient>>,
    sacn_output_identity: Option<ResMut<SacnOutputIdentity>>,
) {
    let (Some(sacn_client), Some(mut sacn_output_identity)) = (sacn_client, sacn_output_identity)
    else {
        return;
    };
    let source_cid = sacn_client.source_cid();
    if sacn_output_identity.cid != source_cid {
        sacn_output_identity.cid = source_cid;
    }
}

fn sync_sacn_output_binding(
    shutdown: Res<FinalSave>,
    settings: Option<Res<IoRuntimeSettings>>,
    network_interface_state: Option<Res<NetworkInterfaceState>>,
    transport_policy: Option<Res<TransportRuntimePolicy>>,
) {
    let (Some(settings), Some(network_interface_state), Some(transport_policy)) =
        (settings, network_interface_state, transport_policy)
    else {
        return;
    };
    if shutdown.active()
        || (!settings.is_changed()
            && !network_interface_state.is_changed()
            && !shutdown.is_changed())
    {
        return;
    }

    let _ = service::process_sacn_output_service().sync_with_settings(
        &settings,
        &network_interface_state,
        &transport_policy,
    );
}

/// Applies the show's sACN priority, one step lower while this node is a standby backup, to the
/// output worker whenever either changes.
fn sync_sacn_priority(
    sacn_client: Option<Res<service::SacnOutputClient>>,
    settings: Option<Res<IoRuntimeSettings>>,
    standby: Option<Res<DmxOutputStandby>>,
) {
    let (Some(sacn_client), Some(settings)) = (sacn_client, settings) else {
        return;
    };
    let standby_changed = standby.as_ref().is_some_and(|standby| standby.is_changed());
    if !settings.is_changed() && !standby_changed {
        return;
    }
    let standby = standby.map(|standby| *standby).unwrap_or_default();
    let priority = effective_sacn_priority(&settings, standby);
    if sacn_client.priority() != priority {
        tracing::info!(
            priority,
            standby = standby.is_standby(),
            "sACN priority set"
        );
        sacn_client.set_priority(priority);
    }
}

/// Stops the sACN output worker once the app is exiting, while the process is still alive.
///
/// The output service lives in a process-wide static that is never dropped, so without this the
/// process ends with the worker mid-tick and receivers never see the Stream_Terminated packets
/// the sACN source sends when it closes. They then hold the last look until their 2.5 s
/// data-loss timeout.
fn stop_sacn_output_on_exit(mut app_exit: MessageReader<AppExit>) {
    if app_exit.read().last().is_some() {
        service::process_sacn_output_service().shutdown();
    }
}

/// Plugin for adding SACN output to the app
pub struct OutputSacnPlugin {
    /// Whether network output is enabled.
    pub network_output_enabled: bool,
}

impl Default for OutputSacnPlugin {
    fn default() -> Self {
        Self {
            network_output_enabled: true,
        }
    }
}

impl Plugin for OutputSacnPlugin {
    fn build(&self, app: &mut App) {
        tracing::debug!("Registering OutputSacnPlugin");
        app.init_resource::<TransportRuntimePolicy>();
        app.init_resource::<nightfall_io::NetworkStats>();
        output_sacn::register_diagnostics(app);
        let sacn_service = service::process_sacn_output_service();
        let _ = sacn_service.configure_network_output_enabled(self.network_output_enabled);
        let client = sacn_service.client();
        let source_cid = client.source_cid();
        let sacn_output_identity = SacnOutputIdentity { cid: source_cid };

        app.insert_resource(client);
        app.init_resource::<FinalSave>();
        app.insert_resource(sacn_output_identity);
        app.add_systems(Update, sync_sacn_output_identity.in_set(InputHandling));
        // The priority is applied before the worker binds, so a standby node's first packet
        // already carries the lowered priority.
        app.add_systems(
            Update,
            (sync_sacn_priority, sync_sacn_output_binding)
                .chain()
                .after(CommandApplication),
        );
        app.add_systems(Last, stop_sacn_output_on_exit);
        app.add_systems(
            Render,
            output_sacn::output
                .after(nightfall_fixtures::output_frames::compose_output_frames)
                .in_set(DmxOutput),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds an app that runs only the priority sync against a fresh output client.
    fn priority_app(standby: bool) -> (App, service::SacnOutputClient) {
        let client = service::SacnOutputClient::default();
        let mut app = App::new();
        app.insert_resource(client.clone());
        app.insert_resource(IoRuntimeSettings::default());
        app.insert_resource(DmxOutputStandby(standby));
        app.add_systems(Update, sync_sacn_priority);
        (app, client)
    }

    /// The worker follows the show's priority, drops one step while the node is a standby
    /// backup, and returns to the show's priority when the backup takes over.
    #[test]
    fn priority_follows_show_setting_and_standby() {
        let (mut app, client) = priority_app(false);
        app.update();
        assert_eq!(client.priority(), 100);

        app.world_mut()
            .resource_mut::<IoRuntimeSettings>()
            .sacn_priority = 150;
        app.update();
        assert_eq!(client.priority(), 150);

        app.world_mut().resource_mut::<DmxOutputStandby>().0 = true;
        app.update();
        assert_eq!(client.priority(), 149);

        app.world_mut().resource_mut::<DmxOutputStandby>().0 = false;
        app.update();
        assert_eq!(client.priority(), 150);
    }

    /// A node that starts as a standby backup never transmits at the show's own priority.
    #[test]
    fn standby_node_starts_below_the_show_priority() {
        let (mut app, client) = priority_app(true);
        app.update();
        assert_eq!(client.priority(), 99);
    }
}
