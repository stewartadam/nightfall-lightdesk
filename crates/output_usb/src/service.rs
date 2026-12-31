// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Process-lifetime USB DMX output worker and the hotplug watcher that feeds it.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::ops::ControlFlow;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use bevy_ecs::prelude::Resource;
use futures_util::StreamExt;
use nightfall_engine::prelude::{
    DebugPanicTarget, is_process_shutdown_requested, maybe_trigger_debug_worker_panic,
};
use nightfall_io::prelude::*;
use nightfall_service_host::prelude::{
    FixedRatePeriod, FixedRateWorker, WorkerSlot, process_singleton,
};
use tokio::sync::{Notify, watch};

use crate::device_list::{AttachmentId, AvailableUsbDmxDevices, UsbInventoryUpdates};
use crate::discovery::{DiscoveredDevice, discover_devices};
use crate::driver::{OpenError, Universe, UsbDmxConnection, UsbDmxFamily, WriteOutcome};

/// One universe the worker writes to its USB device on every tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbDmxFrame {
    /// Attachment chosen from the same inventory that the engine resolved targets against.
    pub attachment: AttachmentId,
    /// Channel values.
    pub data: Universe,
}

/// USB DMX output client used inside ECS worlds.
///
/// Engine frames publish the latest composed universes here; the output worker writes
/// whatever was published last on the shared tick grid at the configured output rate.
#[derive(Clone, Default, Resource)]
pub struct UsbDmxOutputClient {
    frames: Arc<Mutex<Arc<Vec<UsbDmxFrame>>>>,
}

impl UsbDmxOutputClient {
    /// Replaces the frames the worker writes from its next tick onwards.
    pub fn publish(&self, frames: Vec<UsbDmxFrame>) {
        if let Ok(mut published) = self.frames.lock() {
            *published = Arc::new(frames);
        }
    }

    /// Returns the frames the worker writes on its next tick.
    pub(crate) fn published(&self) -> Arc<Vec<UsbDmxFrame>> {
        self.frames
            .lock()
            .map(|frames| Arc::clone(&frames))
            .unwrap_or_default()
    }
}

/// Retry a driver that may still be binding to the attached adapter.
const OPEN_RETRY_INTERVAL: Duration = Duration::from_millis(500);

/// Reconcile missed notifications off the output thread, polling faster without a watcher.
const RECONCILE_INTERVAL: Duration = Duration::from_secs(5);

/// Retire a device before scanning, even if the next scan reports the same OS ID and selector.
enum InventoryEvent<D: UsbAdapter> {
    Retire(D::Id),
    Snapshot(Vec<D>),
}

/// Thread handle and shutdown signal for the USB hotplug watcher.
struct UsbHotplugListener {
    stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl UsbHotplugListener {
    /// Signals the watcher to stop and waits for its thread to exit.
    fn shutdown(&mut self) {
        if let Some(stop_tx) = self.stop_tx.take() {
            let _ = stop_tx.send(());
        }
        if let Some(join_handle) = self.join_handle.take() {
            let _ = join_handle.join();
        }
    }
}

/// Worker that writes the latest published USB DMX frames on the shared tick grid, plus the
/// hotplug watcher that reports device changes to it.
pub(crate) struct UsbDmxWorker {
    worker: FixedRateWorker,
    hotplug_listener: UsbHotplugListener,
}

impl UsbDmxWorker {
    /// Starts the hotplug watcher and a worker that writes `client`'s published frames on
    /// every tick of `period`.
    pub(crate) fn spawn(
        inventory: watch::Sender<AvailableUsbDmxDevices>,
        client: UsbDmxOutputClient,
        period: FixedRatePeriod,
    ) -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let rescan = Arc::new(Notify::new());
        let hotplug_listener = spawn_hotplug_listener(tx, rescan.clone())?;
        let mut devices = UsbDmxDevices::new(rx, inventory, rescan);
        let spawned = FixedRateWorker::spawn("usb-dmx-service", period, move || {
            maybe_trigger_debug_worker_panic(DebugPanicTarget::OutputUsbThread);
            if is_process_shutdown_requested() {
                return ControlFlow::Break(());
            }
            devices.write(&client.published());
            ControlFlow::Continue(())
        });
        match spawned {
            Ok(worker) => {
                tracing::debug!("USB DMX service worker started");
                Some(Self {
                    worker,
                    hotplug_listener,
                })
            }
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "Could not start USB DMX output worker; USB DMX output disabled"
                );
                let mut hotplug_listener = hotplug_listener;
                hotplug_listener.shutdown();
                None
            }
        }
    }

    /// Stops the output worker and the hotplug watcher and waits for both to exit.
    pub(crate) fn shutdown(&mut self) {
        self.worker.shutdown();
        self.hotplug_listener.shutdown();
        tracing::debug!("USB DMX service worker exited");
    }

    /// Returns whether the output worker is still running.
    pub(crate) fn is_alive(&self) -> bool {
        self.worker.is_alive()
            && self
                .hotplug_listener
                .join_handle
                .as_ref()
                .is_some_and(|handle| !handle.is_finished())
    }
}

