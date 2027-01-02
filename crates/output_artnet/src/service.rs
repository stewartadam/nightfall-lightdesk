// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, SocketAddr};
use std::net::{SocketAddrV4, UdpSocket};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use bevy_ecs::prelude::Resource;
use nightfall_dmx::prelude::MAX_CHANNELS_PER_UNIVERSE;
use nightfall_io::ArtNetRecentFramesByUniverse;
use nightfall_io::prelude::{IoRuntimeSettings, NetworkInterfaceState, TransportRuntimePolicy};
use nightfall_service_host::prelude::{
    FixedRatePeriod, FixedRateWorker, ModeWorkerSlot, process_singleton,
};

const ARTNET_PORT: u16 = 6454;

/// A complete ArtSync packet: the Art-Net ID, OpSync (0x5200, little-endian), protocol version
/// 14 (high byte first) and the two zero Aux bytes.
///
/// Built here because `artnet_protocol` serializes `ArtCommand::Sync` without the version and
/// Aux bytes, which nodes reject as too short.
const ART_SYNC_PACKET: [u8; 14] = *b"Art-Net\0\x00\x52\x00\x0e\x00\x00";

/// Error returned when Art-Net output cannot send a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtNetSendError {
    /// Socket address became unavailable and output was disabled.
    AddrNotAvailable,
    /// Frame send failed for another I/O reason.
    Failed {
        /// I/O error kind reported by the OS.
        kind: std::io::ErrorKind,
        /// Human-readable I/O error message.
        message: String,
    },
}

/// One Art-Net universe the worker transmits on every tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtNetFrame {
    /// On-the-wire universe (port address).
    pub universe: u16,
    /// Unicast destination, or `None` to broadcast.
    pub unicast_ip: Option<Ipv4Addr>,
    /// Channel values.
    pub data: [u8; MAX_CHANNELS_PER_UNIVERSE],
}

/// Identifies one Art-Net delivery: a universe and its unicast target, if any.
pub type ArtNetOutputKey = (u16, Option<Ipv4Addr>);

/// Send outcomes the worker accumulated since the ECS last drained them.
#[derive(Debug, Default)]
pub struct ArtNetOutputReport {
    /// Latest send outcome for each delivery.
    pub outcomes: BTreeMap<ArtNetOutputKey, Result<(), ArtNetSendError>>,
    /// Time spent sending and number of universes sent on the most recent tick.
    pub last_tick: Option<(Duration, u32)>,
}

/// State shared between ECS clients and the worker thread.
#[derive(Debug, Default)]
struct ArtNetShared {
    /// Outcomes not yet drained by the ECS.
    report: Mutex<ArtNetOutputReport>,
    /// Whether a worker is currently running. Set by the worker when it starts and cleared when
    /// it disables itself, so a self-disabled worker is never reported as available.
    running: AtomicBool,
    /// Whether each tick ends with an ArtSync broadcast, so nodes in synchronous mode apply
    /// every universe of the tick at once.
    sync_enabled: AtomicBool,
}

/// Art-Net output client used inside ECS worlds.
///
/// Engine frames publish the latest composed universes here; the output worker transmits
/// whatever was published last on its own clock at the configured output rate.
#[derive(Clone, Default, Resource)]
pub struct ArtNetOutputClient {
    shared: Arc<ArtNetShared>,
    publisher: nightfall_io::prelude::OutputPublisher<ArtNetFrame>,
}

impl ArtNetOutputClient {
    /// Stop sending the previous show's Art-Net frames as soon as the show changes.
    pub(crate) fn activate(&self) {
        self.publisher.activate();
    }

    /// Replaces the frames the worker transmits from its next tick onwards.
    pub fn publish(&self, frames: Vec<ArtNetFrame>) {
        self.publisher.publish(frames);
    }

    /// Takes the send outcomes accumulated since the previous call.
    pub fn take_report(&self) -> ArtNetOutputReport {
        self.shared
            .report
            .lock()
            .map(|mut report| std::mem::take(&mut *report))
            .unwrap_or_default()
    }

    /// Returns whether an Art-Net worker is running.
    pub fn is_available(&self) -> bool {
        self.shared.running.load(Ordering::Acquire)
    }

    /// Returns the frames the worker transmits on its next tick.
    #[cfg(any(test, feature = "test-support"))]
    pub fn published(&self) -> Arc<Vec<ArtNetFrame>> {
        self.publisher.latest().frames
    }

    /// Marks the worker as running or stopped.
    pub(crate) fn set_running(&self, running: bool) {
        self.shared.running.store(running, Ordering::Release);
    }

