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
use std::sync::atomic::{AtomicBool, Ordering};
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

/// A revocable reference to a physical attachment, issued for one world's output.
/// Its allocation identifies this binding even when another world uses the same handle.
#[derive(Debug)]
pub(crate) struct OutputBinding {
    pub(crate) attachment: AttachmentId,
    live: AtomicBool,
}

impl OutputBinding {
    /// Creates a distinct binding for a newly published output.
    pub(crate) fn new(attachment: AttachmentId) -> Arc<Self> {
        Arc::new(Self {
            attachment,
            live: AtomicBool::new(true),
        })
    }

    /// Check again after any blocking operation and before starting a transfer.
    pub(crate) fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }

    /// Stops copied frames and continuous refresh without waiting on device I/O.
    pub(crate) fn revoke(&self) {
        self.live.store(false, Ordering::Release);
    }
}

/// One universe and the only live binding allowed to transmit it.
#[derive(Debug, Clone)]
pub(crate) struct UsbDmxFrame {
    pub(crate) binding: Arc<OutputBinding>,
    pub(crate) data: Universe,
}

#[cfg(test)]
impl UsbDmxFrame {
    /// Gives protocol tests a live binding without connecting to the process service.
    pub(crate) fn test(data: Universe) -> Self {
        Self {
            binding: OutputBinding::new(AttachmentId::new()),
            data,
        }
    }
}

/// Only the active world may replace this batch, including with an empty batch.
#[derive(Default)]
struct Publication {
    owner: Option<Arc<()>>,
    // None between cutover and first render. Keep idle handles available during that gap.
    frames: Option<Arc<Vec<UsbDmxFrame>>>,
}

impl Publication {
    /// Revokes outstanding work before changing owners.
    fn clear(&mut self) {
        if let Some(frames) = self.frames.take() {
            for frame in frames.iter() {
                frame.binding.revoke();
            }
        }
    }
}

/// Per-world publisher sharing a process-wide mailbox with the USB worker.
#[derive(Clone, Default, Resource)]
pub struct UsbDmxOutputClient {
    world: Arc<()>,
    publication: Arc<Mutex<Publication>>,
}

impl UsbDmxOutputClient {
    /// Creates a staged publisher without affecting the active world's frames.
    pub fn for_world(&self) -> Self {
        Self {
            world: Arc::new(()),
            publication: self.publication.clone(),
        }
    }

    /// Transfers ownership at successful cutover, even if the next update skips rendering.
    pub(crate) fn activate(&self) {
        let mut publication = self.publication.lock().unwrap();
        publication.clear();
        publication.owner = Some(self.world.clone());
    }

    /// Only the active world may configure shared worker timing.
    pub fn is_active(&self) -> bool {
        self.publication
            .lock()
            .unwrap()
            .owner
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(&self.world, owner))
    }

    /// Reuses continuous bindings and revokes any that disappeared from the new batch.
    pub(crate) fn publish(&self, frames: Vec<(AttachmentId, Universe)>) {
        let mut publication = self.publication.lock().unwrap();
        if !publication
            .owner
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(&self.world, owner))
        {
            return;
        }
        if frames.is_empty()
            && publication
                .frames
                .as_ref()
                .is_some_and(|batch| batch.is_empty())
        {
            return;
        }
        let previous = publication.frames.as_deref().map_or(&[][..], Vec::as_slice);
        for old in previous {
            if !frames.iter().any(|(id, _)| *id == old.binding.attachment) {
                old.binding.revoke();
            }
        }
        publication.frames = Some(Arc::new(
            frames
                .into_iter()
                .map(|(id, data)| {
                    let binding = previous
                        .iter()
                        .find(|old| old.binding.attachment == id)
                        .map_or_else(|| OutputBinding::new(id), |old| old.binding.clone());
                    UsbDmxFrame { binding, data }
                })
                .collect(),
        ));
    }

    /// Borrows no locks while the worker performs blocking I/O.
    fn latest(&self) -> Option<Arc<Vec<UsbDmxFrame>>> {
        self.publication.lock().unwrap().frames.clone()
    }

    /// Returns the current frames for hardware-free assertions.
    #[cfg(test)]
    pub(crate) fn published(&self) -> Arc<Vec<UsbDmxFrame>> {
        self.latest().unwrap_or_default()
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
            if let Some(frames) = client.latest() {
                devices.write(&frames);
            } else {
                devices.refresh();
            }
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
        next: &UsbDmxFrame,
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
        next: &UsbDmxFrame,
    ) -> WriteOutcome {
        connection.write(written, next)
    }
}