/// Hardware operations the worker needs to identify, open and write an adapter.
trait UsbAdapter {
    type Id: Copy + Eq + Hash;
    type Connection;

    /// Identifies the adapter in hotplug notifications.
    fn id(&self) -> Self::Id;

    /// Describes this adapter for saved-target resolution and the client list.
    fn device_info(&self) -> UsbDmxDeviceInfo;

    /// Indicates whether the OS provides enough information for exact matching.
    fn has_physical_selector(&self) -> bool;

    /// Opens this attachment, remembering a failed USB Pro probe until it disconnects.
    fn open(&self, probe_failed: &mut bool) -> Result<Self::Connection, OpenError>;

    /// Sends the changes since the last successful write.
    fn write(
        connection: &mut Self::Connection,
        written: Option<&Universe>,
        next: &Universe,
    ) -> WriteOutcome;
}

impl UsbAdapter for DiscoveredDevice {
    type Id = nusb::DeviceId;
    type Connection = UsbDmxConnection;

    /// Uses the OS device ID reported by nusb.
    fn id(&self) -> Self::Id {
        self.info.id()
    }

    /// Exposes the same identity used to build the physical selector.
    fn device_info(&self) -> UsbDmxDeviceInfo {
        self.to_device_info()
    }

    /// Without a location, a serial alone cannot identify the adapter across a disconnect.
    fn has_physical_selector(&self) -> bool {
        self.location_key.is_some() || self.serial_number.is_none()
    }

    /// Skips the USB Pro probe for adapters already identified as Open DMX.
    fn open(&self, probe_failed: &mut bool) -> Result<Self::Connection, OpenError> {
        let connection = UsbDmxConnection::open(self, *probe_failed)?;
        *probe_failed = matches!(connection, UsbDmxConnection::OpenDmx(_));
        tracing::info!(
            selector = self.selector(),
            protocol = connection.protocol_name(),
            "USB DMX device connected"
        );
        Ok(connection)
    }

    /// Writes through the protocol selected when the adapter opened.
    fn write(
        connection: &mut Self::Connection,
        written: Option<&Universe>,
        next: &Universe,
    ) -> WriteOutcome {
        connection.write(written, next)
    }
}

/// All state that expires together when an adapter goes away.
struct Attachment<D: UsbAdapter> {
    device: D,
    selector: String,
    connection: Option<D::Connection>,
    written: Option<Universe>,
    retry_at: Option<Instant>,
    probe_failed: bool,
}

