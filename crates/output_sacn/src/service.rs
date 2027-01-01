// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use bevy_ecs::prelude::Resource;
use nightfall_dmx::prelude::MAX_CHANNELS_PER_UNIVERSE;
use nightfall_io::prelude::{
    DEFAULT_SACN_PRIORITY, IoRuntimeSettings, NetworkInterfaceState, TransportRuntimePolicy,
};
use nightfall_service_host::prelude::{
    FixedRatePeriod, FixedRateWorker, ModeWorkerSlot, process_singleton,
};
use sacn::error::errors::SacnError;
use sacn::source::SacnSource;

const EPHEMERAL_SACN_OUTPUT_PORT: u16 = 0;
const SACN_PORT: u16 = sacn::packet::ACN_SDT_MULTICAST_PORT;
/// Start code of null-start-code (level) DMX data.
const DMX_START_CODE: u8 = 0;

/// sACN output send failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SacnSendError {
    /// Socket address became unavailable and output was disabled.
    AddrNotAvailable,
    /// Frame send failed for another reason.
    Failed {
        /// I/O error kind reported by the OS when available.
        kind: Option<std::io::ErrorKind>,
        /// Human-readable error message.
        message: String,
    },
}

/// One sACN universe the worker transmits on every tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SacnFrame {
    /// On-the-wire universe.
    pub universe: u16,
    /// Unicast destination, or `None` to multicast.
    pub unicast_ip: Option<Ipv4Addr>,
    /// Channel values, without the start code.
    pub data: [u8; MAX_CHANNELS_PER_UNIVERSE],
}

/// Identifies one sACN delivery: a universe and its unicast target, if any.
pub type SacnOutputKey = (u16, Option<Ipv4Addr>);

/// Send outcomes the worker accumulated since the ECS last drained them.
#[derive(Debug, Default)]
pub struct SacnOutputReport {
    /// Latest send outcome for each delivery.
    pub outcomes: BTreeMap<SacnOutputKey, Result<(), SacnSendError>>,
    /// Time spent sending and number of universes sent on the most recent tick.
    pub last_tick: Option<(Duration, u32)>,
}

/// State shared between ECS clients and the worker thread.
#[derive(Debug)]
struct SacnShared {
    /// Outcomes not yet drained by the ECS.
    report: Mutex<SacnOutputReport>,
    /// Whether a worker is currently running. Set by the worker when it starts and cleared when
    /// it disables itself, so a self-disabled worker is never reported as available.
    running: AtomicBool,
    /// CID of the running worker's sACN source.
    source_cid: Mutex<Option<[u8; 16]>>,
    /// Universe the worker synchronizes on, or 0 for no synchronization, the value E1.31 uses
    /// in data packets for the same meaning.
    sync_universe: AtomicU16,
    /// Source priority stamped on every universe from the next tick onwards.
    priority: AtomicU8,
}

impl Default for SacnShared {
    /// Starts with no frames, no worker, no synchronization and the standard default priority.
    fn default() -> Self {
        Self {
            report: Mutex::default(),
            running: AtomicBool::new(false),
            source_cid: Mutex::default(),
            sync_universe: AtomicU16::new(0),
            priority: AtomicU8::new(DEFAULT_SACN_PRIORITY),
        }
    }
}

/// sACN output client used inside ECS worlds.
///
/// Engine frames publish the latest composed universes here; the output worker transmits
/// whatever was published last on its own clock at the configured output rate.
#[derive(Clone, Default, Resource)]
pub struct SacnOutputClient {
    shared: Arc<SacnShared>,
    publisher: nightfall_io::prelude::OutputPublisher<SacnFrame>,
}

impl SacnOutputClient {
    /// Transfer publication rights at world commit without waiting for a render.
    pub(crate) fn activate(&self) {
        self.publisher.activate();
    }

    /// Replaces the frames the worker transmits from its next tick onwards.
    pub fn publish(&self, frames: Vec<SacnFrame>) {
        self.publisher.publish(frames);
    }

    /// Takes the send outcomes accumulated since the previous call.
    pub fn take_report(&self) -> SacnOutputReport {
        self.shared
            .report
            .lock()
            .map(|mut report| std::mem::take(&mut *report))
            .unwrap_or_default()
    }

