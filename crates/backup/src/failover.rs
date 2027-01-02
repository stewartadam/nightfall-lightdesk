// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Automatic failover between a primary and its backup.
//!
//! Every host reports its role on a public status route: whether it follows a primary, its
//! takeover epoch, and the CID it transmits sACN under. A backup polls its primary's status as a
//! heartbeat and takes over on its own once the primary stops answering, unless the primary's
//! sACN still arrives. Each takeover raises the epoch past both hosts' last one, so when the old
//! primary comes back and finds its backup answering as a primary with a newer epoch, it rejoins
//! as that host's backup instead of transmitting over it.
//!
//! The status also carries the [`PairProtocol`] each host speaks. Two hosts whose protocols differ
//! do not pair, and a pair that ends up with different protocols, as after only one computer was
//! updated, stops copying and never takes an answer it cannot use for silence.

use std::{
    net::IpAddr,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{BackupPeer, BackupPeerState, preferences};

/// Public route every host answers with its [`HostStatus`].
pub const HOST_STATUS_PATH: &str = "/failover/status";

/// Request header in which a backup names the port its own server listens on, so its primary
/// can tell clients and its own recovery where the backup is.
pub const BACKUP_PORT_HEADER: &str = "x-nightfall-backup-port";

/// Time between heartbeats a backup sends its primary.
pub(crate) const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(500);

/// Longest a heartbeat or a check of the backup waits for an answer.
pub(crate) const STATUS_TIMEOUT: Duration = Duration::from_secs(1);

/// Time without an answer from the primary after which a backup takes over on its own.
pub(crate) const FAILOVER_TIMEOUT: Duration = Duration::from_secs(3);

/// Time between a primary's checks of whether its backup took over.
pub(crate) const PEER_CHECK_INTERVAL: Duration = Duration::from_secs(2);

/// Version of the messages a primary and its backup exchange after the status: the show revision,
/// the show export, live state checkpoints, forwarded commands and the pair key.
///
/// Raise it with every change after which a build with the earlier number would fail to read, or
/// would misread, what this build sends. That includes renaming a field of a forwarded command or
/// of a crate's live state. Hosts with different numbers refuse to pair. The showfile schema
/// travels beside it in [`PairProtocol`], so a schema change needs no new number.
pub const PAIR_PROTOCOL_VERSION: u32 = 5;

/// What two hosts must have in common to work as a pair.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PairProtocol {
    /// The host's [`PAIR_PROTOCOL_VERSION`], or 0 from a build that sends none.
    pub version: u32,
    /// Schema version of the showfiles the host writes. A backup loads its primary's show, and the
    /// roles swap on a takeover, so both hosts must read and write the same schema.
    pub showfile_schema: u32,
    /// The host's Nightfall version, which only messages for the operator name.
    pub nightfall_version: Option<String>,
}

/// Which host of a pair with different protocols runs the earlier one and needs the update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outdated {
    /// This host.
    ThisHost,
    /// The other host.
    Peer,
}

impl PairProtocol {
    /// Returns which host is behind when this host and one speaking `peer` cannot pair, or `None`
    /// when they can. The message version decides first, then the showfile schema.
    pub(crate) fn outdated_against(&self, peer: &Self) -> Option<Outdated> {
        let own = (self.version, self.showfile_schema);
        match (peer.version, peer.showfile_schema).cmp(&own) {
            std::cmp::Ordering::Less => Some(Outdated::Peer),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(Outdated::ThisHost),
        }
    }

    /// Tells the operator why this host cannot pair with a host that speaks `peer_protocol`, and
    /// which of the two to update. Returns `None` when they can pair.
    ///
    /// The other host goes by its machine name when `peer_name` gives one, never by its network
    /// address, and otherwise as the other machine. Both Nightfall versions are named when the
    /// other host reports its own. Two builds of one version can still differ, and then the
    /// message says which build is earlier.
    pub(crate) fn incompatibility_with(
        &self,
        peer_protocol: &Self,
        peer_name: Option<&str>,
    ) -> Option<String> {
        let outdated = self.outdated_against(peer_protocol)?;
        let (subject, object) = match peer_name {
            Some(name) => (name, name),
            None => ("The other machine", "the other machine"),
        };
        let own = self.nightfall_version.as_deref().unwrap_or("unknown");
        let age = match outdated {
            Outdated::Peer => "an earlier",
            Outdated::ThisHost => "a later",
        };
        let problem = match peer_protocol.nightfall_version.as_deref() {
            Some(theirs) if theirs != own => format!(
                "{subject} runs Nightfall {theirs}, which cannot pair with Nightfall {own} on \
                 this machine."
            ),
            Some(theirs) => format!(
                "{subject} runs {age} build of Nightfall {theirs} than this machine, and the \
                 two builds cannot pair."
            ),
            None => format!(
                "{subject} runs {age} Nightfall version, which cannot pair with Nightfall {own} \
                 on this machine."
            ),
        };
        let fix = match outdated {
            Outdated::Peer => format!("Update Nightfall on {object}."),
            Outdated::ThisHost => "Update Nightfall on this machine.".to_string(),
        };
        Some(format!("{problem} {fix}"))
    }
}

/// Request header in which a backup names the protocol it speaks, as written by
/// [`PairProtocol::header_value`]. The primary refuses to send a show or live state to a backup
/// that names another, which also covers the moment between a primary coming back on another
/// build and the backup's next heartbeat noticing.
pub const PAIR_PROTOCOL_HEADER: &str = "x-nightfall-pair-protocol";