impl<D: UsbAdapter> Attachment<D> {
    /// Opens lazily and retries driver binding without enumerating USB again.
    fn open(&mut self) {
        if self.retry_at.is_some_and(|retry| Instant::now() < retry) {
            return;
        }
        match self.device.open(&mut self.probe_failed) {
            Ok(connection) => {
                self.connection = Some(connection);
                self.retry_at = None;
            }
            Err(OpenError::Unavailable | OpenError::Unsupported) => {
                if self.retry_at.is_none() {
                    tracing::warn!(
                        selector = self.selector,
                        "USB DMX device could not be opened; retrying"
                    );
                }
                self.retry_at = Some(Instant::now() + OPEN_RETRY_INTERVAL);
            }
        }
    }
}

/// Finds keys that cannot safely select one device in this inventory.
fn duplicates<T: Eq + Hash + Copy>(keys: impl Iterator<Item = T>) -> HashSet<T> {
    let mut seen = HashSet::new();
    keys.filter(|key| !seen.insert(*key)).collect()
}

/// The service owns the inventory and open handles. Frames can only name a live attachment.
struct UsbDmxDevices<D: UsbAdapter> {
    attached: HashMap<AttachmentId, Attachment<D>>,
    events: Receiver<InventoryEvent<D>>,
    inventory: watch::Sender<AvailableUsbDmxDevices>,
    rescan: Arc<Notify>,
}

impl<D: UsbAdapter> UsbDmxDevices<D> {
    /// Receives discovery results and publishes complete inventories to engine worlds.
    fn new(
        events: Receiver<InventoryEvent<D>>,
        inventory: watch::Sender<AvailableUsbDmxDevices>,
        rescan: Arc<Notify>,
    ) -> Self {
        Self {
            attached: HashMap::new(),
            events,
            inventory,
            rescan,
        }
    }

    /// Keeps handles for unchanged devices only. An ambiguous selector never gets an output ID.
    fn reconcile(&mut self, devices: Vec<D>) {
        let mut previous = std::mem::take(&mut self.attached)
            .into_iter()
            .map(|(id, attachment)| (attachment.device.id(), (id, attachment)))
            .collect::<HashMap<_, _>>();
        let mut snapshot = AvailableUsbDmxDevices {
            devices: devices.iter().map(D::device_info).collect(),
            attachments: HashMap::new(),
        };
        let ambiguous_ids = duplicates(devices.iter().map(D::id));
        let ambiguous_selectors = duplicates(snapshot.devices.iter().map(|info| info.id.as_str()));
        for (device, info) in devices.into_iter().zip(&snapshot.devices) {
            if !device.has_physical_selector()
                || ambiguous_ids.contains(&device.id())
                || ambiguous_selectors.contains(info.id.as_str())
            {
                continue;
            }
            let (id, attachment) = match previous.remove(&device.id()) {
                Some((id, mut attachment)) if attachment.selector == info.id => {
                    attachment.device = device;
                    (id, attachment)
                }
                _ => (
                    AttachmentId::new(),
                    Attachment {
                        device,
                        selector: info.id.clone(),
                        connection: None,
                        written: None,
                        retry_at: None,
                        probe_failed: false,
                    },
                ),
            };
            snapshot.attachments.insert(info.id.clone(), id);
            self.attached.insert(id, attachment);
        }
        snapshot
            .devices
            .sort_by(|a, b| a.label.cmp(&b.label).then(a.id.cmp(&b.id)));
        self.inventory.send_if_modified(|current| {
            if *current == snapshot {
                return false;
            }
            *current = snapshot;
            true
        });
    }