    /// Sets whether the worker ends each tick with an ArtSync broadcast.
    pub(crate) fn set_sync_enabled(&self, enabled: bool) {
        self.shared.sync_enabled.store(enabled, Ordering::Release);
    }

    /// Returns whether the worker ends each tick with an ArtSync broadcast.
    fn sync_enabled(&self) -> bool {
        self.shared.sync_enabled.load(Ordering::Acquire)
    }

    /// Records the outcomes of one tick for the ECS to drain.
    pub(crate) fn record_tick(
        &self,
        outcomes: impl IntoIterator<Item = (ArtNetOutputKey, Result<(), ArtNetSendError>)>,
        elapsed: Duration,
        sent_count: u32,
    ) {
        if let Ok(mut report) = self.shared.report.lock() {
            report.outcomes.extend(outcomes);
            report.last_tick = Some((elapsed, sent_count));
        }
    }
}

/// Background worker that transmits the latest published frames at the configured output rate.
pub(crate) struct ArtNetWorker {
    worker: FixedRateWorker,
}

impl ArtNetWorker {
    /// Binds the socket and starts ticking every `period`, or returns `None` when output is
    /// disabled or the socket cannot be opened.
    pub(crate) fn spawn(
        binding: ArtNetOutputBinding,
        client: ArtNetOutputClient,
        recent_frames: ArtNetRecentFramesByUniverse,
        period: FixedRatePeriod,
    ) -> Option<Self> {
        let mut socket = init_socket(binding)?;
        // Never replay frames published before output stopped; wait for the next engine frame.
        client.publisher.clear();
        client.set_running(true);
        let tick_client = client.clone();
        let spawned = FixedRateWorker::spawn("artnet-output-service", period, move || {
            let flow = transmit_tick(&mut socket, &tick_client, &recent_frames);
            if flow.is_break() {
                tick_client.set_running(false);
            }
            flow
        });
        match spawned {
            Ok(worker) => Some(Self { worker }),
            Err(error) => {
                client.set_running(false);
                tracing::warn!(
                    ?error,
                    "Could not start Art-Net output worker; Art-Net output disabled"
                );
                None
            }
        }
    }

    pub(crate) fn shutdown(&mut self) {
        self.worker.shutdown();
        tracing::debug!("Art-Net output service worker exited");
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.worker.is_alive()
    }
}