    /// Sets the source priority the worker stamps on every universe from its next tick onwards.
    pub fn set_priority(&self, priority: u8) {
        self.shared.priority.store(priority, Ordering::Relaxed);
    }

    /// Returns the source priority the worker currently transmits at.
    pub fn priority(&self) -> u8 {
        self.shared.priority.load(Ordering::Relaxed)
    }

    /// Return the local sACN source CID, if configured.
    pub fn source_cid(&self) -> Option<[u8; 16]> {
        self.shared.source_cid.lock().ok().and_then(|cid| *cid)
    }

    /// Returns whether an sACN worker is running.
    pub fn is_available(&self) -> bool {
        self.shared.running.load(Ordering::Acquire)
    }

    /// Returns the frames the worker transmits on its next tick.
    #[cfg(any(test, feature = "test-support"))]
    pub fn published(&self) -> Arc<Vec<SacnFrame>> {
        self.publisher.latest().frames
    }

    /// Marks the worker as running or stopped.
    pub(crate) fn set_running(&self, running: bool) {
        self.shared.running.store(running, Ordering::Release);
    }

    /// Sets the universe the worker synchronizes on, or `None` to send unsynchronized data.
    pub(crate) fn set_sync_universe(&self, universe: Option<u16>) {
        self.shared
            .sync_universe
            .store(universe.unwrap_or(0), Ordering::Release);
    }

    /// Returns the universe the worker synchronizes on, if any.
    fn sync_universe(&self) -> Option<u16> {
        Some(self.shared.sync_universe.load(Ordering::Acquire)).filter(|&universe| universe != 0)
    }

    /// Records the running worker's source CID.
    pub(crate) fn set_source_cid(&self, source_cid: Option<[u8; 16]>) {
        if let Ok(mut cid) = self.shared.source_cid.lock() {
            *cid = source_cid;
        }
    }

    /// Records the outcomes of one tick for the ECS to drain.
    pub(crate) fn record_tick(
        &self,
        outcomes: impl IntoIterator<Item = (SacnOutputKey, Result<(), SacnSendError>)>,
        elapsed: Duration,
        sent_count: u32,
    ) {
        if let Ok(mut report) = self.shared.report.lock() {
            report.outcomes.extend(outcomes);
            report.last_tick = Some((elapsed, sent_count));
        }
    }
}

/// Destinations of each registered universe, retained until the stream ends.
type DestinationsByUniverse = BTreeMap<u16, Vec<SocketAddr>>;

/// A binding can be replaced between ticks, before the worker observes an empty batch.
struct BoundSource {
    source: SacnSource,
    streams: DestinationsByUniverse,
}

impl Drop for BoundSource {
    /// End unicast streams as well as multicast streams before the socket goes away.
    fn drop(&mut self) {
        terminate_removed_destinations(&mut self.source, &mut self.streams, &[], SACN_PORT);
    }
}

/// Background worker that transmits the latest published frames at the configured output rate.
pub(crate) struct SacnWorker {
    /// Source CID exposed by this worker for loopback filtering and metadata.
    pub(crate) source_cid: Option<[u8; 16]>,
    worker: FixedRateWorker,
}

impl SacnWorker {
    /// Opens the sACN source and starts ticking every `period`, or returns `None` when output is
    /// disabled or the source cannot be opened.
    pub(crate) fn spawn(
        binding: SacnOutputBinding,
        client: SacnOutputClient,
        period: FixedRatePeriod,
    ) -> Option<Self> {
        let source = init_source(binding)?;
        let source_cid = source.cid().ok().map(|cid| *cid.as_bytes());
        let mut bound = BoundSource {
            source,
            streams: DestinationsByUniverse::new(),
        };
        // Never replay frames published before output stopped; wait for the next engine frame.
        client.publisher.clear();
        client.set_running(true);
        let tick_client = client.clone();
        let spawned = FixedRateWorker::spawn("sacn-output-service", period, move || {
            let flow = transmit_tick(
                &mut bound.source,
                &mut bound.streams,
                &tick_client,
                SACN_PORT,
            );
            if flow.is_break() {
                tick_client.set_running(false);
            }
            flow
        });
        match spawned {
            Ok(worker) => Some(Self { source_cid, worker }),
            Err(error) => {
                client.set_running(false);
                tracing::warn!(
                    ?error,
                    "Could not start sACN output worker; sACN output disabled"
                );
                None
            }
        }
    }

