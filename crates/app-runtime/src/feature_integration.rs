// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::net::SocketAddr;

use bevy_app::PluginGroupBuilder;
#[cfg(feature = "audio")]
use nightfall_audio::prelude::*;
#[cfg(feature = "fixture-library")]
use nightfall_fixture_library::prelude::*;
#[cfg(feature = "artnet")]
use nightfall_input_artnet::prelude::*;
#[cfg(feature = "ltc")]
use nightfall_input_ltc::prelude::*;
#[cfg(feature = "midi")]
use nightfall_input_midi::prelude::*;
#[cfg(feature = "osc")]
use nightfall_input_osc::prelude::*;
#[cfg(feature = "sacn")]
use nightfall_input_sacn::prelude::*;
#[cfg(feature = "object-library")]
use nightfall_object_library::prelude::*;
#[cfg(feature = "artnet")]
use nightfall_output_artnet::prelude::*;
#[cfg(feature = "sacn")]
use nightfall_output_sacn::prelude::*;
#[cfg(feature = "usb")]
use nightfall_output_usb::prelude::*;

pub trait FeatureIntegrationExt {
    /// Inserts the audio engine right after `EnginePlugin` when the `audio` feature is on.
    fn maybe_core_audio(self) -> Self;
    /// Inserts the fixture library right after `MacrosPlugin`, followed by MVR rig import,
    /// when its feature is on.
    fn maybe_fixture_library(self) -> Self;
    /// Inserts the object library after the fixture library (or after `MacrosPlugin` without
    /// one) when its feature is on. Call it after [`Self::maybe_fixture_library`].
    fn maybe_object_library(self) -> Self;
    /// Registers linear timecode input when the host includes it.
    fn maybe_ltc_input(self) -> Self;
    /// Uses the configured port for MIDI input when MIDI support is enabled.
    fn maybe_midi_input(self, input_port: Option<String>) -> Self;
    /// Uses the host's bind address for OSC input when OSC support is enabled.
    fn maybe_osc_input(self, bind_addr: SocketAddr) -> Self;
    /// Registers Art-Net input so the active show can configure its listener.
    fn maybe_artnet_input(self) -> Self;
    /// Registers sACN input so the active show can configure its listener.
    fn maybe_sacn_input(self) -> Self;
    /// Registers sACN output when the host includes it.
    fn maybe_sacn_output(self) -> Self;
    /// Registers Art-Net output when the host includes it.
    fn maybe_artnet_output(self) -> Self;
    /// Registers USB DMX output when the host includes it.
    fn maybe_usb_output(self) -> Self;
}

impl FeatureIntegrationExt for PluginGroupBuilder {
    #[cfg(feature = "audio")]
    fn maybe_core_audio(self) -> Self {
        self.add_after::<nightfall_engine::EnginePlugin>(AudioPlugin)
    }

    #[cfg(not(feature = "audio"))]
    fn maybe_core_audio(self) -> Self {
        self
    }

    /// Adds the fixture library and MVR rig import, which builds fixtures from it.
    #[cfg(feature = "fixture-library")]
    fn maybe_fixture_library(self) -> Self {
        self.add_after::<nightfall_macros::prelude::MacrosPlugin>(FixtureLibraryPlugin)
            .add_after::<FixtureLibraryPlugin>(nightfall_mvr_import::RigImportPlugin)
    }

    #[cfg(not(feature = "fixture-library"))]
    fn maybe_fixture_library(self) -> Self {
        self
    }

    /// Places the object library after the fixture library when both are on, so a call made
    /// before [`FeatureIntegrationExt::maybe_fixture_library`] panics instead of reordering them.
    #[cfg(all(feature = "object-library", feature = "fixture-library"))]
    fn maybe_object_library(self) -> Self {
        self.add_after::<FixtureLibraryPlugin>(ObjectLibraryPlugin)
    }

    /// Places the object library right after `MacrosPlugin` when there is no fixture library.
    #[cfg(all(feature = "object-library", not(feature = "fixture-library")))]
    fn maybe_object_library(self) -> Self {
        self.add_after::<nightfall_macros::prelude::MacrosPlugin>(ObjectLibraryPlugin)
    }

    #[cfg(not(feature = "object-library"))]
    fn maybe_object_library(self) -> Self {
        self
    }

    #[cfg(feature = "ltc")]
    fn maybe_ltc_input(self) -> Self {
        self.add(InputLtcPlugin)
    }

    #[cfg(not(feature = "ltc"))]
    fn maybe_ltc_input(self) -> Self {
        self
    }

    #[cfg(feature = "midi")]
    fn maybe_midi_input(self, input_port: Option<String>) -> Self {
        self.add(InputMidiPlugin { input_port })
    }

    #[cfg(not(feature = "midi"))]
    fn maybe_midi_input(self, _input_port: Option<String>) -> Self {
        self
    }

    #[cfg(feature = "osc")]
    fn maybe_osc_input(self, bind_addr: SocketAddr) -> Self {
        self.add(InputOscPlugin::new(bind_addr))
    }

    #[cfg(not(feature = "osc"))]
    fn maybe_osc_input(self, _bind_addr: SocketAddr) -> Self {
        self
    }

    #[cfg(feature = "artnet")]
    fn maybe_artnet_input(self) -> Self {
        self.add(InputArtnetPlugin)
    }

    #[cfg(not(feature = "artnet"))]
    fn maybe_artnet_input(self) -> Self {
        self
    }

    #[cfg(feature = "sacn")]
    fn maybe_sacn_input(self) -> Self {
        self.add(InputSacnPlugin)
    }

    #[cfg(not(feature = "sacn"))]
    fn maybe_sacn_input(self) -> Self {
        self
    }

    #[cfg(feature = "sacn")]
    fn maybe_sacn_output(self) -> Self {
        self.add(OutputSacnPlugin)
    }

    #[cfg(not(feature = "sacn"))]
    fn maybe_sacn_output(self) -> Self {
        self
    }

    #[cfg(feature = "artnet")]
    fn maybe_artnet_output(self) -> Self {
        self.add(OutputArtnetPlugin)
    }

    #[cfg(not(feature = "artnet"))]
    fn maybe_artnet_output(self) -> Self {
        self
    }

    #[cfg(feature = "usb")]
    fn maybe_usb_output(self) -> Self {
        self.add(OutputUsbDmxPlugin)
    }

    #[cfg(not(feature = "usb"))]
    fn maybe_usb_output(self) -> Self {
        self
    }
}