/// Sends every published frame once and records the outcomes.
///
/// Breaks when the bound address disappears, which disables Art-Net output until the binding is
/// reconfigured.
fn transmit_tick(
    socket: &mut ArtNetSocket,
    client: &ArtNetOutputClient,
    recent_frames: &ArtNetRecentFramesByUniverse,
) -> ControlFlow<()> {
    let batch = client.publisher.latest();
    let frames = &batch.frames;
    let start = Instant::now();
    let mut sent_count = 0u32;
    let mut outcomes = Vec::with_capacity(frames.len());
    let mut flow = ControlFlow::Continue(());

    for frame in frames.iter() {
        if !batch.is_live() {
            return ControlFlow::Continue(());
        }
        let key = (frame.universe, frame.unicast_ip);
        match socket.send_frame(frame.universe, &frame.data, frame.unicast_ip, recent_frames) {
            Ok(()) => {
                sent_count += 1;
                outcomes.push((key, Ok(())));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AddrNotAvailable => {
                tracing::warn!(
                    ?error,
                    "Address not available for Art-Net socket; disabling Art-Net output"
                );
                outcomes.push((key, Err(ArtNetSendError::AddrNotAvailable)));
                flow = ControlFlow::Break(());
                break;
            }
            Err(error) => {
                tracing::trace!(?error, "Sending Art-Net universe data failed");
                outcomes.push((
                    key,
                    Err(ArtNetSendError::Failed {
                        kind: error.kind(),
                        message: error.to_string(),
                    }),
                ));
            }
        }
    }

    if flow.is_continue()
        && sent_count > 0
        && batch.is_live()
        && client.sync_enabled()
        && let Err(error) = socket.send_sync()
    {
        tracing::trace!(?error, "Sending ArtSync failed");
    }
    client.record_tick(outcomes, start.elapsed(), sent_count);
    flow
}

/// Advances an ArtDmx sequence number through 1..=255, skipping 0 because a zero
/// sequence tells receivers to disable re-ordering.
fn next_sequence(previous: u8) -> u8 {
    previous.wrapping_add(1).max(1)
}

/// UDP socket and broadcast target used by the Art-Net output worker.
///
/// Broadcasts go to the directed broadcast address of the bound interface's subnet, because
/// Art-Net asks controllers not to use the limited broadcast address 255.255.255.255.
struct ArtNetSocket {
    socket: UdpSocket,
    broadcast_dest: SocketAddrV4,
    /// Last sequence number sent for each universe. The spec only says the sequence lets a node
    /// re-order packets; a node does that for the universe it outputs, so every universe counts
    /// on its own. One counter shared by all universes would make each universe skip ahead by
    /// the number of universes sent per tick, which a node cannot tell apart from lost or
    /// reordered packets, and a skip of 128 or more looks like a late packet. Broadcast and unicast
    /// deliveries of one universe share its counter, because a unicast target also hears the
    /// broadcast and must see one rising sequence from this sender.
    sequences: HashMap<u16, u8>,
}

impl ArtNetSocket {
    /// Wraps `socket`, sending broadcast ArtDmx and ArtSync packets to `broadcast_ip`.
    fn new(socket: UdpSocket, broadcast_ip: Ipv4Addr) -> Self {
        Self {
            socket,
            broadcast_dest: SocketAddrV4::new(broadcast_ip, ARTNET_PORT),
            sequences: HashMap::new(),
        }
    }

    /// Sends one universe, recording its fingerprint in `recent_frames` before it reaches the
    /// wire so loopback input can never arrive ahead of the record.
    fn send_frame(
        &mut self,
        universe: u16,
        data: &[u8; MAX_CHANNELS_PER_UNIVERSE],
        unicast_ip: Option<Ipv4Addr>,
        recent_frames: &ArtNetRecentFramesByUniverse,
    ) -> Result<(), std::io::Error> {
        let port_address = artnet_protocol::PortAddress::try_from(universe).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Art-Net universe {universe} is outside the Port-Address range 0-32767"),
            )
        })?;

        let sequence = self.sequences.entry(universe).or_insert(0);
        *sequence = next_sequence(*sequence);
        let sequence = *sequence;
        let output = artnet_protocol::Output {
            sequence,
            port_address,
            data: data.to_vec().into(),
            ..artnet_protocol::Output::default()
        };

        let command = artnet_protocol::ArtCommand::Output(output);
        let bytes = command
            .write_to_buffer()
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;

        let destination = match unicast_ip {
            Some(ip) => SocketAddrV4::new(ip, ARTNET_PORT),
            None => self.broadcast_dest,
        };

        recent_frames.record_recent_frame(
            universe,
            sequence,
            data,
            self.socket.local_addr().ok(),
            Instant::now(),
        );
        self.socket.send_to(&bytes, destination)?;
        Ok(())
    }

    /// Broadcasts one ArtSync packet, telling nodes in synchronous mode to output the ArtDmx
    /// data they buffered since the previous ArtSync.
    ///
    /// Art-Net has a controller send its ArtDmx packets first and then broadcast a single
    /// ArtSync, also when the ArtDmx packets were unicast. A node enters synchronous mode when
    /// it receives ArtSync and drops back to applying each ArtDmx on arrival once ArtSync stops.
    fn send_sync(&self) -> Result<(), std::io::Error> {
        self.socket
            .send_to(&ART_SYNC_PACKET, self.broadcast_dest)
            .map(|_| ())
    }
}

/// Resolved Art-Net output endpoint used to route console universe data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArtNetOutputBinding {
    enabled: bool,
    bind_ip: Option<Ipv4Addr>,
    interface_name: Option<String>,
}

impl ArtNetOutputBinding {
    fn from_settings(
        settings: &IoRuntimeSettings,
        interface_state: &NetworkInterfaceState,
        transport_policy: &TransportRuntimePolicy,
    ) -> Self {
        if !transport_policy.network_output_enabled(settings) {
            return Self {
                enabled: false,
                bind_ip: None,
                interface_name: None,
            };
        }

        let interface =
            nightfall_io::resolve_configured_network_interface(settings, interface_state);
        let bind_ip = interface
            .as_ref()
            .and_then(|iface| iface.addresses.first())
            .and_then(|address| address.parse().ok());
        let interface_name = interface
            .as_ref()
            .map(|iface| iface.name.clone())
            .or_else(|| settings.network_interface.clone());
        Self {
            enabled: true,
            bind_ip,
            interface_name,
        }
    }
}