    pub(crate) fn shutdown(&mut self) {
        self.worker.shutdown();
        tracing::debug!("sACN output service worker exited");
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.worker.is_alive()
    }
}

/// Sends every published frame once, unicast frames to `unicast_port`, and records the
/// outcomes.
///
/// Breaks when the bound address disappears, which disables sACN output until the binding is
/// reconfigured.
fn transmit_tick(
    source: &mut SacnSource,
    active_streams: &mut DestinationsByUniverse,
    client: &SacnOutputClient,
    unicast_port: u16,
) -> ControlFlow<()> {
    let batch = client.publisher.latest();
    let frames = &batch.frames;
    let start = Instant::now();
    let mut sent_count = 0u32;
    let mut outcomes = Vec::with_capacity(frames.len());
    let mut flow = ControlFlow::Continue(());
    let sync_universe = client.sync_universe();
    let priority = client.priority();

    // A replacement may publish before this worker sees the empty handoff batch.
    terminate_removed_destinations(source, active_streams, frames, unicast_port);
    for frame in frames.iter() {
        if !batch.is_live() {
            return ControlFlow::Continue(());
        }
        let key = (frame.universe, frame.unicast_ip);
        match send_universe(
            source,
            active_streams,
            frame,
            priority,
            sync_universe,
            unicast_port,
        ) {
            Ok(()) => {
                sent_count += 1;
                outcomes.push((key, Ok(())));
            }
            Err(SacnError::Io(error)) if error.kind() == std::io::ErrorKind::AddrNotAvailable => {
                tracing::warn!(
                    ?error,
                    universe = frame.universe,
                    "Address not available for sACN output; disabling sACN output"
                );
                outcomes.push((key, Err(SacnSendError::AddrNotAvailable)));
                flow = ControlFlow::Break(());
                break;
            }
            Err(error) => {
                tracing::trace!(
                    ?error,
                    universe = frame.universe,
                    "Sending sACN universe failed"
                );
                let kind = match &error {
                    SacnError::Io(io_error) => Some(io_error.kind()),
                    _ => None,
                };
                outcomes.push((
                    key,
                    Err(SacnSendError::Failed {
                        kind,
                        message: error.to_string(),
                    }),
                ));
            }
        }
    }

    if flow.is_continue() && batch.is_live() {
        if let Some(sync_universe) = sync_universe
            && sent_count > 0
        {
            send_sync_packets(source, sync_universe, &batch, unicast_port);
        }
    }
    client.record_tick(outcomes, start.elapsed(), sent_count);
    flow
}

/// Ends a universe's stream on an sACN source.
///
/// Separates [`terminate_removed_destinations`] from the network so its bookkeeping can be
/// tested without sending packets.
trait StreamTerminator {
    /// Sends the Stream_Terminated packets for `universe` and deregisters it from the source.
    fn terminate_stream(
        &mut self,
        universe: u16,
        destinations: &[SocketAddr],
    ) -> Result<(), SacnError>;
}

impl StreamTerminator for SacnSource {
    /// Notify the same receivers that received levels, including unicast-only receivers.
    fn terminate_stream(
        &mut self,
        universe: u16,
        destinations: &[SocketAddr],
    ) -> Result<(), SacnError> {
        let result = self.terminate_stream_to(universe, DMX_START_CODE, destinations);
        // Targeted termination deregisters even on a send failure. Restore it for the retry.
        if matches!(result, Err(SacnError::Io(_))) && !destinations.is_empty() {
            self.register_universe(universe)?;
        }
        result
    }
}

/// Sends one synchronization packet to every destination of this tick's data, so receivers
/// apply all the universes they buffered for `sync_universe` at once.
///
/// Multicast receivers get the packet on the sync universe's multicast group, which receivers
/// join on their own once data names it. Unicast receivers never see multicast traffic for
/// their data, so each unicast destination also gets its own copy on `unicast_port`.
fn send_sync_packets(
    source: &mut SacnSource,
    sync_universe: u16,
    batch: &nightfall_io::prelude::OutputBatch<SacnFrame>,
    unicast_port: u16,
) {
    let destinations: BTreeSet<Option<Ipv4Addr>> =
        batch.frames.iter().map(|frame| frame.unicast_ip).collect();
    for destination in destinations {
        if !batch.is_live() {
            return;
        }
        let dst_ip = destination.map(|ip| SocketAddr::new(ip.into(), unicast_port));
        if let Err(error) = source.send_sync_packet(sync_universe, dst_ip) {
            tracing::trace!(
                ?error,
                sync_universe,
                ?destination,
                "Sending sACN sync packet failed"
            );
        }
    }
}