    /// Apply disconnects before opening or writing. Only a full scan can authorize a new ID.
    fn refresh(&mut self) {
        loop {
            match self.events.try_recv() {
                Ok(InventoryEvent::Retire(id)) => self.attached.retain(|_, a| a.device.id() != id),
                Ok(InventoryEvent::Snapshot(devices)) => self.reconcile(devices),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    if !self.inventory.borrow().devices.is_empty() {
                        tracing::warn!("USB discovery stopped; suspending USB DMX output");
                        self.reconcile(Vec::new());
                    }
                    return;
                }
            }
        }
    }

    /// Releases idle handles and writes changed frames through their original attachment.
    fn write(&mut self, frames: &[UsbDmxFrame]) {
        self.refresh();
        for (id, device) in &mut self.attached {
            if !frames.iter().any(|frame| frame.attachment == *id) {
                device.connection = None;
                device.written = None;
            }
        }
        for frame in frames {
            let id = frame.attachment;
            // A slow write on another adapter may have spanned a disconnect.
            self.refresh();
            let Some(mut device) = self.attached.get_mut(&id) else {
                continue;
            };
            if device.connection.is_none() {
                device.open();
                // A slow serial probe can span a disconnect too.
                self.refresh();
                let Some(current) = self.attached.get_mut(&id) else {
                    continue;
                };
                device = current;
            }
            let Some(connection) = device.connection.as_mut() else {
                continue;
            };
            if device.written.as_ref() == Some(&frame.data) {
                continue;
            }
            match D::write(connection, device.written.as_ref(), &frame.data) {
                WriteOutcome::Written => device.written = Some(frame.data),
                WriteOutcome::Failed => device.written = None,
                WriteOutcome::Disconnected => {
                    tracing::warn!(
                        selector = device.selector,
                        "USB DMX device disconnected; refreshing inventory"
                    );
                    self.attached.remove(&id);
                    self.rescan.notify_one();
                }
            }
        }
    }
}

/// Scans on startup and hotplug, with periodic reconciliation for missed notifications.
/// Keeps routine inventory scans off the engine and output threads.
fn spawn_hotplug_listener(
    updates: Sender<InventoryEvent<DiscoveredDevice>>,
    rescan: Arc<Notify>,
) -> Option<UsbHotplugListener> {
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let join_handle = thread::Builder::new()
        .name("nightfall-usb-hotplug-listener".to_string())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build USB hotplug listener");
            runtime.block_on(watch_inventory(updates, rescan, stop_rx));
        })
        .map_err(|error| tracing::warn!(%error, "Could not start USB discovery; USB DMX disabled"))
        .ok()?;
    Some(UsbHotplugListener {
        stop_tx: Some(stop_tx),
        join_handle: Some(join_handle),
    })
}

/// Watches before the first scan so an unplug during startup cannot be lost.
async fn watch_inventory(
    updates: Sender<InventoryEvent<DiscoveredDevice>>,
    rescan: Arc<Notify>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    let mut watcher = nusb::watch_devices()
        .map_err(|error| {
            tracing::warn!(%error, "USB hotplug unavailable; polling for adapters");
        })
        .ok();
    loop {
        let devices = discover_devices();
        let interval = if watcher.is_some() && devices.is_some() {
            RECONCILE_INTERVAL
        } else {
            OPEN_RETRY_INTERVAL
        };
        if let Some(devices) = devices
            && updates.send(InventoryEvent::Snapshot(devices)).is_err()
        {
            return;
        }
        tokio::select! {
            _ = &mut stop => return,
            _ = rescan.notified() => (),
            _ = tokio::time::sleep(interval) => (),
            change = next_adapter_change(watcher.as_mut()) => match change {
                Some(id) => {
                    if updates.send(InventoryEvent::Retire(id)).is_err() {
                        return;
                    }
                }
                None => {
                    tracing::warn!("USB hotplug stream ended; polling for adapters");
                    watcher = None;
                }
            }
        }
    }
}

/// A connection can replace an adapter whose removal was missed. Invalidate either event's ID.
async fn next_adapter_change(
    watcher: Option<&mut nusb::hotplug::HotplugWatch>,
) -> Option<nusb::DeviceId> {
    use nusb::hotplug::HotplugEvent;

    let Some(watcher) = watcher else {
        return std::future::pending().await;
    };
    while let Some(event) = watcher.next().await {
        match event {
            HotplugEvent::Connected(device) => {
                if UsbDmxFamily::from_usb_id(device.vendor_id(), device.product_id()).is_some() {
                    return Some(device.id());
                }
            }
            HotplugEvent::Disconnected(id) => return Some(id),
        }
    }
    None
}