/// Initialize an Art-Net UDP socket according to the configured network output mode.
fn init_socket(binding: ArtNetOutputBinding) -> Option<ArtNetSocket> {
    if !binding.enabled {
        tracing::info!("Art-Net output is disabled by effective network output state");
        return None;
    }

    let Some(bind_ip) = binding.bind_ip else {
        tracing::warn!(
            interface_name = ?binding.interface_name,
            "Could not resolve configured network interface; Art-Net output disabled"
        );
        return None;
    };
    let bind_addr = SocketAddr::new(bind_ip.into(), 0);

    let socket = match UdpSocket::bind(bind_addr) {
        Ok(socket) => socket,
        Err(error) => {
            tracing::warn!(
                ?error,
                interface_name = ?binding.interface_name,
                bind_ip = %bind_ip,
                "Could not bind Art-Net socket; Art-Net output disabled"
            );
            return None;
        }
    };

    if let Err(error) = socket.set_broadcast(true) {
        tracing::warn!(
            ?error,
            "Could not enable broadcast on Art-Net socket; Art-Net output disabled"
        );
        return None;
    }

    let broadcast_ip = nightfall_io::ipv4_directed_broadcast(bind_ip).unwrap_or_else(|| {
        tracing::warn!(
            bind_ip = %bind_ip,
            "Could not find the subnet broadcast address; Art-Net broadcasts use 255.255.255.255"
        );
        Ipv4Addr::BROADCAST
    });
    tracing::info!(
        interface_name = ?binding.interface_name,
        bind_ip = %bind_ip,
        broadcast_ip = %broadcast_ip,
        "Starting Art-Net output"
    );

    Some(ArtNetSocket::new(socket, broadcast_ip))
}

/// Process-lifetime Art-Net output service host.
pub struct ArtNetOutputService {
    slot: ModeWorkerSlot<ArtNetOutputBinding, ArtNetWorker>,
    client: ArtNetOutputClient,
    recent_frames: ArtNetRecentFramesByUniverse,
    period: FixedRatePeriod,
}

impl ArtNetOutputService {
    fn new() -> Self {
        Self {
            slot: ModeWorkerSlot::new(),
            client: ArtNetOutputClient::default(),
            recent_frames: ArtNetRecentFramesByUniverse::new(),
            period: FixedRatePeriod::new(IoRuntimeSettings::default().dmx_output_interval()),
        }
    }

    /// Configures Art-Net output binding and rate from IO settings and the current interface
    /// snapshot; a rate or ArtSync change applies to the running worker without rebinding it.
    pub fn sync_with_settings(
        &self,
        settings: &IoRuntimeSettings,
        interface_state: &NetworkInterfaceState,
        transport_policy: &TransportRuntimePolicy,
    ) -> bool {
        self.period.set(settings.dmx_output_interval());
        self.client.set_sync_enabled(settings.artnet_sync_enabled);
        self.configure_binding(ArtNetOutputBinding::from_settings(
            settings,
            interface_state,
            transport_policy,
        ))
    }

    fn configure_binding(&self, binding: ArtNetOutputBinding) -> bool {
        #[cfg(feature = "test-support")]
        if let Some(bindings) = TEST_BINDINGS.lock().unwrap().as_mut() {
            bindings.push((binding.enabled, binding.interface_name));
            return binding.enabled;
        }
        let has_worker = self.slot.rebind(
            binding,
            |binding| {
                ArtNetWorker::spawn(
                    binding,
                    self.client.clone(),
                    self.recent_frames.clone(),
                    self.period.clone(),
                )
            },
            |worker| worker.shutdown(),
            |worker| worker.is_alive(),
        );
        if !has_worker {
            self.client.set_running(false);
        }
        has_worker
    }

    /// Cloneable Art-Net client for insertion into ECS worlds.
    pub fn client(&self) -> ArtNetOutputClient {
        ArtNetOutputClient {
            publisher: self.client.publisher.for_world(),
            shared: self.client.shared.clone(),
        }
    }

    /// Shared tracker of frames this process transmitted, for Art-Net input loopback filtering.
    pub fn recent_frames(&self) -> ArtNetRecentFramesByUniverse {
        self.recent_frames.clone()
    }

    /// Shutdown process-lifetime worker.
    pub fn shutdown(&self) {
        self.slot.shutdown(|worker| worker.shutdown());
        self.client.set_running(false);
    }
}

impl Drop for ArtNetOutputService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Return the process-wide Art-Net output service.
pub fn process_artnet_output_service() -> &'static ArtNetOutputService {
    static PROCESS_SERVICE: OnceLock<ArtNetOutputService> = OnceLock::new();
    process_singleton(&PROCESS_SERVICE, ArtNetOutputService::new)
}

#[cfg(feature = "test-support")]
type BindingLog = Vec<(bool, Option<String>)>;

#[cfg(feature = "test-support")]
static TEST_BINDINGS: Mutex<Option<BindingLog>> = Mutex::new(None);