/// Resolve the receiver that needs termination when this route disappears.
fn frame_destination(frame: &SacnFrame, port: u16) -> Result<SocketAddr, SacnError> {
    match frame.unicast_ip {
        Some(ip) => Ok(SocketAddr::new(ip.into(), port)),
        None => Ok(
            sacn::packet::universe_to_ipv4_multicast_addr(frame.universe)?
                .as_socket()
                .expect("IPv4 destination"),
        ),
    }
}

/// Send three Stream_Terminated packets to each receiver that lost a route. Targeted
/// termination deregisters the entire universe, so do this before sending data and let
/// the first surviving route register it again. Failed terminations retry next tick.
fn terminate_removed_destinations(
    source: &mut impl StreamTerminator,
    active_streams: &mut DestinationsByUniverse,
    frames: &[SacnFrame],
    unicast_port: u16,
) {
    let published: HashSet<_> = frames
        .iter()
        .filter_map(|frame| {
            frame_destination(frame, unicast_port)
                .ok()
                .map(|addr| (frame.universe, addr))
        })
        .collect();
    active_streams.retain(|&universe, destinations| {
        let removed: Vec<_> = destinations
            .iter()
            .copied()
            .filter(|addr| !published.contains(&(universe, *addr)))
            .collect();
        if removed.is_empty() {
            return true;
        }
        match source.terminate_stream(universe, &removed) {
            Ok(()) | Err(SacnError::UniverseNotRegistered(_)) => false,
            Err(error) => {
                tracing::debug!(
                    ?error,
                    universe,
                    "Could not terminate sACN universe stream; retrying next tick"
                );
                true
            }
        }
    });
}

/// Sends one universe at `priority`, registering it with the source first and once more if the source
/// reports it was dropped. Data names `sync_universe` as its synchronization address, so
/// receivers that support sync hold it until the matching sync packet arrives. The sync
/// universe itself is never registered, which keeps it out of the source's universe discovery
/// adverts since it carries no data. A unicast frame goes to `unicast_port` on its destination.
fn send_universe(
    source: &mut SacnSource,
    active_streams: &mut DestinationsByUniverse,
    frame: &SacnFrame,
    priority: u8,
    sync_universe: Option<u16>,
    unicast_port: u16,
) -> Result<(), SacnError> {
    let universe = frame.universe;
    if !active_streams.contains_key(&universe) {
        source.register_universe(universe).inspect_err(|error| {
            tracing::trace!(
                ?error,
                universe,
                "Could not register sACN universe before send"
            );
        })?;
    }

    let payload = with_start_code(&frame.data);
    let dst_ip = frame
        .unicast_ip
        .map(|ip| SocketAddr::new(ip.into(), unicast_port));
    let destinations = active_streams.entry(universe).or_default();
    let destination = frame_destination(frame, unicast_port)?;
    if !destinations.contains(&destination) {
        destinations.push(destination);
    }
    let result = source.send(&[universe], &payload, Some(priority), dst_ip, sync_universe);
    if !matches!(result, Err(SacnError::UniverseNotRegistered(_))) {
        return result;
    }

    source.register_universe(universe).inspect_err(|error| {
        tracing::trace!(
            ?error,
            universe,
            "Could not re-register sACN universe after UniverseNotRegistered error"
        );
    })?;
    source.send(&[universe], &payload, Some(priority), dst_ip, sync_universe)
}

/// Prefix DMX payload bytes with the required sACN start code byte.
fn with_start_code(data: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(data.len() + 1);
    result.push(DMX_START_CODE);
    result.extend_from_slice(data);
    result
}

fn sacn_output_bind_addr(bind_ip: std::net::Ipv4Addr) -> SocketAddr {
    SocketAddr::new(bind_ip.into(), EPHEMERAL_SACN_OUTPUT_PORT)
}