/// Process-lifetime USB DMX output service host.
pub struct UsbDmxOutputService {
    slot: WorkerSlot<UsbDmxWorker>,
    client: UsbDmxOutputClient,
    inventory: watch::Sender<AvailableUsbDmxDevices>,
    period: FixedRatePeriod,
}

impl UsbDmxOutputService {
    /// Creates a service whose worker writes at the default DMX output rate until settings
    /// arrive.
    fn new() -> Self {
        Self {
            slot: WorkerSlot::new(),
            client: UsbDmxOutputClient::default(),
            inventory: watch::channel(AvailableUsbDmxDevices::default()).0,
            period: FixedRatePeriod::new(IoRuntimeSettings::default().dmx_output_interval()),
        }
    }

    /// Ensure a process-lifetime USB DMX worker is running.
    pub fn ensure_started(&self) -> bool {
        let inventory = self.inventory.clone();
        let client = self.client.clone();
        let period = self.period.clone();
        self.slot.ensure(
            move || UsbDmxWorker::spawn(inventory.clone(), client.clone(), period.clone()),
            |worker| worker.shutdown(),
            |worker| worker.is_alive(),
        )
    }

    /// Writes on the DMX output rate from `settings`, retiming a running worker in place.
    pub fn sync_with_settings(&self, settings: &IoRuntimeSettings) {
        self.period.set(settings.dmx_output_interval());
    }

    /// Cloneable USB DMX output client for insertion into ECS worlds.
    pub fn client(&self) -> UsbDmxOutputClient {
        self.client.clone()
    }

    /// Gives each engine world the latest complete snapshot, including on a late subscription.
    pub(crate) fn subscribe_inventory(&self) -> UsbInventoryUpdates {
        let mut updates = self.inventory.subscribe();
        updates.mark_changed();
        UsbInventoryUpdates(updates)
    }

    /// Shutdown process-lifetime worker.
    pub fn shutdown(&self) {
        self.slot.shutdown(|worker| worker.shutdown());
        self.client.publish(Vec::new());
        self.inventory
            .send_replace(AvailableUsbDmxDevices::default());
    }
}

impl Drop for UsbDmxOutputService {
    /// Stops the worker when the service is dropped.
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Return the process-wide USB DMX output service.
pub fn process_usb_dmx_output_service() -> &'static UsbDmxOutputService {
    static PROCESS_SERVICE: OnceLock<UsbDmxOutputService> = OnceLock::new();
    process_singleton(&PROCESS_SERVICE, UsbDmxOutputService::new)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use bevy_app::{App, Update};
    use bevy_ecs::schedule::IntoScheduleConfigs;
    use nightfall_dmx::prelude::*;
    use nightfall_fixtures::prelude::*;

    use super::*;
    use crate::{
        AvailableUsbDmxDevices, UsbDmxTargetStates,
        device_list::refresh_available_usb_dmx_devices,
        output::output,
        targets::resolve_usb_dmx_target_states,
        targets::test_support::{target, udmx_device},
    };

    /// Records opens and writes on a simulated adapter without touching the host USB bus.
    #[derive(Clone, Default)]
    struct FakeAdapter {
        port: &'static str,
        os_id: Option<&'static str>,
        opens: Rc<Cell<usize>>,
        unavailable: Rc<Cell<bool>>,
        disconnected: Rc<Cell<bool>>,
        retire_on_open: Option<Sender<InventoryEvent<FakeAdapter>>>,
        writes: Rc<RefCell<Vec<u8>>>,
    }

    impl UsbAdapter for FakeAdapter {
        type Id = &'static str;
        type Connection = Self;