/// Records worker configuration requests in memory, without opening a socket. Returns the
/// requests since the last call. Pass false to restore the process service after the test.
#[cfg(feature = "test-support")]
pub fn record_bindings(enabled: bool) -> Vec<(bool, Option<String>)> {
    std::mem::replace(&mut *TEST_BINDINGS.lock().unwrap(), enabled.then(Vec::new))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens an output socket on loopback so frames can be sent without a configured interface.
    fn loopback_socket() -> ArtNetSocket {
        ArtNetSocket::new(
            UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind loopback"),
            Ipv4Addr::BROADCAST,
        )
    }

    /// Sends one all-zero frame for `universe` to the loopback address.
    fn send(socket: &mut ArtNetSocket, universe: u16) -> std::io::Result<()> {
        socket.send_frame(
            universe,
            &[0; MAX_CHANNELS_PER_UNIVERSE],
            Some(Ipv4Addr::LOCALHOST),
            &ArtNetRecentFramesByUniverse::new(),
        )
    }

    /// Sequence numbers count 1 to 255 and wrap back to 1, never sending 0.
    #[test]
    fn sequence_wraps_without_zero() {
        assert_eq!(next_sequence(0), 1);
        assert_eq!(next_sequence(1), 2);
        assert_eq!(next_sequence(255), 1);
    }

    /// Each universe advances its own sequence by one per frame, however many other universes
    /// are sent in between.
    #[test]
    fn each_universe_counts_its_own_sequence() {
        let mut socket = loopback_socket();
        for _ in 0..3 {
            for universe in 1..=200 {
                send(&mut socket, universe).expect("send frame");
            }
        }

        assert_eq!(socket.sequences.get(&1), Some(&3));
        assert_eq!(socket.sequences.get(&200), Some(&3));
    }

    /// The ArtSync packet parses as OpSync and carries protocol version 14 and both Aux bytes,
    /// which the `artnet_protocol` serializer leaves out.
    #[test]
    fn art_sync_packet_is_complete() {
        assert!(matches!(
            artnet_protocol::ArtCommand::from_buffer(&ART_SYNC_PACKET),
            Ok(artnet_protocol::ArtCommand::Sync)
        ));
        assert_eq!(&ART_SYNC_PACKET[10..], &[0, 14, 0, 0]);
    }

    /// ArtSync follows the data only when enabled. After close, even a late publish
    /// from the retired world produces neither ArtDmx nor ArtSync.
    #[test]
    fn sync_follows_data_when_enabled_and_close_stops_both() {
        let receiver = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind receiver");
        receiver
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("set timeout");
        let SocketAddr::V4(receiver_addr) = receiver.local_addr().expect("receiver address") else {
            unreachable!("bound to IPv4");
        };
        let mut socket = loopback_socket();
        // Point the broadcast target at the receiver so the test can observe ArtSync.
        socket.broadcast_dest = receiver_addr;
        let client = ArtNetOutputClient::default();
        let frames = [1, 2]
            .map(|universe| ArtNetFrame {
                universe,
                unicast_ip: None,
                data: [0; MAX_CHANNELS_PER_UNIVERSE],
            })
            .to_vec();
        client.publish(frames);

        /// Receives every packet sent within the read timeout and returns its opcode.
        fn opcodes(receiver: &UdpSocket) -> Vec<u16> {
            let mut buffer = [0u8; 1024];
            let mut opcodes = Vec::new();
            while let Ok(length) = receiver.recv(&mut buffer) {
                assert!(length >= 10, "Art-Net packet too short");
                opcodes.push(u16::from_le_bytes([buffer[8], buffer[9]]));
            }
            opcodes
        }

        let recent = ArtNetRecentFramesByUniverse::new();
        let _ = transmit_tick(&mut socket, &client, &recent);
        assert_eq!(opcodes(&receiver), vec![0x5000, 0x5000]);

        client.set_sync_enabled(true);
        let _ = transmit_tick(&mut socket, &client, &recent);
        assert_eq!(opcodes(&receiver), vec![0x5000, 0x5000, 0x5200]);

        // Close without rendering, then try to republish from the old world.
        let old = client.published();
        client.publisher.for_world().activate();
        client.publish((*old).clone());
        let _ = transmit_tick(&mut socket, &client, &recent);
        assert!(opcodes(&receiver).is_empty());
    }

    /// A universe beyond the 15-bit Port-Address range is refused instead of being sent to
    /// universe 0.
    #[test]
    fn out_of_range_universe_is_refused() {
        let mut socket = loopback_socket();
        let error = send(&mut socket, 32_768).expect_err("universe 32768 must be refused");

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(socket.sequences.is_empty());
    }
}