/// Resolved sACN output endpoint used to route console universe data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SacnOutputBinding {
    enabled: bool,
    bind_ip: Option<Ipv4Addr>,
    interface_name: Option<String>,
}

impl SacnOutputBinding {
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

/// Initialize an sACN source bound according to the configured network output mode.
fn init_source(binding: SacnOutputBinding) -> Option<SacnSource> {
    if !binding.enabled {
        tracing::info!("sACN output is disabled by effective network output state");
        return None;
    }

    let Some(bind_ip) = binding.bind_ip else {
        tracing::warn!(
            interface_name = ?binding.interface_name,
            "Could not resolve configured network interface; sACN output disabled"
        );
        return None;
    };

    let socket_addr = sacn_output_bind_addr(bind_ip);
    tracing::info!(
        interface_name = ?binding.interface_name,
        bind_ip = %bind_ip,
        "Starting sACN output"
    );
    let source = SacnSource::with_ip("nightfall", socket_addr);
    if let Err(error) = source {
        tracing::warn!(
            ?error,
            interface_name = ?binding.interface_name,
            bind_ip = %bind_ip,
            "Could not open sACN network controller; sACN output disabled"
        );
        return None;
    }
    source.ok()
}

/// Process-lifetime sACN output service host.
pub struct SacnOutputService {
    slot: ModeWorkerSlot<SacnOutputBinding, SacnWorker>,
    client: SacnOutputClient,
    period: FixedRatePeriod,
}

impl SacnOutputService {
    fn new() -> Self {
        Self {
            slot: ModeWorkerSlot::new(),
            client: SacnOutputClient::default(),
            period: FixedRatePeriod::new(IoRuntimeSettings::default().dmx_output_interval()),
        }
    }

    /// Configures sACN output binding and rate from IO settings and the current interface
    /// snapshot; a rate or sync change applies to the running worker without rebinding it.
    pub fn sync_with_settings(
        &self,
        settings: &IoRuntimeSettings,
        interface_state: &NetworkInterfaceState,
        transport_policy: &TransportRuntimePolicy,
    ) -> bool {
        self.period.set(settings.dmx_output_interval());
        self.client.set_sync_universe(settings.sacn_sync_address());
        self.configure_binding(SacnOutputBinding::from_settings(
            settings,
            interface_state,
            transport_policy,
        ))
    }

    fn configure_binding(&self, binding: SacnOutputBinding) -> bool {
        #[cfg(feature = "test-support")]
        if let Some(bindings) = TEST_BINDINGS.lock().unwrap().as_mut() {
            bindings.push((binding.enabled, binding.interface_name));
            return binding.enabled;
        }
        let has_worker = self.slot.rebind(
            binding,
            |binding| SacnWorker::spawn(binding, self.client.clone(), self.period.clone()),
            |worker| worker.shutdown(),
            |worker| worker.is_alive(),
        );
        let source_cid = self
            .slot
            .with_worker(|worker| worker.and_then(|worker| worker.source_cid));
        self.client.set_source_cid(source_cid);
        if !has_worker {
            self.client.set_running(false);
        }
        has_worker
    }

    /// Cloneable sACN client for insertion into ECS worlds.
    pub fn client(&self) -> SacnOutputClient {
        SacnOutputClient {
            publisher: self.client.publisher.for_world(),
            shared: self.client.shared.clone(),
        }
    }

    /// Shutdown process-lifetime worker.
    pub fn shutdown(&self) {
        self.slot.shutdown(|worker| worker.shutdown());
        self.client.set_running(false);
        self.client.set_source_cid(None);
    }
}

impl Drop for SacnOutputService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Return the process-wide sACN output service.
pub fn process_sacn_output_service() -> &'static SacnOutputService {
    static PROCESS_SERVICE: OnceLock<SacnOutputService> = OnceLock::new();
    process_singleton(&PROCESS_SERVICE, SacnOutputService::new)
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

    /// Builds a frame for `universe` multicast with all channels at zero.
    fn frame(universe: u16) -> SacnFrame {
        SacnFrame {
            universe,
            unicast_ip: None,
            data: [0; MAX_CHANNELS_PER_UNIVERSE],
        }
    }