        /// Uses the port as the fake OS device ID for hotplug events.
        fn id(&self) -> Self::Id {
            self.os_id.unwrap_or(self.port)
        }

        /// Both adapters have the same vendor, product and serial.
        fn device_info(&self) -> UsbDmxDeviceInfo {
            udmx_device(self.port)
        }

        /// A missing port simulates a serial-only identity.
        fn has_physical_selector(&self) -> bool {
            !self.port.is_empty()
        }

        /// Simulates the driver binding late or a disconnect during a slow probe.
        fn open(&self, probe_failed: &mut bool) -> Result<Self::Connection, OpenError> {
            self.opens.set(self.opens.get() + 1);
            if self.unavailable.get() {
                return Err(OpenError::Unavailable);
            }
            if let Some(tx) = &self.retire_on_open {
                tx.send(InventoryEvent::Retire(self.id())).unwrap();
            }
            *probe_failed = true;
            Ok(self.clone())
        }

        /// Records only frames that actually reach the simulated adapter.
        fn write(
            connection: &mut Self::Connection,
            _: Option<&Universe>,
            next: &Universe,
        ) -> WriteOutcome {
            if connection.disconnected.get() {
                return WriteOutcome::Disconnected;
            }
            connection.writes.borrow_mut().push(next[0]);
            WriteOutcome::Written
        }
    }

    /// Builds a service with deterministic discovery events and no background threads.
    fn fake_worker(
        devices: &[FakeAdapter],
    ) -> (
        UsbDmxDevices<FakeAdapter>,
        Sender<InventoryEvent<FakeAdapter>>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut worker = UsbDmxDevices::new(
            rx,
            watch::channel(AvailableUsbDmxDevices::default()).0,
            Arc::new(Notify::new()),
        );
        worker.reconcile(devices.to_vec());
        (worker, tx)
    }

    /// Publishes the first target through the real inventory, resolution and output systems.
    fn publishing_app(worker: &UsbDmxDevices<FakeAdapter>) -> (App, UsbDmxOutputClient) {
        let targets = vec![target("left", "1"), target("right", "2")];
        let client = UsbDmxOutputClient::default();
        let mut app = App::new();
        let mut updates = worker.inventory.subscribe();
        updates.mark_changed();
        app.insert_resource(client.clone())
            .insert_resource(UsbInventoryUpdates(updates))
            .init_resource::<AvailableUsbDmxDevices>()
            .init_resource::<UsbDmxTargetStates>()
            .init_resource::<IoRuntimeSettings>()
            .init_resource::<OutputDmxFrames>()
            .add_systems(
                Update,
                (
                    refresh_available_usb_dmx_devices,
                    resolve_usb_dmx_target_states,
                    output,
                )
                    .chain(),
            );
        app.world_mut()
            .resource_mut::<OutputDmxFrames>()
            .set(vec![OutputDmxFrame {
                transport: targets[0].output_transport(),
                universe: 1,
                channels: [42; MAX_CHANNELS_PER_UNIVERSE],
            }]);
        app.insert_resource(UsbDmxOutputTargets { targets });
        app.update();
        assert_eq!(client.published().len(), 1);
        (app, client)
    }

