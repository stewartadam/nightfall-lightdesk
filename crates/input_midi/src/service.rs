// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nightfall_engine::prelude::FrameWaker;
use nightfall_service_host::prelude::{WorkerSlot, process_singleton};
use nightfall_timecode::prelude::ExternalTimecodeFeed;

use crate::mtc::{MtcDecoder, is_timecode_message};

mod identity;
mod output;

pub(crate) use identity::is_session_key;
use identity::{PortIdentity, number_unit_ports, port_identity};
pub use output::MidiOutputClient;
#[cfg(test)]
pub(crate) use output::MidiOutputMessage;
use output::{InputPairing, MidiOutputWorker};

/// One connected MIDI input port and the physical unit behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiPortInfo {
    /// OS port ID, unique among connected ports, which events and feedback are addressed by.
    pub port: String,
    /// Device model name, without the instance number or address the OS adds to tell
    /// identical units apart.
    pub model: String,
    /// Key that stays with the physical unit across replugs where the OS allows, such as its
    /// USB serial or USB port.
    pub unit: String,
    /// Key naming the USB port the unit is plugged into, which tells apart units that share
    /// a serial; `None` without a USB device behind the port.
    pub location: Option<String>,
    /// Key naming the model and which of its ports this is, from its USB IDs, which every OS
    /// reports alike; `None` without a USB device behind the port.
    pub hardware: Option<String>,
}

/// Raw MIDI event emitted by the process-lifetime MIDI service.
#[derive(Debug, Clone)]
pub struct MidiInputEvent {
    /// OS port ID of the input that received the event.
    pub port: String,
    /// MIDI status byte (channel + message type).
    pub channel: u8,
    /// Note or control number.
    pub note: u8,
    /// Velocity or control value.
    pub velocity: u8,
    /// When the input callback received the message. Tap tempo times taps from it, and
    /// controller mapping mode uses it so input queued before the mode began is not
    /// mistaken for a touch.
    pub received_at: Instant,
}

/// MIDI input client used inside ECS worlds.
#[derive(Clone, Default)]
pub struct MidiInputClient {
    event_tx: Arc<Mutex<Option<tokio::sync::broadcast::Sender<MidiInputEvent>>>>,
    ports: Arc<Mutex<Vec<MidiPortInfo>>>,
}

/// How long the bridge thread sleeps when no MIDI event is waiting. It bounds the latency the
/// bridge adds to each event.
const BRIDGE_IDLE_SLEEP: Duration = Duration::from_millis(1);