impl PairProtocol {
    /// Formats the message version and showfile schema for [`PAIR_PROTOCOL_HEADER`].
    pub(crate) fn header_value(&self) -> String {
        format!("{}/{}", self.version, self.showfile_schema)
    }
}

/// Returns whether the request names this host's protocol in [`PAIR_PROTOCOL_HEADER`], or `None`
/// when it names no protocol, as a client's request or one from a build before the check.
pub fn speaks_own_protocol(headers: &reqwest::header::HeaderMap) -> Option<bool> {
    let named = headers.get(PAIR_PROTOCOL_HEADER)?;
    Some(named.to_str().ok() == Some(own_protocol().header_value().as_str()))
}

/// Schema version of the showfiles this host writes, as the app that owns the format set it.
static SHOWFILE_SCHEMA: AtomicU32 = AtomicU32::new(0);

/// Records the schema version of the showfiles this host writes.
pub(crate) fn set_showfile_schema(schema: u32) {
    SHOWFILE_SCHEMA.store(schema, Ordering::Relaxed);
}

/// Returns the protocol this build speaks.
pub fn own_protocol() -> PairProtocol {
    PairProtocol {
        version: PAIR_PROTOCOL_VERSION,
        showfile_schema: SHOWFILE_SCHEMA.load(Ordering::Relaxed),
        nightfall_version: Some(env!("CARGO_PKG_VERSION").to_string()),
    }
}

/// Returns why this host cannot pair with the host that answered `status`, in words for the
/// operator, or `None` when the two can pair. The message calls that host by the machine name in
/// its status, or the other machine when it reports none.
pub(crate) fn incompatibility(status: &HostStatus) -> Option<String> {
    let name = distinct_peer_name(status.name.as_deref(), machine_name().as_deref());
    own_protocol().incompatibility_with(&status.protocol, name)
}

/// Returns the name to show for the host that answered with `status`, when its machine name
/// tells it apart from this one.
pub(crate) fn peer_name(status: &HostStatus) -> Option<String> {
    distinct_peer_name(status.name.as_deref(), machine_name().as_deref()).map(str::to_string)
}

/// Returns the other host's machine name when it tells that host apart from this one, whose name
/// is `own`. A name both share, as on computers set up from one image, or a placeholder such as
/// `localhost` would point the operator at the wrong computer.
fn distinct_peer_name<'a>(peer: Option<&'a str>, own: Option<&str>) -> Option<&'a str> {
    peer.filter(|peer| is_real_machine_name(peer))
        .filter(|peer| own.is_none_or(|own| !own.eq_ignore_ascii_case(peer)))
}

/// Returns whether `name` names a particular computer, rather than being empty or the
/// `localhost` placeholder some systems report.
fn is_real_machine_name(name: &str) -> bool {
    !name.is_empty()
        && !name.eq_ignore_ascii_case("localhost")
        && !name.eq_ignore_ascii_case("localhost.localdomain")
}

/// Returns this computer's name as its operating system reports it, without a `.local` suffix,
/// so messages on the other host of a pair can say which machine they mean.
fn machine_name() -> Option<String> {
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let name = hostname::get().ok()?;
        let name = name.to_string_lossy();
        let name = name.trim().trim_end_matches(".local");
        is_real_machine_name(name).then(|| name.to_string())
    })
    .clone()
}

/// A host's role as other hosts see it.
///
/// This format is frozen, because a host must be able to read the status of any other build: an
/// unreadable status looks like a host that stopped answering, and then both could end up
/// transmitting. Never rename, remove or retype a field. A new field needs `#[serde(default)]`,
/// and everything that may change later belongs behind [`PairProtocol`] instead.
///
/// The aliases are the names builds before the protocol check send.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostStatus {
    /// Whether the host follows a primary as its backup.
    pub following: bool,
    /// The host's takeover epoch, which every takeover raises.
    pub epoch: u64,
    /// CID the host transmits sACN under, if it transmits sACN.
    #[serde(default, alias = "sacnCid")]
    pub sacn_cid: Option<[u8; 16]>,
    /// Whether the host has a show open, rather than waiting at startup for one to be picked.
    #[serde(default, alias = "showOpen")]
    pub show_open: bool,
    /// The protocol the host speaks. A build that sends none cannot pair with this one.
    #[serde(default)]
    pub protocol: PairProtocol,
    /// The computer's name, which messages on the other host use in place of its address.
    #[serde(default)]
    pub name: Option<String>,
}

/// This host's role, as the world last published it. [`host_status`] adds the protocol.
static HOST_STATUS: Mutex<HostRole> = Mutex::new(HostRole {
    following: false,
    epoch: 0,
    sacn_cid: None,
    show_open: false,
});

/// The part of this host's [`HostStatus`] that changes while it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HostRole {
    /// Whether the host follows a primary as its backup.
    pub following: bool,
    /// The host's takeover epoch.
    pub epoch: u64,
    /// CID the host transmits sACN under, if it transmits sACN.
    pub sacn_cid: Option<[u8; 16]>,
    /// Whether the host has a show open.
    pub show_open: bool,
}

/// `host:port` of the backup that last followed this host, if any.
static BACKUP_PEER: Mutex<Option<String>> = Mutex::new(None);