    /// In-memory stand-in for an sACN source that records terminations and can fail them.
    #[derive(Default)]
    struct FakeTerminator {
        /// Universes the fake source still has registered.
        universes: HashSet<u16>,
        /// When set, every termination fails with this I/O error kind before deregistering,
        /// as the real source does when a termination packet cannot be sent.
        send_error: Option<std::io::ErrorKind>,
        /// Universes passed to `terminate_stream`, in call order.
        terminated: Vec<u16>,
    }

    impl FakeTerminator {
        /// Builds a fake source with `universes` registered.
        fn with_universes(universes: &[u16]) -> Self {
            Self {
                universes: universes.iter().copied().collect(),
                ..Self::default()
            }
        }
    }

    impl StreamTerminator for FakeTerminator {
        /// Mirrors `SacnSource::terminate_stream`: rejects unknown universes, fails on a send
        /// error without deregistering, and otherwise deregisters the universe.
        fn terminate_stream(
            &mut self,
            universe: u16,
            _destinations: &[SocketAddr],
        ) -> Result<(), SacnError> {
            self.terminated.push(universe);
            if !self.universes.contains(&universe) {
                return Err(SacnError::UniverseNotRegistered(universe));
            }
            if let Some(kind) = self.send_error {
                return Err(SacnError::Io(std::io::Error::from(kind)));
            }
            self.universes.remove(&universe);
            Ok(())
        }
    }

    /// A universe that stops being published is terminated and dropped from the source, while
    /// universes still published are neither terminated nor forgotten.
    #[test]
    fn unpublished_universes_are_terminated() {
        let mut source = FakeTerminator::with_universes(&[1, 2]);
        let mut registered = DestinationsByUniverse::from_iter(
            [1, 2].map(|u| (u, vec![frame_destination(&frame(u), SACN_PORT).unwrap()])),
        );

        terminate_removed_destinations(&mut source, &mut registered, &[frame(1)], SACN_PORT);

        assert_eq!(registered.keys().copied().collect::<Vec<_>>(), [1]);
        assert_eq!(source.universes, HashSet::from([1]));
        assert_eq!(source.terminated, vec![2]);
    }

    /// A termination that cannot be sent leaves the universe registered so the next tick retries
    /// it, keeping the worker's bookkeeping in step with the source's discovery list.
    #[test]
    fn failed_termination_is_retried() {
        let mut source = FakeTerminator::with_universes(&[2]);
        source.send_error = Some(std::io::ErrorKind::NetworkUnreachable);
        let mut registered = DestinationsByUniverse::from_iter(
            [2].map(|u| (u, vec![frame_destination(&frame(u), SACN_PORT).unwrap()])),
        );

        terminate_removed_destinations(&mut source, &mut registered, &[], SACN_PORT);
        assert_eq!(registered.keys().copied().collect::<Vec<_>>(), [2]);

        source.send_error = None;
        terminate_removed_destinations(&mut source, &mut registered, &[], SACN_PORT);

        assert!(registered.is_empty());
        assert!(source.universes.is_empty());
        assert_eq!(source.terminated, vec![2, 2]);
    }

    /// A universe the source already dropped is forgotten instead of being retried forever.
    #[test]
    fn universe_unknown_to_source_is_forgotten() {
        let mut source = FakeTerminator::default();
        let mut registered = DestinationsByUniverse::from_iter(
            [3].map(|u| (u, vec![frame_destination(&frame(u), SACN_PORT).unwrap()])),
        );

        terminate_removed_destinations(&mut source, &mut registered, &[], SACN_PORT);

        assert!(registered.is_empty());
        assert_eq!(source.terminated, vec![3]);
    }