/// All state that expires together when an adapter goes away.
struct Attachment<D: UsbAdapter> {
    device: D,
    selector: String,
    connection: Option<D::Connection>,
    binding: Option<Arc<OutputBinding>>,
    written: Option<Universe>,
    retry_at: Option<Instant>,
    probe_failed: bool,
}

impl<D: UsbAdapter> Drop for Attachment<D> {
    /// A continuous writer may already have copied a frame when discovery retires its
    /// handle. Stop that frame without waiting for the next engine publication.
    fn drop(&mut self) {
        if let Some(binding) = &self.binding {
            binding.revoke();
        }
    }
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
                        binding: None,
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
            if !frames.iter().any(|frame| frame.binding.attachment == *id) {
                device.binding = None;
                device.connection = None;
                device.written = None;
            }
        }
        for frame in frames {
            let id = frame.binding.attachment;
            // A slow write on another adapter may have spanned a disconnect.
            self.refresh();
            let Some(mut device) = self.attached.get_mut(&id) else {
                continue;
            };
            if !frame.binding.is_live() {
                continue;
            }
            if device.connection.is_none() {
                device.open();
                // A slow serial probe can span a disconnect too.
                self.refresh();
                let Some(current) = self.attached.get_mut(&id) else {
                    continue;
                };
                device = current;
            }
            if !frame.binding.is_live() {
                continue;
            }
            if device
                .binding
                .as_ref()
                .is_none_or(|prior| !Arc::ptr_eq(prior, &frame.binding))
            {
                device.written = None;
                device.binding = Some(frame.binding.clone());
            }
            let Some(connection) = device.connection.as_mut() else {
                continue;
            };
            if device.written.as_ref() == Some(&frame.data) {
                continue;
            }
            match D::write(connection, device.written.as_ref(), frame) {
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

    /// Sets the interval for the next worker or retimes the running one in place.
    pub(crate) fn set_output_interval(&self, interval: Duration) {
        self.period.set(interval);
    }

    /// Cloneable USB DMX output client for insertion into ECS worlds.
    pub fn client(&self) -> UsbDmxOutputClient {
        self.client.for_world()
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
        self.client.publication.lock().unwrap().clear();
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
        activate_on_open: Option<UsbDmxOutputClient>,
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
            if let Some(next) = &self.activate_on_open {
                next.activate();
            }
            *probe_failed = true;
            Ok(self.clone())
        }

        /// Records only frames that actually reach the simulated adapter.
        fn write(
            connection: &mut Self::Connection,
            _: Option<&Universe>,
            next: &UsbDmxFrame,
        ) -> WriteOutcome {
            if connection.disconnected.get() {
                return WriteOutcome::Disconnected;
            }
            connection.writes.borrow_mut().push(next.data[0]);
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
        let mut targets = vec![target("left", "1")];
        let mut states = UsbDmxTargetStates::default();
        if worker.attached.len() == 2 {
            targets.push(target("right", "2"));
            // Start with an operator-confirmed assignment for the first twin.
            states.confirm(
                "left",
                &targets[0].device,
                worker.inventory.borrow().attachments[&targets[0].device],
            );
        }
        let client = UsbDmxOutputClient::default();
        client.activate();
        let mut app = App::new();
        let mut updates = worker.inventory.subscribe();
        updates.mark_changed();
        app.insert_resource(client.clone())
            .insert_resource(UsbInventoryUpdates(updates))
            .init_resource::<AvailableUsbDmxDevices>()
            .insert_resource(states)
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

    /// Returning to the saved ports cannot restore identity once both attachments were lost.
    #[test]
    fn losing_both_twins_requires_a_choice_even_on_saved_ports() {
        let adapters = ["1", "2"].map(|port| FakeAdapter {
            port,
            ..Default::default()
        });
        let (mut worker, tx) = fake_worker(&adapters);
        let (mut app, client) = publishing_app(&worker);
        for adapter in &adapters {
            tx.send(InventoryEvent::Retire(adapter.id())).unwrap();
        }
        tx.send(InventoryEvent::Snapshot(adapters.to_vec()))
            .unwrap();
        worker.write(&client.published());
        app.update();
        assert!(client.published().is_empty());
        worker.write(&client.published());
        assert!(adapters.iter().all(|adapter| adapter.opens.get() == 0));
    }

    /// The surviving attachment stays assigned while the other twin moves to a new port.
    #[test]
    fn returning_twin_takes_the_only_free_assignment() {
        let [a, b, moved] = ["1", "2", "3"].map(|port| FakeAdapter {
            port,
            ..Default::default()
        });
        let (mut worker, tx) = fake_worker(&[a.clone(), b.clone()]);
        let (mut app, client) = publishing_app(&worker);
        tx.send(InventoryEvent::Retire(a.id())).unwrap();
        tx.send(InventoryEvent::Snapshot(vec![b.clone()])).unwrap();
        worker.write(&client.published());
        app.world_mut().resource_mut::<OutputDmxFrames>().set(
            [("left", "1", 42), ("right", "2", 73)]
                .map(|(name, port, value)| OutputDmxFrame {
                    transport: target(name, port).output_transport(),
                    universe: 1,
                    channels: [value; MAX_CHANNELS_PER_UNIVERSE],
                })
                .to_vec(),
        );
        app.update();
        worker.write(&client.published());
        assert_eq!(*b.writes.borrow(), [73]);
        tx.send(InventoryEvent::Snapshot(vec![moved.clone(), b.clone()]))
            .unwrap();
        worker.write(&client.published());
        app.update();
        worker.write(&client.published());
        assert_eq!(*moved.writes.borrow(), [42]);
        assert_eq!(*b.writes.borrow(), [73]);
        assert_eq!(b.opens.get(), 1);
    }

    /// Cutover must revoke frames already copied by a worker before its first open.
    #[test]
    fn cutover_invalidates_copied_frames_on_healthy_attachments() {
        let a = FakeAdapter {
            port: "1",
            ..Default::default()
        };
        let (mut worker, _tx) = fake_worker(std::slice::from_ref(&a));
        let (_app, client) = publishing_app(&worker);
        let pending = client.published();
        let incoming = client.for_world();
        incoming.activate();
        client.publish(vec![(
            pending[0].binding.attachment,
            [99; MAX_CHANNELS_PER_UNIVERSE],
        )]);
        assert!(incoming.published().is_empty());
        worker.write(&pending);
        assert_eq!(a.opens.get(), 0);
    }

    /// A slow probe cannot start a writer with a retired show's universe.
    #[test]
    fn swapping_during_open_prevents_first_write() {
        let active = UsbDmxOutputClient::default();
        active.activate();
        let adapter = FakeAdapter {
            port: "1",
            activate_on_open: Some(active.for_world()),
            ..Default::default()
        };
        let (mut worker, _tx) = fake_worker(std::slice::from_ref(&adapter));
        let id = worker.inventory.borrow().attachments[&adapter.device_info().id];
        active.publish(vec![(id, [42; MAX_CHANNELS_PER_UNIVERSE])]);
        worker.write(&active.published());
        assert_eq!(adapter.opens.get(), 1);
        assert!(adapter.writes.borrow().is_empty());
    }

    /// Staging cannot replace a batch. After commit the same handle needs a fresh write
    /// even when the universe is identical, so continuous refresh has a live binding.
    #[test]
    fn cutover_reuses_handle_but_republishes_unchanged_data() {
        let adapter = FakeAdapter {
            port: "1",
            ..Default::default()
        };
        let (mut worker, _tx) = fake_worker(std::slice::from_ref(&adapter));
        let (_app, active) = publishing_app(&worker);
        let batch = active.published();
        let id = batch[0].binding.attachment;
        let incoming = active.for_world();
        incoming.publish(vec![(id, [99; MAX_CHANNELS_PER_UNIVERSE])]);
        worker.write(&active.published());
        assert_eq!(*adapter.writes.borrow(), [42]);
        incoming.activate();
        assert!(!batch[0].binding.is_live());
        assert!(incoming.latest().is_none());
        incoming.publish(vec![(id, batch[0].data)]);
        active.publish(Vec::new());
        worker.write(&incoming.published());
        assert_eq!(*adapter.writes.borrow(), [42, 42]);
        assert_eq!(adapter.opens.get(), 1);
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
        assert_ne!(
            client.published()[0].binding.attachment,
            stale[0].binding.attachment
        );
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
                binding: OutputBinding::new(attachment),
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
        for frame in &frames {
            assert_eq!(frame.binding.is_live(), frame.binding.attachment == id(&b));
        }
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
        let available = worker.inventory.borrow();
        assert_eq!(available.devices.len(), 3);
        assert!(available.attachments.is_empty());
        for device in &available.devices {
            assert!(available.attached(&device.id).is_none());
        }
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
            .get_mut(&stale[0].binding.attachment)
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