/// Route on which a host that took over asks the primary it replaced to step down.
///
/// It skips pairing, since a primary forgets its paired devices when it restarts, which is
/// exactly when it needs to hear this. Only the remembered backup peer is listened to.
pub const STEP_DOWN_PATH: &str = "/failover/step-down";

/// Asks a primary to step down because the host sending it took over with a newer epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepDownRequest {
    /// Epoch of the takeover.
    pub epoch: u64,
    /// Port the sender's server listens on, so the receiver can follow it.
    pub port: u16,
    /// The key the two hosts share, which proves the sender is this host's backup.
    pub key: String,
}

/// Route on which a backup that leaves the pair tells its primary, so the primary forgets it.
///
/// It skips pairing like [`STEP_DOWN_PATH`]; only the remembered backup peer with the pair key
/// is listened to.
pub const LEAVE_PATH: &str = "/failover/unpair";

/// Tells a primary that its backup left the pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaveRequest {
    /// Port the sender's server listens on, which with its address names the backup.
    pub port: u16,
    /// The key the two hosts share, which proves the sender is this host's backup.
    pub key: String,
}

/// `host:port` of a backup that told this host it left the pair, until the world reports it.
static BACKUP_LEFT: Mutex<Option<String>> = Mutex::new(None);

/// The backup that last received a checkpoint from this host, when, and the same time as Unix
/// milliseconds.
static LAST_PEER_REQUEST: Mutex<Option<(String, Instant, u64)>> = Mutex::new(None);

/// Time since its last checkpoint after which a backup no longer counts as in step.
pub(crate) const PEER_IN_STEP_WINDOW: Duration = Duration::from_secs(5);

/// What the last check of this host's backup found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerCheck {
    /// The backup answered and follows a primary.
    Following,
    /// The backup answered as a primary itself, without a newer epoch than this host's.
    Primary,
    /// The backup answered without following anyone or having a show open, so it sends nothing,
    /// as while it waits at startup.
    Idle,
    /// The backup did not answer.
    Unreachable,
}

/// Why this host is no longer paired with the host it was paired with, when it found that host
/// speaking another protocol. Kept for the process, since the world that closes a copied show
/// starts its state over.
static CANNOT_PAIR_REASON: Mutex<Option<String>> = Mutex::new(None);

/// Records why this host cannot pair with the host it was paired with, or clears it with `None`
/// once this host belongs to a pair again.
pub(crate) fn set_cannot_pair_reason(reason: Option<String>) {
    *CANNOT_PAIR_REASON
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = reason;
}