    /// Even with no empty tick, a new show routing the same universe to another receiver
    /// ends the previous receiver's stream before the new levels go out.
    #[test]
    fn replacement_retires_only_the_old_destination() {
        use sacn::packet::{AcnRootLayerProtocol, E131RootLayerData};
        let socket = || std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let old = socket();
        let new = socket();
        let mut bound = BoundSource {
            source: SacnSource::with_ip("test", sacn_output_bind_addr(Ipv4Addr::LOCALHOST))
                .unwrap(),
            streams: DestinationsByUniverse::new(),
        };
        bound.source.set_is_sending_discovery(false);
        let client = SacnOutputClient::default();
        let frames = vec![SacnFrame {
            unicast_ip: Some(Ipv4Addr::LOCALHOST),
            ..frame(1)
        }];
        client.publish(frames.clone());
        let _ = transmit_tick(
            &mut bound.source,
            &mut bound.streams,
            &client,
            old.local_addr().unwrap().port(),
        );
        let next = client.publisher.for_world();
        next.activate();
        next.publish(frames);
        let _ = transmit_tick(
            &mut bound.source,
            &mut bound.streams,
            &client,
            new.local_addr().unwrap().port(),
        );
        assert_eq!(bound.streams[&1], [new.local_addr().unwrap()]);
        drop(bound);
        for receiver in [old, new] {
            receiver
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut buffer = [0; 1144];
            for terminated in [false, true, true, true] {
                let len = receiver.recv(&mut buffer).unwrap();
                let packet = AcnRootLayerProtocol::parse(&buffer[..len]).unwrap();
                let E131RootLayerData::DataPacket(data) = packet.pdu.data else {
                    panic!("expected levels")
                };
                assert_eq!(data.stream_terminated, terminated);
            }
        }
    }

    /// A synchronized tick sends data followed by a sync packet. Closing the show
    /// without a render ends both streams with three termination packets each.
    #[test]
    fn sync_tick_sends_data_then_sync_and_close_terminates_both_streams() {
        use sacn::packet::{AcnRootLayerProtocol, E131RootLayerData};

        let receiver = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind receiver");
        let port = receiver.local_addr().expect("receiver address").port();
        receiver
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("set timeout");
        let mut source = SacnSource::with_ip("test", sacn_output_bind_addr(Ipv4Addr::LOCALHOST))
            .expect("open sACN source");
        source.set_is_sending_discovery(false);
        let mut registered = DestinationsByUniverse::new();
        let client = SacnOutputClient::default();
        client.publish(
            [1, 2]
                .map(|universe| SacnFrame {
                    unicast_ip: Some(Ipv4Addr::LOCALHOST),
                    ..frame(universe)
                })
                .to_vec(),
        );

        /// Receives every packet sent within the read timeout, as (is_sync, sync address).
        fn packets(receiver: &std::net::UdpSocket) -> Vec<(bool, u16)> {
            let mut buffer = [0u8; 1144];
            let mut packets = Vec::new();
            while let Ok(length) = receiver.recv(&mut buffer) {
                let packet = AcnRootLayerProtocol::parse(&buffer[..length]).expect("parse sACN");
                packets.push(match packet.pdu.data {
                    E131RootLayerData::DataPacket(data) => (false, data.synchronization_address),
                    E131RootLayerData::SynchronizationPacket(sync) => {
                        (true, sync.synchronization_address)
                    }
                    E131RootLayerData::UniverseDiscoveryPacket(_) => continue,
                });
            }
            packets
        }

        let _ = transmit_tick(&mut source, &mut registered, &client, port);
        assert_eq!(packets(&receiver), vec![(false, 0), (false, 0)]);

        client.set_sync_universe(Some(900));
        let _ = transmit_tick(&mut source, &mut registered, &client, port);
        assert_eq!(
            packets(&receiver),
            vec![(false, 900), (false, 900), (true, 900)]
        );
        assert_eq!(registered.keys().copied().collect::<Vec<_>>(), [1, 2]);

        // An empty owner terminates both streams without a render or process exit.
        let old = client.published();
        client.publisher.for_world().activate();
        client.publish((*old).clone());
        let _ = transmit_tick(&mut source, &mut registered, &client, port);
        assert!(registered.is_empty());
        let mut buffer = [0u8; 1144];
        let mut ended = Vec::new();
        while let Ok(length) = receiver.recv(&mut buffer) {
            let packet = AcnRootLayerProtocol::parse(&buffer[..length]).unwrap();
            let E131RootLayerData::DataPacket(data) = packet.pdu.data else {
                panic!("unexpected packet after close");
            };
            assert!(data.stream_terminated);
            ended.push(data.universe);
        }
        ended.sort_unstable();
        assert_eq!(ended, [1, 1, 1, 2, 2, 2]);
    }
}