impl MidiInputClient {
    /// Subscribe to MIDI input events.
    ///
    /// Each forwarded event wakes `waker`, so the engine handles it without waiting for the next
    /// render.
    pub fn subscribe(
        &self,
        waker: Option<FrameWaker>,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<MidiInputEvent>> {
        self.subscribe_with_bridge_done_signal(waker, None)
    }

    fn subscribe_with_bridge_done_signal(
        &self,
        waker: Option<FrameWaker>,
        bridge_done_tx: Option<std::sync::mpsc::Sender<()>>,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<MidiInputEvent>> {
        let event_tx = self
            .event_tx
            .lock()
            .ok()
            .and_then(|event_tx| event_tx.clone())?;
        let mut broadcast_rx = event_tx.subscribe();
        let (event_mpsc_tx, event_mpsc_rx) = tokio::sync::mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("midi-input-bridge".to_string())
            .spawn(move || {
                loop {
                    if event_mpsc_tx.is_closed() {
                        break;
                    }
                    match broadcast_rx.try_recv() {
                        Ok(event) => {
                            if event_mpsc_tx.send(event).is_err() {
                                break;
                            }
                            if let Some(waker) = &waker {
                                waker.wake();
                            }
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
                        Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                            std::thread::sleep(BRIDGE_IDLE_SLEEP);
                        }
                    }
                }
                if let Some(bridge_done_tx) = bridge_done_tx {
                    let _ = bridge_done_tx.send(());
                }
            })
            .expect("failed to spawn MIDI input bridge thread");
        Some(event_mpsc_rx)
    }

    #[cfg(test)]
    fn subscribe_with_exit_notifier(
        &self,
    ) -> Option<(
        tokio::sync::mpsc::UnboundedReceiver<MidiInputEvent>,
        std::sync::mpsc::Receiver<()>,
    )> {
        let (bridge_done_tx, bridge_done_rx) = std::sync::mpsc::channel();
        let event_mpsc_rx = self.subscribe_with_bridge_done_signal(None, Some(bridge_done_tx))?;
        Some((event_mpsc_rx, bridge_done_rx))
    }

    /// Returns the currently connected MIDI input ports, in discovery order.
    pub fn ports(&self) -> Vec<MidiPortInfo> {
        self.ports
            .lock()
            .map(|ports| ports.clone())
            .unwrap_or_default()
    }

    /// Publishes the worker's event sender and connected ports to clients.
    pub(crate) fn set_state(
        &self,
        event_tx: Option<tokio::sync::broadcast::Sender<MidiInputEvent>>,
        ports: Vec<MidiPortInfo>,
    ) {
        if let Ok(mut sender_slot) = self.event_tx.lock() {
            *sender_slot = event_tx;
        }
        if let Ok(mut current) = self.ports.lock() {
            *current = ports;
        }
    }
}

/// MIDI input port identity shown to users and used for connection matching.
struct MidiPortDescriptor<P> {
    port: P,
    id: String,
    name: String,
}

type MidiDeviceInfo = MidiPortDescriptor<midir::MidiInputPort>;

/// Live MIDI connection state keyed by stable device id.
///
/// The generic connection type keeps refresh logic testable without opening real MIDI ports.
struct ConnectedMidiPort<C> {
    id: String,
    name: String,
    connection: C,
}

impl<C> ConnectedMidiPort<C> {
    fn new(id: String, name: String, connection: C) -> Self {
        Self {
            id,
            name,
            connection,
        }
    }
}

/// Refresh-driven MIDI worker state.
///
/// This worker does not own a dedicated listener thread; callers drive discovery by invoking
/// `refresh`, which reconciles the current connection set against the latest discovery snapshot.
pub(crate) struct MidiInputWorker {
    /// Broadcast sender for distributing MIDI events into ECS subscribers.
    pub(crate) event_tx: tokio::sync::broadcast::Sender<MidiInputEvent>,
    /// Connected input ports as of the last refresh.
    pub(crate) ports: Vec<MidiPortInfo>,
    /// Identity of each discovered input port by port ID, looked up once per port.
    identities: HashMap<String, PortIdentity>,
    discovery_input: Option<midir::MidiInput>,
    topology_change_rx: Option<std::sync::mpsc::Receiver<()>>,
    last_discovery_error: Option<String>,
    connections: Vec<ConnectedMidiPort<midir::MidiInputConnection<()>>>,
    /// Name of the only port to connect to, or `None` to connect to every discovered port.
    input_port: Option<String>,
    /// Outputs paired with the connected inputs, for controller feedback.
    pub(crate) output: MidiOutputWorker,
    /// Receives MIDI timecode decoded from any connected port.
    timecode_feed: ExternalTimecodeFeed,
}

impl MidiInputWorker {
    /// Starts a worker that connects to `input_port` only, or to every port when `None`, and
    /// publishes MIDI timecode it receives to `timecode_feed`.
    pub(crate) fn spawn(
        input_port: Option<String>,
        timecode_feed: ExternalTimecodeFeed,
    ) -> Option<Self> {
        let (event_tx, _) = tokio::sync::broadcast::channel(1024);
        let mut worker = Self {
            event_tx,
            ports: Vec::new(),
            identities: HashMap::new(),
            discovery_input: None,
            topology_change_rx: nightfall_coremidi_hotplug::spawn_device_update_listener(),
            last_discovery_error: None,
            connections: Vec::new(),
            input_port,
            output: MidiOutputWorker::spawn(),
            timecode_feed,
        };
        worker.refresh();
        tracing::info!("Connected to {} MIDI device(s)", worker.connections.len());
        Some(worker)
    }

    pub(crate) fn shutdown(&mut self) {
        self.connections.clear();
        self.output.close_all();
    }

    pub(crate) fn is_alive(&self) -> bool {
        true
    }

    pub(crate) fn refresh(&mut self) -> bool {
        if topology_changed(&self.topology_change_rx) {
            self.discovery_input = None;
            self.output.reconnect_all();
        }

        if self.discovery_input.is_none() {
            match create_discovery_input() {
                Ok(midi_input) => {
                    self.discovery_input = Some(midi_input);
                    if let Some(previous_error) = self.last_discovery_error.take() {
                        tracing::info!("MIDI discovery recovered after error: {}", previous_error);
                    }
                }
                Err(error) => {
                    if self.last_discovery_error.as_deref() != Some(error.as_str()) {
                        tracing::warn!(
                            "Failed to create MIDI input for discovery; MIDI disabled until a later scan succeeds: {}",
                            error
                        );
                        self.last_discovery_error = Some(error);
                    }

                    let had_devices = !self.ports.is_empty() || !self.connections.is_empty();
                    self.shutdown();
                    self.ports.clear();
                    return had_devices;
                }
            }
        } else if let Some(previous_error) = self.last_discovery_error.take() {
            tracing::info!("MIDI discovery recovered after error: {}", previous_error);
        }

        let discovered_ports: Vec<MidiDeviceInfo> = self
            .discovery_input
            .as_ref()
            .map(discover_ports)
            .unwrap_or_default()
            .into_iter()
            .filter(|port| port_allowed(self.input_port.as_deref(), &port.name))
            .collect();
        // Ports are numbered within their unit over every discovered port, not just those
        // that connected, so a port that failed to open does not shift its siblings.
        let keys: Vec<String> = discovered_ports
            .iter()
            .map(|port| cache_key(&port.id, &port.name))
            .collect();
        let mut ordered: Vec<PortIdentity> = discovered_ports
            .iter()
            .zip(&keys)
            .map(|(port, key)| {
                self.identities
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| port_identity(&port.id, &port.name))
            })
            .collect();
        number_unit_ports(&mut ordered);
        self.identities = keys.into_iter().zip(ordered).collect();
        let event_tx = self.event_tx.clone();
        let timecode_feed = self.timecode_feed.clone();
        let changed = refresh_connections(&mut self.connections, discovered_ports, |port, name| {
            connect_to_port(&port, name, &event_tx, &timecode_feed)
        });
        let (ports, pairings) = connected_ports(&self.connections, &self.identities);
        self.output.refresh(&pairings);
        if self.ports != ports {
            tracing::info!(
                previous_ports = ?self.ports,
                current_ports = ?ports,
                "MIDI device list changed"
            );
            self.ports = ports;
            return true;
        }
        changed
    }
}

/// Enumerate available MIDI input ports with user-facing port names.
fn create_discovery_input() -> Result<midir::MidiInput, String> {
    midir::MidiInput::new("nightfall-discovery").map_err(|error| error.to_string())
}

fn topology_changed(topology_change_rx: &Option<std::sync::mpsc::Receiver<()>>) -> bool {
    topology_change_rx.as_ref().is_some_and(|receiver| {
        let mut changed = false;
        while receiver.try_recv().is_ok() {
            changed = true;
        }
        changed
    })
}

/// Returns whether a port may be connected under an optional exclusive port name.
fn port_allowed(input_port: Option<&str>, port_name: &str) -> bool {
    input_port.is_none_or(|input_port| input_port == port_name)
}

fn discover_ports(midi_in: &midir::MidiInput) -> Vec<MidiDeviceInfo> {
    midi_in
        .ports()
        .into_iter()
        .filter_map(|port| {
            let id = port.id();
            midi_in
                .port_name(&port)
                .ok()
                .filter(|name| !output::is_own_feedback_port(name))
                .map(|name| MidiDeviceInfo { port, id, name })
        })
        .collect()
}

/// Key of the identity cache: OS port IDs can be reused by another device after a replug, so
/// the name is part of the key.
fn cache_key(id: &str, name: &str) -> String {
    format!("{id}\u{0}{name}")
}

/// Reconcile the retained connection set against the latest discovered ports.
///
/// Connections stay in a `Vec` so the worker can preserve discovery order and duplicate device
/// names while still keying reconciliation by the stable port id. A connection whose port now
/// carries a different name is reopened, since the ID then belongs to another device, or an
/// output now serves another input.
///
/// `connect` receives the port and the descriptor's name.
fn refresh_connections<P, C>(
    connections: &mut Vec<ConnectedMidiPort<C>>,
    discovered_ports: Vec<MidiPortDescriptor<P>>,
    mut connect: impl FnMut(P, String) -> Option<C>,
) -> bool {
    let discovered_order: HashMap<String, usize> = discovered_ports
        .iter()
        .enumerate()
        .map(|(index, device)| (device.id.clone(), index))
        .collect();
    let discovered: HashSet<(&str, &str)> = discovered_ports
        .iter()
        .map(|device| (device.id.as_str(), device.name.as_str()))
        .collect();

    let previous_connection_count = connections.len();
    connections.retain(|connection| {
        discovered.contains(&(connection.id.as_str(), connection.name.as_str()))
    });

    let mut existing_ids: HashSet<String> = connections
        .iter()
        .map(|connection| connection.id.clone())
        .collect();
    let mut added_connection = false;

    for device in discovered_ports {
        if existing_ids.contains(device.id.as_str()) {
            continue;
        }

        let device_id = device.id;
        let device_name = device.name;
        if let Some(connection) = connect(device.port, device_name.clone()) {
            connections.push(ConnectedMidiPort::new(
                device_id.clone(),
                device_name,
                connection,
            ));
            existing_ids.insert(device_id);
            added_connection = true;
        }
    }

    connections.sort_by_key(|connection| {
        discovered_order
            .get(connection.id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });

    previous_connection_count != connections.len() || added_connection
}

/// Describes the connected input ports, in discovery order, from the identity cache, both
/// as clients see them and as output pairing needs them.
fn connected_ports<C>(
    connections: &[ConnectedMidiPort<C>],
    identities: &HashMap<String, PortIdentity>,
) -> (Vec<MidiPortInfo>, Vec<InputPairing>) {
    connections
        .iter()
        .map(|connection| {
            let identity = identities
                .get(&cache_key(&connection.id, &connection.name))
                .cloned()
                .unwrap_or_else(|| port_identity(&connection.id, &connection.name));
            let pairing = InputPairing {
                port: connection.id.clone(),
                base: identity.base.clone(),
                pairing: identity.pairing,
            };
            let port = MidiPortInfo {
                port: connection.id.clone(),
                model: identity.base,
                unit: identity.unit,
                location: identity.location,
                hardware: identity.hardware,
            };
            (port, pairing)
        })
        .unzip()
}

/// Open one MIDI input connection and forward incoming messages onto `event_tx`.
///
/// MIDI timecode is decoded here instead, with its own decoder per connection, and published to
/// `timecode_feed`. It streams continuously, so it is kept out of the control event stream.
fn connect_to_port(
    port: &midir::MidiInputPort,
    device_name: String,
    event_tx: &tokio::sync::broadcast::Sender<MidiInputEvent>,
    timecode_feed: &ExternalTimecodeFeed,
) -> Option<midir::MidiInputConnection<()>> {
    let mut midi_in = match midir::MidiInput::new("nightfall") {
        Ok(midi_in) => midi_in,
        Err(error) => {
            tracing::error!(
                "Failed to create MIDI input; ignoring MIDI port '{}' until the next scan: {}",
                device_name,
                error
            );
            return None;
        }
    };
    midi_in.ignore(midir::Ignore::None);

    let port_id = port.id();
    let event_tx = event_tx.clone();
    let timecode_feed = timecode_feed.clone();
    let mut mtc_decoder = MtcDecoder::default();
    let connection = midi_in.connect(
        port,
        "nightfall-input",
        move |_timestamp, message, _| {
            let received_at = Instant::now();
            if is_timecode_message(message) {
                if let Some(frame) = mtc_decoder.decode(message, received_at) {
                    timecode_feed.publish(frame);
                }
            } else if message.len() >= 3 {
                let _ = event_tx.send(MidiInputEvent {
                    port: port_id.clone(),
                    channel: message[0],
                    note: message[1],
                    velocity: message[2],
                    received_at,
                });
            } else if message.len() >= 2 {
                let _ = event_tx.send(MidiInputEvent {
                    port: port_id.clone(),
                    channel: message[0],
                    note: message[1],
                    velocity: 0,
                    received_at,
                });
            }
        },
        (),
    );

    match connection {
        Ok(connection) => Some(connection),
        Err(error) => {
            tracing::error!(
                "Failed to connect to MIDI port '{}'; ignoring it until the next scan: {}",
                device_name,
                error
            );
            None
        }
    }
}

/// Process-lifetime MIDI input service host.
pub struct MidiInputService {
    slot: WorkerSlot<MidiInputWorker>,
    client: MidiInputClient,
    output_client: MidiOutputClient,
    input_port: Mutex<Option<String>>,
    timecode_feed: ExternalTimecodeFeed,
}

impl MidiInputService {
    fn new() -> Self {
        Self {
            slot: WorkerSlot::new(),
            client: MidiInputClient::default(),
            output_client: MidiOutputClient::default(),
            input_port: Mutex::new(None),
            timecode_feed: ExternalTimecodeFeed::default(),
        }
    }

    /// Feed receiving MIDI timecode from every connected port, kept across worker restarts.
    pub fn timecode_feed(&self) -> ExternalTimecodeFeed {
        self.timecode_feed.clone()
    }

    /// Restricts MIDI input to the named port, or to every port when `None`.
    ///
    /// A running worker drops connections to other ports on its next refresh.
    pub fn set_input_port(&self, input_port: Option<String>) {
        if let Ok(mut current) = self.input_port.lock() {
            current.clone_from(&input_port);
        }
        self.slot.with_worker(|worker| {
            if let Some(worker) = worker {
                worker.input_port = input_port;
            }
        });
    }

    /// Ensure a process-lifetime MIDI worker is running.
    pub fn ensure_started(&self) -> bool {
        let input_port = self
            .input_port
            .lock()
            .map(|input_port| input_port.clone())
            .unwrap_or_default();
        let has_worker = self.slot.ensure(
            || MidiInputWorker::spawn(input_port, self.timecode_feed.clone()),
            |worker| worker.shutdown(),
            |worker| worker.is_alive(),
        );
        let (sender, devices) = self.slot.with_worker(|worker| {
            self.output_client
                .set_worker(worker.as_ref().map(|worker| &worker.output));
            if let Some(worker) = worker {
                (Some(worker.event_tx.clone()), worker.ports.clone())
            } else {
                (None, Vec::new())
            }
        });
        self.client.set_state(sender, devices);
        has_worker
    }

    /// Cloneable MIDI input client for insertion into ECS worlds.
    pub fn client(&self) -> MidiInputClient {
        self.client.clone()
    }

    /// Cloneable client that sends feedback to the outputs paired with input devices.
    pub fn output_client(&self) -> MidiOutputClient {
        self.output_client.clone()
    }

    /// Refresh connected devices for the running worker and publish updated state.
    pub fn refresh(&self) -> bool {
        let has_worker = self.ensure_started();
        if !has_worker {
            self.client.set_state(None, Vec::new());
            return false;
        }

        let (sender, devices, changed) = self.slot.with_worker(|worker| {
            let worker = worker.expect("MIDI worker should be present after ensure_started");
            let changed = worker.refresh();
            (Some(worker.event_tx.clone()), worker.ports.clone(), changed)
        });
        self.client.set_state(sender, devices);
        changed
    }

    /// Shutdown process-lifetime worker.
    pub fn shutdown(&self) {
        self.slot.shutdown(|worker| worker.shutdown());
        self.client.set_state(None, Vec::new());
        self.output_client.set_worker(None);
    }
}

impl Drop for MidiInputService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Return the process-wide MIDI input service.
pub fn process_midi_input_service() -> &'static MidiInputService {
    static PROCESS_SERVICE: OnceLock<MidiInputService> = OnceLock::new();
    process_singleton(&PROCESS_SERVICE, MidiInputService::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test MIDI connection handle that records whether it has been closed.
    #[derive(Debug, PartialEq, Eq)]
    struct TestConnection(&'static str);

    /// Returns the names of the retained connections, in order.
    fn connection_names<C>(connections: &[ConnectedMidiPort<C>]) -> Vec<String> {
        connections
            .iter()
            .map(|connection| connection.name.clone())
            .collect()
    }

    #[test]
    fn midi_bridge_thread_exits_after_receiver_drop_on_repeated_subscriptions() {
        let client = MidiInputClient::default();
        let (event_tx, _) = tokio::sync::broadcast::channel::<MidiInputEvent>(16);
        client.set_state(Some(event_tx), Vec::new());

        for _ in 0..64 {
            let (event_rx, bridge_done_rx) = client
                .subscribe_with_exit_notifier()
                .expect("subscription should be created");
            drop(event_rx);
            bridge_done_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("bridge thread should exit after receiver drop");
        }
    }

    #[test]
    fn refresh_connections_adds_and_removes_devices() {
        let mut connections = vec![
            ConnectedMidiPort::new(
                "port-a".to_string(),
                "controller-a".to_string(),
                TestConnection("existing"),
            ),
            ConnectedMidiPort::new(
                "stale-port".to_string(),
                "stale-device".to_string(),
                TestConnection("stale"),
            ),
        ];

        let changed = refresh_connections(
            &mut connections,
            vec![
                MidiPortDescriptor {
                    port: "port-a",
                    id: "port-a".to_string(),
                    name: "controller-a".to_string(),
                },
                MidiPortDescriptor {
                    port: "port-b",
                    id: "port-b".to_string(),
                    name: "controller-b".to_string(),
                },
            ],
            |port, _name| Some(TestConnection(port)),
        );

        assert!(changed);
        assert_eq!(
            connection_names(&connections),
            vec!["controller-a", "controller-b"]
        );
        assert_eq!(connections[0].connection, TestConnection("existing"));
        assert_eq!(connections[1].connection, TestConnection("port-b"));
    }

    #[test]
    fn refresh_connections_skips_reconnecting_existing_devices() {
        let mut connections = vec![ConnectedMidiPort::new(
            "port-a".to_string(),
            "controller-a".to_string(),
            TestConnection("existing"),
        )];
        let mut connection_attempts = 0;

        let changed = refresh_connections(
            &mut connections,
            vec![MidiPortDescriptor {
                port: "port-a",
                id: "port-a".to_string(),
                name: "controller-a".to_string(),
            }],
            |_port, _name| {
                connection_attempts += 1;
                Some(TestConnection("new"))
            },
        );

        assert!(!changed);
        assert_eq!(connection_attempts, 0);
        assert_eq!(connections[0].connection, TestConnection("existing"));
    }

    #[test]
    fn refresh_connections_keeps_distinct_ports_with_same_name() {
        let mut connections = vec![ConnectedMidiPort::new(
            "port-a".to_string(),
            "controller".to_string(),
            TestConnection("existing-a"),
        )];

        let changed = refresh_connections(
            &mut connections,
            vec![
                MidiPortDescriptor {
                    port: "port-a",
                    id: "port-a".to_string(),
                    name: "controller".to_string(),
                },
                MidiPortDescriptor {
                    port: "port-b",
                    id: "port-b".to_string(),
                    name: "controller".to_string(),
                },
            ],
            |port, _name| Some(TestConnection(port)),
        );

        assert!(changed);
        assert_eq!(
            connection_names(&connections),
            vec!["controller", "controller"]
        );
        assert_eq!(connections[0].connection, TestConnection("existing-a"));
        assert_eq!(connections[1].connection, TestConnection("port-b"));
    }

    #[test]
    fn refresh_connections_replaces_stale_port_when_name_is_reused() {
        let mut connections = vec![ConnectedMidiPort::new(
            "stale-port".to_string(),
            "controller".to_string(),
            TestConnection("stale"),
        )];
        let mut connection_attempts = 0;

        let changed = refresh_connections(
            &mut connections,
            vec![MidiPortDescriptor {
                port: "fresh-port",
                id: "fresh-port".to_string(),
                name: "controller".to_string(),
            }],
            |port, _name| {
                connection_attempts += 1;
                Some(TestConnection(port))
            },
        );

        assert!(changed);
        assert_eq!(connection_attempts, 1);
        assert_eq!(connection_names(&connections), vec!["controller"]);
        assert_eq!(connections[0].id, "fresh-port");
        assert_eq!(connections[0].connection, TestConnection("fresh-port"));
    }

    /// Verifies an exclusive input port admits only the port with exactly that name, and no
    /// exclusive port admits every port.
    #[test]
    fn port_allowed_matches_only_the_exclusive_port_name() {
        assert!(port_allowed(None, "Any Controller"));
        assert!(port_allowed(Some("E2E Pad"), "E2E Pad"));
        assert!(!port_allowed(Some("E2E Pad"), "E2E Pad 2"));
        assert!(!port_allowed(Some("E2E Pad"), "Other Controller"));
    }
}