/// Returns why this host cannot pair with the host it was paired with, if it has not joined a
/// pair since.
pub(crate) fn cannot_pair_reason() -> Option<String> {
    CANNOT_PAIR_REASON
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Whether this host left its pair since it last issued a pair key, so the backup that still
/// follows it is told to stop.
static LEFT_PAIR: AtomicBool = AtomicBool::new(false);

/// Port this host's server listens on, or 0 when unknown.
static OWN_PORT: AtomicU16 = AtomicU16::new(0);

/// Unix time in milliseconds of this process's last automatic takeover, or 0 for none, kept
/// outside the world so a show load right after the takeover still reports it.
static TOOK_OVER_AUTOMATICALLY_AT_MS: AtomicU64 = AtomicU64::new(0);

/// Records when this host took over on its own, or clears it with `None`.
pub(crate) fn set_took_over_automatically_at(at_ms: Option<u64>) {
    TOOK_OVER_AUTOMATICALLY_AT_MS.store(at_ms.unwrap_or(0), Ordering::Relaxed);
}

/// Returns when this host last took over on its own in this process.
pub(crate) fn took_over_automatically_at() -> Option<u64> {
    Some(TOOK_OVER_AUTOMATICALLY_AT_MS.load(Ordering::Relaxed)).filter(|at| *at != 0)
}

/// Replaces the role this host reports to other hosts.
pub(crate) fn publish_host_status(role: HostRole) {
    *HOST_STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = role;
}

/// Returns the status this host reports to other hosts: its role and the protocol it speaks.
pub fn host_status() -> HostStatus {
    let role = HOST_STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    HostStatus {
        following: role.following,
        epoch: role.epoch,
        sacn_cid: role.sacn_cid,
        show_open: role.show_open,
        protocol: own_protocol(),
        name: machine_name(),
    }
}

/// Records the port this host's server listens on.
pub(crate) fn set_own_port(port: u16) {
    OWN_PORT.store(port, Ordering::Relaxed);
}

/// Returns the port this host's server listens on, if known.
pub(crate) fn own_port() -> Option<u16> {
    Some(OWN_PORT.load(Ordering::Relaxed)).filter(|port| *port != 0)
}

/// Returns `host:port` of the backup that last followed this host.
pub(crate) fn backup_peer() -> Option<String> {
    BACKUP_PEER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Replaces the remembered backup without storing it, as when a world restores the stored one.
pub(crate) fn set_backup_peer(peer: Option<String>) {
    *BACKUP_PEER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = peer;
}

/// Route on which a backup asks its primary for the key the two will share.
pub const PAIR_KEY_PATH: &str = "/failover/pair";

/// Makes `key` the one this host shares with its primary or backup, or forgets it with `None`.
/// The server accepts it like a pairing token, so the other host stays paired after a restart.
pub(crate) fn share_pair_key(key: Option<String>) {
    nightfall_websocket::set_backup_pair_key(key);
}

/// Returns the key this host shares with its primary or backup, if any.
pub(crate) fn pair_key() -> Option<String> {
    nightfall_websocket::backup_pair_key()
}

/// Returns whether `key` is the key this host shares with its primary or backup.
fn is_pair_key(key: &str) -> bool {
    pair_key().as_deref() == Some(key)
}

/// Serializes key rotation with peer identification and remote departure.
static PEER_CHANGE: Mutex<()> = Mutex::new(());

/// Hold across a credential or role change until both disk and live state agree.
pub(crate) fn lock_peer() -> std::sync::MutexGuard<'static, ()> {
    PEER_CHANGE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Reasons a primary declined a change to its durable trust.
#[derive(Debug, PartialEq, Eq)]
pub enum PairError {
    /// A backup cannot have a backup of its own.
    Following,
    /// Only this computer or its established peer can rotate an active key.
    Forbidden,
    /// The departing peer did not prove its identity.
    UnknownPeer,
    /// No change was published because it could not be stored.
    Storage,
}

/// Issue one fresh key per explicit request. Before the first authenticated checkpoint a
/// lost response can be recovered by pairing again, without retrieving an existing key.
pub fn issue_pair_key(
    local: bool,
    headers: &reqwest::header::HeaderMap,
) -> Result<String, PairError> {
    issue_key_at(preferences::preferences_path().as_deref(), local, headers)
}

/// Check the current peer and commit the new key before exposing it to either computer.
fn issue_key_at(
    path: Option<&std::path::Path>,
    local: bool,
    headers: &reqwest::header::HeaderMap,
) -> Result<String, PairError> {
    let _guard = lock_peer();
    if host_status().following || preferences::current(path).0.primary_address.is_some() {
        return Err(PairError::Following);
    }
    if backup_peer().is_some() && !local && !presents_key(headers) {
        return Err(PairError::Forbidden);
    }
    let key = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    preferences::persist(path, |stored| {
        stored.pair_key = Some(key.clone());
    })
    .map_err(|_| PairError::Storage)?;
    share_pair_key(Some(key.clone()));
    LEFT_PAIR.store(false, Ordering::Relaxed);
    tracing::info!("Issued a pair key to a new backup");
    Ok(key)
}

/// Answers a step-down request from the host at `ip`: when it comes from this host's remembered
/// backup with the key the two share, took over with a newer epoch than this host's, and this
/// host runs as a primary, this host rejoins as the backup of that host. Returns whether this
/// host steps down.
///
/// The route skips pairing, since it must work whatever the pairing state; the address and the
/// key together prove the sender is the backup this host trusts to take its place.
pub fn request_step_down(ip: IpAddr, request: &StepDownRequest) -> bool {
    let _guard = lock_peer();
    let address = peer_address(ip, request.port);
    if backup_peer().as_deref() != Some(address.as_str()) || !is_pair_key(&request.key) {
        tracing::warn!(%address, "Ignored a step-down request that is not from this host's backup");
        return false;
    }
    if !should_step_down(&host_status(), request.epoch) {
        return false;
    }
    tracing::warn!(%address, epoch = request.epoch, "A newer primary asked this host to step down");
    crate::link::process_backup_link().request_rejoin(address, request.epoch);
    true
}

/// Answers a leave notice from the host at `ip`: when it comes from this host's remembered backup
/// with the key the two share, this host forgets that backup and the key, so it runs without a
/// backup until another one pairs. Returns an error if the sender is unknown or persistence fails.
pub fn request_leave(ip: IpAddr, request: &LeaveRequest) -> Result<(), PairError> {
    let _guard = lock_peer();
    let address = peer_address(ip, request.port);
    if backup_peer().as_deref() != Some(address.as_str()) || !is_pair_key(&request.key) {
        tracing::warn!(%address, "Ignored a leave notice that is not from this host's backup");
        return Err(PairError::UnknownPeer);
    }
    preferences::persist(preferences::preferences_path().as_deref(), |stored| {
        stored.backup_peer = None;
        stored.pair_key = None;
    })
    .map_err(|_| PairError::Storage)?;
    // The key goes first, so a checkpoint request still in flight cannot record the backup again.
    share_pair_key(None);
    set_backup_peer(None);
    tracing::info!(%address, "This host's backup left the pair");
    *BACKUP_LEFT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(address);
    Ok(())
}

/// Takes the address of a backup that left the pair since the last call, if any.
pub(crate) fn take_backup_left() -> Option<String> {
    BACKUP_LEFT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

/// Returns whether a host with status `own` steps down for a takeover with `epoch`.
pub(crate) fn should_step_down(own: &HostStatus, epoch: u64) -> bool {
    !own.following && epoch > own.epoch
}

/// Returns whether this host, a primary with `own_epoch`, should ask its backup peer to step
/// down: the peer runs as a primary too, from before this host's takeover.
pub(crate) fn should_ask_to_step_down(own_epoch: u64, peer: &HostStatus) -> bool {
    !peer.following && peer.epoch < own_epoch
}

/// Remembers the backup that just asked this host for a checkpoint, storing it when it changed so
/// a restarted host still knows where its backup is.
///
/// Only requests the primary already accepted should reach this, since the remembered backup is
/// trusted to take this host's place.
pub fn note_backup_peer(ip: IpAddr, headers: &reqwest::header::HeaderMap) {
    let Some(port) = backup_port(headers) else {
        return;
    };
    let _guard = lock_peer();
    // A request authenticated before a rotation cannot claim the new peer's address.
    if !presents_key(headers) {
        return;
    }
    let address = peer_address(ip, port);
    {
        let mut peer = BACKUP_PEER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if peer.as_deref() == Some(address.as_str()) {
            return;
        }
        *peer = Some(address.clone());
    }
    tracing::info!(%address, "A backup is following this host");
    nightfall_engine::session_history::record_session_event(
        "Backup",
        "Backup",
        format!("{address} follows this computer as its backup."),
    );
    let (_, error) = preferences::update(preferences::preferences_path().as_deref(), |stored| {
        stored.backup_peer = Some(address);
    });
    if let Some(error) = error {
        tracing::warn!(%error, "Could not save this host's backup");
    }
}

/// Records that this host just sent a checkpoint to the backup that asked for it, which keeps
/// that backup in step.
pub fn note_checkpoint_served(ip: IpAddr, headers: &reqwest::header::HeaderMap) {
    let Some(port) = backup_port(headers) else {
        return;
    };
    *LAST_PEER_REQUEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((
        peer_address(ip, port),
        Instant::now(),
        crate::link::now_ms(),
    ));
}

/// Forgets when a backup last received a checkpoint, as when this host changes role, so an old
/// time is never shown for a later stint as primary.
pub(crate) fn forget_checkpoints_served() {
    *LAST_PEER_REQUEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// Reads the port a backup sends with its checkpoint requests.
fn backup_port(headers: &reqwest::header::HeaderMap) -> Option<u16> {
    headers
        .get(BACKUP_PORT_HEADER)
        .and_then(|value| value.to_str().ok()?.parse::<u16>().ok())
}

/// Records that this host left its pair, so the backup still following it is told to stop.
pub(crate) fn note_left_pair() {
    LEFT_PAIR.store(true, Ordering::Relaxed);
}

/// Records that this host joined a pair again as a backup, so a backup that later follows it is
/// served again.
pub(crate) fn note_joined_pair() {
    LEFT_PAIR.store(false, Ordering::Relaxed);
}

/// Why a backup's checkpoint request is refused, if it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupRefusal {
    /// This host left the pair; the backup should stop following it.
    LeftPair,
    /// The request does not carry the key this host shares with its backup, as after another
    /// backup paired; the backup must pair again.
    NotPaired,
    /// The backup speaks another protocol, or names none as builds before the check do, so what
    /// this host would send could be misread.
    Incompatible,
}

/// Checks a request from a host following this one as its backup. Requests from anything else
/// pass, since pairing already admitted them.
///
/// A backup is served only with the key the two share, even where pairing is skipped, so a
/// backup on the same computer stops when this host leaves the pair or pairs another backup.
pub fn check_backup_request(headers: &reqwest::header::HeaderMap) -> Result<(), BackupRefusal> {
    if backup_port(headers).is_none() {
        return Ok(());
    }
    if LEFT_PAIR.load(Ordering::Relaxed) {
        return Err(BackupRefusal::LeftPair);
    }
    if !speaks_own_protocol(headers).unwrap_or(false) {
        return Err(BackupRefusal::Incompatible);
    }
    if own_port().is_none() {
        return Ok(());
    }
    if presents_key(headers) {
        Ok(())
    } else {
        Err(BackupRefusal::NotPaired)
    }
}

/// Check the durable cookie for this listener independently of temporary PIN sessions.
fn presents_key(headers: &reqwest::header::HeaderMap) -> bool {
    let Some(port) = own_port() else {
        return false;
    };
    let name = format!("nightfall_pairing_{port}");
    let presented = headers
        .get_all(reqwest::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .find(|(cookie, _)| *cookie == name)
        .map(|(_, value)| value);
    presented.is_some_and(is_pair_key)
}

/// Returns how this host's backup at `address` is doing, from the last check of it and the last
/// checkpoint this host sent it.
pub(crate) fn peer_health(address: String, check: Option<PeerCheck>) -> BackupPeer {
    let last_request = LAST_PEER_REQUEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .filter(|(requester, _, _)| *requester == address)
        .map(|(_, at, at_ms)| (at.elapsed(), *at_ms));
    let state = peer_state(check, last_request.map(|(since, _)| since));
    BackupPeer {
        address,
        name: None,
        state,
        last_seen_ms: (state != BackupPeerState::InStep)
            .then_some(last_request.map(|(_, at_ms)| at_ms))
            .flatten(),
        latency_ms: None,
    }
}

/// Classifies a backup from the last check of it and the time since its last checkpoint.
fn peer_state(check: Option<PeerCheck>, since_request: Option<Duration>) -> BackupPeerState {
    match check {
        None => BackupPeerState::Checking,
        Some(PeerCheck::Unreachable) => BackupPeerState::Unreachable,
        Some(PeerCheck::Primary) => BackupPeerState::AlsoPrimary,
        Some(PeerCheck::Idle) => BackupPeerState::NotInStep,
        Some(PeerCheck::Following)
            if since_request.is_some_and(|since| since <= PEER_IN_STEP_WINDOW) =>
        {
            BackupPeerState::InStep
        }
        Some(PeerCheck::Following) => BackupPeerState::NotInStep,
    }
}

/// Formats `ip` and `port` as an address the link accepts, bracketing IPv6.
fn peer_address(ip: IpAddr, port: u16) -> String {
    match ip.to_canonical() {
        IpAddr::V4(ip) => format!("{ip}:{port}"),
        IpAddr::V6(ip) => format!("[{ip}]:{port}"),
    }
}

/// Returns the epoch a host takes when it takes over: one past both its own and the newest it
/// heard from its primary, so the other host can tell which takeover is newer.
pub(crate) fn takeover_epoch(own: u64, primary: Option<u64>) -> u64 {
    own.max(primary.unwrap_or(0)).saturating_add(1)
}

/// Returns whether a host running as a primary should become the backup of `peer`, the host
/// that last followed it: only when the peer took over since, which shows as the peer running as
/// a primary with a newer epoch.
pub(crate) fn should_rejoin(own_epoch: u64, peer: &HostStatus) -> bool {
    !peer.following && peer.epoch > own_epoch
}

/// Returns whether a backup should take over after its primary has not answered for
/// `silent_for`, given whether the primary's sACN still arrived within the timeout.
pub(crate) fn should_take_over(silent_for: Duration, primary_sacn_heard: bool) -> bool {
    silent_for >= FAILOVER_TIMEOUT && !primary_sacn_heard
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr};

    use super::*;

    // These tests share the process-wide peer address, key and role.
    static TEST_PEER: Mutex<()> = Mutex::new(());

    /// A lost first reply allows explicit reissue. Once identified, only the peer or local
    /// operator may rotate the key, and write failures leave the old key usable.
    #[test]
    fn stores_keys_before_publishing_them() {
        let _guard = TEST_PEER.lock().unwrap();
        use reqwest::header::{COOKIE, HeaderMap};
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("pair.json");
        let path = Some(file.as_path());
        set_own_port(3000);
        set_backup_peer(None);
        let browser = HeaderMap::new();
        let lost = issue_key_at(path, false, &browser).unwrap();
        let key = issue_key_at(path, false, &browser).unwrap();
        assert_ne!(key, lost);
        assert!(!is_pair_key(&lost));
        assert_eq!(preferences::current(path).0.pair_key.as_ref(), Some(&key));
        set_backup_peer(Some("192.0.2.11:3000".into()));
        assert_eq!(
            issue_key_at(path, false, &browser),
            Err(PairError::Forbidden)
        );
        assert_eq!(
            issue_key_at(Some(temp.path()), true, &browser),
            Err(PairError::Storage)
        );
        assert!(is_pair_key(&key));
        let mut peer = HeaderMap::new();
        peer.insert(
            COOKIE,
            format!("nightfall_pairing_3000={key}").parse().unwrap(),
        );
        let rotated = issue_key_at(path, false, &peer).unwrap();
        assert_ne!(key, rotated);
        assert_eq!(issue_key_at(path, false, &peer), Err(PairError::Forbidden));
        assert_ne!(issue_key_at(path, true, &browser).unwrap(), rotated);
        set_backup_peer(None);
        share_pair_key(None);
    }

    /// A takeover's epoch is newer than both the host's own and its primary's.
    #[test]
    fn takeover_epoch_passes_both_hosts() {
        assert_eq!(takeover_epoch(0, None), 1);
        assert_eq!(takeover_epoch(2, Some(5)), 6);
        assert_eq!(takeover_epoch(7, Some(5)), 8);
    }

    /// A host reads the status a build from before the protocol check sends, so it can still
    /// rejoin that peer, and finds that it cannot pair with it.
    #[test]
    fn reads_the_status_of_an_earlier_build() {
        let status: HostStatus = serde_json::from_str(
            r#"{"following": false, "epoch": 2, "sacnCid": null, "showOpen": true}"#,
        )
        .expect("status should parse");
        assert!(status.show_open);
        assert!(should_rejoin(1, &status));
        assert_eq!(status.protocol, PairProtocol::default());
        assert_eq!(status.name, None);
        let own = env!("CARGO_PKG_VERSION");
        assert_eq!(
            incompatibility(&status),
            Some(format!(
                "The other machine runs an earlier Nightfall version, which cannot pair with \
                 Nightfall {own} on this machine. Update Nightfall on the other machine."
            ))
        );
    }

    /// A host reads the role in a status from a later build, whatever that build added or left
    /// out, so it can still tell a takeover from silence.
    #[test]
    fn reads_the_status_of_a_later_build() {
        let status: HostStatus = serde_json::from_str(
            r#"{
                "following": false,
                "epoch": 4,
                "protocol": {"version": 9, "showfile_schema": 80, "added_later": [1]},
                "added_later": {"nested": true}
            }"#,
        )
        .expect("status should parse");
        assert!(should_rejoin(3, &status));
        assert_eq!(status.protocol.version, 9);
        assert_eq!(status.sacn_cid, None);
    }

    /// The status keeps the field names every build reads. A failure here means the frozen
    /// format changed, which strands pairs that are updated one computer at a time.
    #[test]
    fn status_format_is_frozen() {
        let status = HostStatus {
            following: true,
            epoch: 3,
            sacn_cid: None,
            show_open: true,
            protocol: PairProtocol {
                version: 1,
                showfile_schema: 38,
                nightfall_version: Some("1.2.3".into()),
            },
            name: Some("Booth Mac".into()),
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "following": true,
                "epoch": 3,
                "sacn_cid": null,
                "show_open": true,
                "protocol": {
                    "version": 1,
                    "showfile_schema": 38,
                    "nightfall_version": "1.2.3",
                },
                "name": "Booth Mac",
            })
        );
        assert_eq!(host_status().protocol.version, PAIR_PROTOCOL_VERSION);
    }

    /// Hosts pair only when their message version and showfile schema both match. The message
    /// calls the other host by its machine name, never its address, names both Nightfall versions
    /// and says which machine to update.
    #[test]
    fn pairs_only_with_the_same_protocol() {
        let protocol = |version, showfile_schema, nightfall: &str| PairProtocol {
            version,
            showfile_schema,
            nightfall_version: Some(nightfall.into()),
        };
        let own = protocol(2, 38, "1.1.0");
        assert_eq!(own.outdated_against(&protocol(2, 38, "1.1.1")), None);
        let named = |peer: &PairProtocol| own.incompatibility_with(peer, Some("Booth Mac"));
        assert_eq!(named(&own), None);
        assert_eq!(
            own.outdated_against(&protocol(1, 38, "1.0.0")),
            Some(Outdated::Peer)
        );
        assert_eq!(
            own.outdated_against(&protocol(2, 37, "1.0.0")),
            Some(Outdated::Peer)
        );
        assert_eq!(
            own.outdated_against(&protocol(2, 39, "1.2.0")),
            Some(Outdated::ThisHost)
        );
        // A newer message version outweighs an older schema.
        assert_eq!(
            own.outdated_against(&protocol(3, 30, "1.2.0")),
            Some(Outdated::ThisHost)
        );
        assert_eq!(
            named(&protocol(1, 38, "1.0.0")).as_deref(),
            Some(
                "Booth Mac runs Nightfall 1.0.0, which cannot pair with Nightfall 1.1.0 on this \
                 machine. Update Nightfall on Booth Mac."
            )
        );
        assert_eq!(
            named(&protocol(3, 38, "1.2.0")).as_deref(),
            Some(
                "Booth Mac runs Nightfall 1.2.0, which cannot pair with Nightfall 1.1.0 on this \
                 machine. Update Nightfall on this machine."
            )
        );
        // Two builds of one version can differ too, and then the message says which is earlier.
        assert_eq!(
            named(&protocol(3, 38, "1.1.0")).as_deref(),
            Some(
                "Booth Mac runs a later build of Nightfall 1.1.0 than this machine, and the two \
                 builds cannot pair. Update Nightfall on this machine."
            )
        );
        // A name that does not tell the two machines apart is not used.
        assert_eq!(
            distinct_peer_name(Some("Booth Mac"), Some("FOH Mac")),
            Some("Booth Mac")
        );
        assert_eq!(
            distinct_peer_name(Some("Booth Mac"), None),
            Some("Booth Mac")
        );
        assert_eq!(
            distinct_peer_name(Some("booth mac"), Some("Booth Mac")),
            None
        );
        assert_eq!(distinct_peer_name(Some("localhost"), Some("FOH Mac")), None);
        assert_eq!(distinct_peer_name(None, Some("FOH Mac")), None);
        // The rows of the pair show the same name, taken from the other machine's status.
        let named = HostStatus {
            name: Some("Booth Mac".into()),
            ..HostStatus::default()
        };
        assert_eq!(peer_name(&named), Some("Booth Mac".to_string()));
        assert_eq!(peer_name(&HostStatus::default()), None);
        // A machine that reports no name is never called by its address.
        assert_eq!(
            own.incompatibility_with(&protocol(1, 38, "1.0.0"), None)
                .as_deref(),
            Some(
                "The other machine runs Nightfall 1.0.0, which cannot pair with Nightfall 1.1.0 \
                 on this machine. Update Nightfall on the other machine."
            )
        );
    }

    /// A primary rejoins only a peer that runs as a primary with a newer epoch.
    #[test]
    fn rejoins_only_a_newer_primary() {
        let peer = |following, epoch| HostStatus {
            following,
            epoch,
            show_open: true,
            ..HostStatus::default()
        };
        assert!(should_rejoin(1, &peer(false, 2)));
        assert!(!should_rejoin(2, &peer(false, 2)));
        assert!(!should_rejoin(3, &peer(false, 2)));
        assert!(!should_rejoin(1, &peer(true, 2)));
    }

    /// A host that took over asks only a peer still running as a primary from before its
    /// takeover to step down, and a primary steps down only for a newer takeover, sent by the
    /// backup it remembers with the key the two share, which a leave notice needs too. A backup's
    /// checkpoints are served only with that key, and not after this host left the pair.
    #[test]
    fn steps_down_only_for_a_newer_takeover() {
        let _guard = TEST_PEER.lock().unwrap();
        let host = |following, epoch| HostStatus {
            following,
            epoch,
            show_open: true,
            ..HostStatus::default()
        };
        assert!(should_ask_to_step_down(2, &host(false, 1)));
        assert!(!should_ask_to_step_down(2, &host(false, 2)));
        assert!(!should_ask_to_step_down(2, &host(true, 1)));
        assert!(should_step_down(&host(false, 1), 2));
        assert!(!should_step_down(&host(false, 2), 2));
        assert!(!should_step_down(&host(true, 1), 2));

        // Neither a stranger with the key nor the remembered backup without it is listened to.
        set_backup_peer(Some("192.0.2.11:3000".into()));
        share_pair_key(Some("pair-key".into()));
        let with_key = StepDownRequest {
            epoch: u64::MAX,
            port: 3000,
            key: "pair-key".into(),
        };
        assert!(!request_step_down("192.0.2.12".parse().unwrap(), &with_key));
        let without_key = StepDownRequest {
            key: "not-the-pair-key".into(),
            ..with_key.clone()
        };
        assert!(!request_step_down(
            "192.0.2.11".parse().unwrap(),
            &without_key
        ));
        // The same goes for a leave notice, which would otherwise let anyone unpair this host.
        let leave = LeaveRequest {
            port: 3000,
            key: "pair-key".into(),
        };
        assert!(request_leave("192.0.2.12".parse().unwrap(), &leave).is_err());
        let stale_leave = LeaveRequest {
            key: "not-the-pair-key".into(),
            ..leave
        };
        assert!(request_leave("192.0.2.11".parse().unwrap(), &stale_leave).is_err());
        assert_eq!(backup_peer().as_deref(), Some("192.0.2.11:3000"));
        assert_eq!(take_backup_left(), None);

        // A backup's checkpoint requests need the key, and stop being served once this host
        // leaves the pair; other requests are not this check's business. Kept in this test,
        // since both share the process-wide key.
        set_own_port(3000);
        let request = |cookie: &str| {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(BACKUP_PORT_HEADER, "3001".parse().unwrap());
            headers.insert(reqwest::header::COOKIE, cookie.parse().unwrap());
            headers.insert(
                PAIR_PROTOCOL_HEADER,
                own_protocol().header_value().parse().unwrap(),
            );
            headers
        };
        // A backup that names another protocol, or none as earlier builds do, is refused even
        // with the key, while a client's request names none and is not this check's business.
        let mut other_build = request("nightfall_pairing_3000=pair-key");
        other_build.insert(PAIR_PROTOCOL_HEADER, "0/0".parse().unwrap());
        assert_eq!(
            check_backup_request(&other_build),
            Err(BackupRefusal::Incompatible)
        );
        assert_eq!(speaks_own_protocol(&other_build), Some(false));
        other_build.remove(PAIR_PROTOCOL_HEADER);
        assert_eq!(
            check_backup_request(&other_build),
            Err(BackupRefusal::Incompatible)
        );
        assert_eq!(speaks_own_protocol(&other_build), None);
        assert_eq!(
            check_backup_request(&request("a=b; nightfall_pairing_3000=pair-key")),
            Ok(())
        );
        assert_eq!(
            check_backup_request(&request("nightfall_pairing_3000=stale")),
            Err(BackupRefusal::NotPaired)
        );
        assert_eq!(
            check_backup_request(&reqwest::header::HeaderMap::new()),
            Ok(())
        );
        note_left_pair();
        assert_eq!(
            check_backup_request(&request("nightfall_pairing_3000=pair-key")),
            Err(BackupRefusal::LeftPair)
        );
        LEFT_PAIR.store(false, Ordering::Relaxed);
        share_pair_key(None);
        set_backup_peer(None);
    }

    /// A backup takes over only after the timeout, and never while the primary's sACN arrives.
    #[test]
    fn takes_over_only_after_silence() {
        assert!(!should_take_over(Duration::from_secs(1), false));
        assert!(should_take_over(FAILOVER_TIMEOUT, false));
        assert!(!should_take_over(FAILOVER_TIMEOUT * 2, true));
    }

    /// A backup is in step only while it follows and asked for a checkpoint recently; otherwise
    /// the check's finding names the problem.
    #[test]
    fn classifies_the_backup() {
        let recent = Some(Duration::from_secs(1));
        let stale = Some(PEER_IN_STEP_WINDOW * 2);
        assert_eq!(peer_state(None, recent), BackupPeerState::Checking);
        assert_eq!(
            peer_state(Some(PeerCheck::Following), recent),
            BackupPeerState::InStep
        );
        assert_eq!(
            peer_state(Some(PeerCheck::Following), stale),
            BackupPeerState::NotInStep
        );
        assert_eq!(
            peer_state(Some(PeerCheck::Following), None),
            BackupPeerState::NotInStep
        );
        assert_eq!(
            peer_state(Some(PeerCheck::Unreachable), recent),
            BackupPeerState::Unreachable
        );
        assert_eq!(
            peer_state(Some(PeerCheck::Primary), recent),
            BackupPeerState::AlsoPrimary
        );
        // A backup that runs on its own without a show sends nothing, so it is not a second
        // primary.
        assert_eq!(
            peer_state(Some(PeerCheck::Idle), recent),
            BackupPeerState::NotInStep
        );
    }

    /// Peer addresses read back as `host:port`, with IPv6 bracketed and mapped IPv4 unwrapped.
    #[test]
    fn formats_peer_addresses() {
        assert_eq!(
            peer_address(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7)), 3030),
            "192.0.2.7:3030"
        );
        assert_eq!(
            peer_address(
                IpAddr::V6(Ipv4Addr::new(192, 0, 2, 7).to_ipv6_mapped()),
                3030
            ),
            "192.0.2.7:3030"
        );
        assert_eq!(
            peer_address(IpAddr::V6(Ipv6Addr::LOCALHOST), 3030),
            "[::1]:3030"
        );
    }
}