    /// Unplug A after publication, reconnect it, then unplug it again with a handle open.
    /// B can only receive frames published for its own target.
    #[test]
    fn unplug_after_publish_never_writes_to_the_remaining_clone() {
        let [a, b] = ["1", "2"].map(|port| FakeAdapter {
            port,
            ..Default::default()
        });
        let (mut worker, tx) = fake_worker(&[a.clone(), b.clone()]);
        let (mut app, client) = publishing_app(&worker);
        let unplug = || {
            tx.send(InventoryEvent::Retire(a.id())).unwrap();
            tx.send(InventoryEvent::Snapshot(vec![b.clone()])).unwrap();
        };
        unplug();
        worker.write(&client.published());
        assert_eq!(b.opens.get(), 0);
        assert!(b.writes.borrow().is_empty());

        app.update();
        assert!(client.published().is_empty());
        worker.write(&client.published());
        assert_eq!(b.opens.get(), 0);

        tx.send(InventoryEvent::Snapshot(vec![a.clone(), b.clone()]))
            .unwrap();
        worker.write(&client.published());
        app.update();
        worker.write(&client.published());
        assert_eq!(a.opens.get(), 1);
        assert_eq!(*a.writes.borrow(), [42]);

        unplug();
        worker.write(&client.published());
        assert_eq!(b.opens.get(), 0);
        assert!(b.writes.borrow().is_empty());

        app.world_mut()
            .resource_mut::<OutputDmxFrames>()
            .set(vec![OutputDmxFrame {
                transport: target("right", "2").output_transport(),
                universe: 1,
                channels: [73; MAX_CHANNELS_PER_UNIVERSE],
            }]);
        app.update();
        worker.write(&client.published());
        assert_eq!(b.opens.get(), 1);
        assert_eq!(*b.writes.borrow(), [73]);
    }

    /// A replacement on the same port must wait for fresh output even if the OS reuses its ID.
    #[test]
    fn replacement_on_same_port_rejects_pre_disconnect_frame() {
        let original = FakeAdapter {
            port: "1",
            ..Default::default()
        };
        let replacement = FakeAdapter {
            port: "1",
            ..Default::default()
        };
        let (mut worker, tx) = fake_worker(std::slice::from_ref(&original));
        let (mut app, client) = publishing_app(&worker);
        let stale = client.published();
        tx.send(InventoryEvent::Retire(original.id())).unwrap();
        tx.send(InventoryEvent::Snapshot(vec![replacement.clone()]))
            .unwrap();
        worker.write(&stale);
        assert_eq!(replacement.opens.get(), 0);
        assert!(replacement.writes.borrow().is_empty());

        app.update();
        assert_ne!(client.published()[0].attachment, stale[0].attachment);
        worker.write(&client.published());
        assert_eq!(replacement.opens.get(), 1);
        assert_eq!(*replacement.writes.borrow(), [42]);
    }

    /// Reconciliation catches a missed unplug, leaving unrelated handles and probe results intact.
    #[test]
    fn reconciliation_preserves_only_continuous_attachments() {
        let [a, b] = ["1", "2"].map(|port| FakeAdapter {
            port,
            ..Default::default()
        });
        let (mut worker, tx) = fake_worker(&[a.clone(), b.clone()]);
        let frames = worker
            .attached
            .keys()
            .map(|&attachment| UsbDmxFrame {
                attachment,
                data: [42; MAX_CHANNELS_PER_UNIVERSE],
            })
            .collect::<Vec<_>>();
        worker.write(&frames);
        let replacement = FakeAdapter {
            port: "1",
            os_id: Some("3"),
            ..Default::default()
        };
        tx.send(InventoryEvent::Snapshot(vec![
            b.clone(),
            replacement.clone(),
        ]))
        .unwrap();
        worker.write(&frames);
        assert_eq!(replacement.opens.get(), 0);
        assert_eq!(b.opens.get(), 1);
        assert_eq!(*b.writes.borrow(), [42]);
        let id = |adapter: &FakeAdapter| {
            worker.inventory.borrow().attachments[&adapter.device_info().id]
        };
        assert!(worker.attached[&id(&b)].probe_failed);
        assert!(!worker.attached[&id(&replacement)].probe_failed);
    }

    /// Neither an ambiguous port nor a serial-only selector can authorize any output.
    #[test]
    fn inventory_rejects_ambiguous_and_unresolved_selectors() {
        let a = FakeAdapter {
            port: "1",
            ..Default::default()
        };
        let b = FakeAdapter {
            port: "1",
            os_id: Some("2"),
            ..Default::default()
        };
        let (mut worker, tx) = fake_worker(std::slice::from_ref(&a));
        let (_, client) = publishing_app(&worker);
        worker.write(&client.published());
        tx.send(InventoryEvent::Snapshot(vec![a, b, FakeAdapter::default()]))
            .unwrap();
        worker.write(&client.published());
        assert!(worker.attached.is_empty());
        assert_eq!(worker.inventory.borrow().devices.len(), 3);
        assert!(worker.inventory.borrow().attachments.is_empty());
    }

    /// An open retry uses the cached descriptor. A write disconnect retires the ID immediately.
    #[test]
    fn retries_driver_binding_but_never_reopens_disconnected_attachment() {
        let a = FakeAdapter {
            port: "1",
            ..Default::default()
        };
        a.unavailable.set(true);
        let (mut worker, tx) = fake_worker(std::slice::from_ref(&a));
        let (mut app, client) = publishing_app(&worker);
        let stale = client.published();
        worker.write(&stale);
        a.unavailable.set(false);
        worker.write(&stale);
        assert_eq!(a.opens.get(), 1);
        worker
            .attached
            .get_mut(&stale[0].attachment)
            .unwrap()
            .retry_at = Some(Instant::now());
        worker.write(&stale);
        assert_eq!(*a.writes.borrow(), [42]);
        a.disconnected.set(true);
        let mut changed = stale.as_ref().clone();
        changed[0].data[0] = 73;
        worker.write(&changed);
        assert!(worker.attached.is_empty());
        a.disconnected.set(false);
        tx.send(InventoryEvent::Snapshot(vec![a.clone()])).unwrap();
        worker.write(&changed);
        assert_eq!(a.opens.get(), 2);
        app.update();
        worker.write(&client.published());
        assert_eq!(*a.writes.borrow(), [42, 42]);
    }

    /// A worker restart cannot resurrect frames retained by the process-wide client.
    #[test]
    fn restarted_worker_requires_new_publication() {
        let adapter = FakeAdapter {
            port: "1",
            ..Default::default()
        };
        let devices = std::slice::from_ref(&adapter);
        let (old, _tx) = fake_worker(devices);
        let (_, client) = publishing_app(&old);
        drop(old);
        let (mut restarted, _tx) = fake_worker(devices);
        restarted.write(&client.published());
        assert_eq!(adapter.opens.get(), 0);
        assert!(adapter.writes.borrow().is_empty());
    }

    /// If two descriptors share an OS ID, a disconnect cannot distinguish them.
    #[test]
    fn conflicting_os_ids_cannot_open_two_handles() {
        let adapters = ["1", "2"].map(|port| FakeAdapter {
            port,
            os_id: Some("duplicate"),
            ..Default::default()
        });
        let (worker, _tx) = fake_worker(&adapters);
        assert!(worker.inventory.borrow().attachments.is_empty());
    }

    /// Losing discovery entirely must leave no handles operating on an unmaintained inventory.
    #[test]
    fn losing_discovery_retires_all_attachments() {
        let a = FakeAdapter {
            port: "1",
            ..Default::default()
        };
        let (mut worker, tx) = fake_worker(std::slice::from_ref(&a));
        let (_, client) = publishing_app(&worker);
        worker.write(&client.published());
        drop(tx);
        worker.write(&client.published());
        assert!(worker.attached.is_empty());
        assert!(worker.inventory.borrow().devices.is_empty());
    }

    /// A disconnect delivered during a slow open cancels the pending write.
    #[test]
    fn disconnect_during_open_prevents_first_write() {
        let (mut worker, tx) = fake_worker(&[]);
        let a = FakeAdapter {
            port: "1",
            retire_on_open: Some(tx),
            ..Default::default()
        };
        worker.reconcile(vec![a.clone()]);
        let (_, client) = publishing_app(&worker);
        worker.write(&client.published());
        assert_eq!(a.opens.get(), 1);
        assert!(a.writes.borrow().is_empty());
        assert!(worker.attached.is_empty());
    }
}
