// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Host-local Ether Dream discovery. Broadcasts are unauthenticated observations.
//! A matching idle device permits rehearsal only and grants no output authority.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{ErrorKind, Read},
    net::{IpAddr, Ipv4Addr, UdpSocket},
    path::Path,
    time::{Duration, Instant},
};

use laser_dac::ether_dream::protocol::{
    BROADCAST_PORT, DacBroadcast, DacStatus, ReadFromBytes, SizeBytes,
};
use nightfall_laser_processing::zoning::{ExclusionRect, apply_exclusions};
use serde::{Deserialize, Deserializer, de::Error};

const MAX_BYTES: u64 = 1 << 20;
const MAX_AGE: Duration = Duration::from_secs(3);
const PACKETS_PER_POLL: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Installation {
    version: u32,
    bindings: Vec<Binding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Binding {
    #[serde(deserialize_with = "fixture_uid")]
    fixture_uid: String,
    #[serde(deserialize_with = "device_id")]
    device_id: [u8; 6],
    hardware_revision: u16,
    software_revision: u16,
    capacity: u16,
    max_points_per_second: u32,
    calibration_revision: u64,
    #[serde(deserialize_with = "exclusions")]
    exclusions: Vec<ExclusionRect>,
    #[serde(skip)]
    seen: Option<Observation>,
    #[serde(skip)]
    conflict: bool,
}

struct Observation {
    address: IpAddr,
    at: Instant,
    result: Result<(), &'static str>,
}

/// Match the compact keys in the engine's projector map and reject a nil target.
fn fixture_uid<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let id = nightfall_laser_model::deserialize_id(input)?;
    if id.is_nil() {
        return Err(D::Error::custom("nil projector"));
    }
    Ok(id.simple().to_string())
}

/// Bind the six discovery bytes, never the address or discovery order.
fn device_id<'de, D: Deserializer<'de>>(input: D) -> Result<[u8; 6], D::Error> {
    let text = String::deserialize(input)?;
    if text.len() != 12
        || !text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
    {
        return Err(D::Error::custom("invalid Ether Dream identifier"));
    }
    let mut id = [0; 6];
    for (i, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(D::Error::custom)?;
    }
    if id == [0; 6] || id == [255; 6] {
        return Err(D::Error::custom("missing Ether Dream identity"));
    }
    Ok(id)
}

/// Use the processor's own coordinate and extent checks on the entire mask list.
fn exclusions<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<ExclusionRect>, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Rect {
        min: [f32; 2],
        max: [f32; 2],
    }
    let rects = Vec::<Rect>::deserialize(input)?;
    if rects.len() > 64 {
        return Err(D::Error::custom("too many exclusion rectangles"));
    }
    let masks: Vec<_> = rects
        .into_iter()
        .map(|r| ExclusionRect {
            min: r.min,
            max: r.max,
        })
        .collect();
    apply_exclusions(&[], &masks).map_err(D::Error::custom)?;
    Ok(masks)
}

impl Installation {
    /// Reject an ambiguous or unsupported installation atomically without logging private values.
    fn parse(bytes: &[u8]) -> Result<BTreeMap<String, Binding>, String> {
        let config: Self = serde_json::from_slice(bytes).map_err(|e| {
            format!(
                "Invalid Ether Dream inventory at line {}, column {}",
                e.line(),
                e.column()
            )
        })?;
        if config.version != 1 || !(1..=64).contains(&config.bindings.len()) {
            return Err("Expected inventory version 1 with 1–64 bindings".into());
        }
        let mut bindings = BTreeMap::new();
        let mut claimed = BTreeSet::new();
        for binding in config.bindings {
            if binding.calibration_revision == 0
                || binding.capacity < 1000
                || binding.max_points_per_second < 30_000
            {
                return Err(
                    "Missing calibration revision or insufficient virtual scan capacity".into(),
                );
            }
            if !claimed.insert(binding.device_id)
                || bindings
                    .insert(binding.fixture_uid.clone(), binding)
                    .is_some()
            {
                return Err("Duplicate projector or Ether Dream identity".into());
            }
        }
        Ok(bindings)
    }
}

impl Binding {
    /// Check advertised limits and the complete idle status in the packed little-endian broadcast.
    fn idle(&self, packet: &[u8]) -> Result<(), &'static str> {
        if packet.len() != DacBroadcast::SIZE_BYTES {
            return Err("Malformed Ether Dream announcement");
        }
        let report = DacBroadcast::read_from_bytes(packet)
            .map_err(|_| "Malformed Ether Dream announcement")?;
        let status = report.dac_status;
        if status.protocol != 2
            || report.hw_revision != self.hardware_revision
            || report.sw_revision != self.software_revision
        {
            return Err("Ether Dream protocol or revision mismatch");
        }
        if report.buffer_capacity != self.capacity
            || report.max_point_rate != self.max_points_per_second
        {
            return Err("Ether Dream scanner limits changed");
        }
        if status.light_engine_state != DacStatus::LIGHT_ENGINE_READY
            || status.playback_state != DacStatus::PLAYBACK_IDLE
            || status.source != DacStatus::SOURCE_NETWORK_STREAMING
        {
            return Err("Ether Dream requires ready, idle network input");
        }
        if status.light_engine_flags | status.playback_flags | status.source_flags != 0 {
            return Err("Ether Dream status flags set");
        }
        if status.buffer_fullness != 0 || status.point_rate != 0 || status.point_count != 0 {
            return Err("Ether Dream idle queue or counters nonzero");
        }
        Ok(())
    }

    /// Fresh telemetry permits use of the configured masks only for the rehearsal.
    fn check(&self, now: Instant) -> Result<&[ExclusionRect], &'static str> {
        if self.conflict {
            return Err("Conflicting Ether Dream identities or addresses");
        }
        let seen = self
            .seen
            .as_ref()
            .ok_or("Waiting for Ether Dream discovery")?;
        if now
            .checked_duration_since(seen.at)
            .is_none_or(|age| age >= MAX_AGE)
        {
            return Err("Stale Ether Dream announcement");
        }
        seen.result?;
        Ok(&self.exclusions)
    }
}

/// Accept DHCP moves after expiry, but latch overlapping claims on both affected bindings.
fn observe(bindings: &mut BTreeMap<String, Binding>, address: IpAddr, packet: &[u8], now: Instant) {
    let mut conflict = false;
    for binding in bindings.values_mut() {
        if let Some(previous) = &binding.seen
            && now.saturating_duration_since(previous.at) < MAX_AGE
            && packet.starts_with(&binding.device_id) != (address == previous.address)
        {
            binding.conflict = true;
            conflict = true;
        }
    }
    if let Some(binding) = bindings
        .values_mut()
        .find(|b| packet.starts_with(&b.device_id))
    {
        binding.conflict |= conflict;
        binding.seen = Some(Observation {
            address,
            at: now,
            result: binding.idle(packet),
        });
    }
}

/// A single passive listener for the local installation. No commands or points are transmitted.
pub(super) struct Inventory {
    bindings: BTreeMap<String, Binding>,
    socket: UdpSocket,
    last_poll: Instant,
    fault: Option<&'static str>,
}

impl Inventory {
    /// Provide freshly observed synthetic MK2s for worker tests without sending any packets.
    #[cfg(test)]
    pub(super) fn simulated(uids: &[&str]) -> Self {
        let mut config = tests::installation();
        let mut devices = Vec::new();
        for (i, uid) in uids.iter().enumerate() {
            let mut binding = config["bindings"][0].clone();
            binding["fixtureUid"] = serde_json::json!(uid);
            binding["deviceId"] = serde_json::json!(format!("0203040506{:02X}", i + 7));
            devices.push(binding);
        }
        config["bindings"] = serde_json::json!(devices);
        let mut bindings = Installation::parse(config.to_string().as_bytes()).unwrap();
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_nonblocking(true).unwrap();
        let now = Instant::now();
        for i in 0..uids.len() as u8 {
            let mut packet = tests::announcement();
            packet[5] += i;
            observe(
                &mut bindings,
                Ipv4Addr::new(127, 0, 0, 1 + i).into(),
                &packet,
                now,
            );
        }
        Self {
            bindings,
            socket,
            last_poll: now,
            fault: None,
        }
    }

    /// Open discovery only after the complete installation has passed validation.
    pub(super) fn load(path: &Path) -> Result<Self, String> {
        // Opening a named pipe can wait indefinitely for a writer.
        if !path.is_file() {
            return Err("Expected a regular Ether Dream inventory file".into());
        }
        let file = File::open(path).map_err(|_| "Cannot open Ether Dream inventory")?;
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
        {
            return Err("Expected a regular Ether Dream inventory file up to 1 MiB".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read Ether Dream inventory")?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Ether Dream inventory exceeds 1 MiB".into());
        }
        let bindings = Installation::parse(&bytes)?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, BROADCAST_PORT))
            .map_err(|_| "Ether Dream discovery port unavailable")?;
        socket
            .set_nonblocking(true)
            .map_err(|_| "Cannot configure Ether Dream discovery")?;
        Ok(Self {
            bindings,
            socket,
            last_poll: Instant::now(),
            fault: None,
        })
    }

    /// Discard a backlog after a scheduler pause. Never stamp buffered old reports as fresh.
    pub(super) fn poll(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.last_poll) >= MAX_AGE {
            self.fault = Some("Ether Dream discovery paused");
        }
        self.last_poll = now;
        // Preserve one extra byte to detect oversized datagrams before decoding.
        let mut packet = [0; DacBroadcast::SIZE_BYTES + 1];
        for _ in 0..PACKETS_PER_POLL {
            match self.socket.recv_from(&mut packet) {
                Ok((n, sender)) if self.fault.is_none() => {
                    observe(&mut self.bindings, sender.ip(), &packet[..n], now);
                }
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if self.fault.take().is_some() {
                        for binding in self.bindings.values_mut() {
                            binding.seen = None;
                        }
                    }
                    return;
                }
                Err(_) => {
                    self.fault = Some("Ether Dream discovery receive error");
                    return;
                }
            }
        }
        self.fault = Some("Ether Dream discovery backlog");
    }

    /// Include configured but absent fixtures in stable monitor order.
    pub(super) fn fixtures(&self) -> impl Iterator<Item = &str> {
        self.bindings.keys().map(String::as_str)
    }

    /// The matching announcement must have confirmed this capacity before use.
    pub(super) fn capacity(&self, uid: &str) -> usize {
        usize::from(self.bindings[uid].capacity)
    }

    /// Return only the local revision, without exposing identifiers or addresses.
    pub(super) fn calibration_revision(&self, uid: &str) -> Option<u64> {
        Some(self.bindings.get(uid)?.calibration_revision)
    }

    /// Refuse missing bindings, receiver faults and unhealthy device reports.
    pub(super) fn check(&self, uid: &str) -> Result<&[ExclusionRect], &'static str> {
        if let Some(fault) = self.fault {
            return Err(fault);
        }
        self.bindings
            .get(uid)
            .ok_or("No Ether Dream binding")?
            .check(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const FIXTURE: &str = "0123456789abcdef0123456789abcdef";
    const ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    const OTHER: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));

    /// Use the operator-reported limits with a synthetic identifier and a normalized mask.
    pub(super) fn installation() -> Value {
        json!({"version":1,"bindings":[{
            "fixtureUid": FIXTURE, "deviceId":"020304050607",
            "hardwareRevision":1, "softwareRevision":202, "capacity":8000,
            "maxPointsPerSecond":35000, "calibrationRevision":1,
            "exclusions":[{"min":[-1,-1], "max":[1,-0.5]}]
        }]})
    }

    /// Exercise the crate decoder with independent wire bytes, including protocol version 2.
    pub(super) fn announcement() -> [u8; 36] {
        let mut bytes = [0; 36];
        bytes[..10].copy_from_slice(&[2, 3, 4, 5, 6, 7, 1, 0, 202, 0]);
        bytes[10..12].copy_from_slice(&8000_u16.to_le_bytes());
        bytes[12..16].copy_from_slice(&35000_u32.to_le_bytes());
        bytes[16] = 2;
        bytes
    }

    /// Require a recent announcement matching the complete idle profile even after a good read.
    #[test]
    fn discovery_checks_idle_limits_and_age() {
        let mut bindings = Installation::parse(installation().to_string().as_bytes()).unwrap();
        let now = Instant::now();
        assert!(bindings[FIXTURE].check(now).is_err());
        observe(&mut bindings, ADDRESS, &announcement(), now);
        let binding = &bindings[FIXTURE];
        assert_eq!(binding.check(now).unwrap()[0].max, [1.0, -0.5]);
        assert!(binding.check(now + MAX_AGE).is_err());
        assert!(binding.idle(&announcement()[..35]).is_err());
        assert!(binding.idle(&[0; 37]).is_err());
        for byte in 6..36 {
            let mut bad = announcement();
            bad[byte] ^= 1;
            observe(&mut bindings, ADDRESS, &bad, now);
            assert!(bindings[FIXTURE].check(now).is_err(), "byte {byte}");
        }
    }

    /// Accept moves after silence and reject concurrent senders, even after one disappears.
    #[test]
    fn address_is_not_identity() {
        let mut bindings = Installation::parse(installation().to_string().as_bytes()).unwrap();
        let now = Instant::now();
        observe(&mut bindings, ADDRESS, &announcement(), now);
        observe(&mut bindings, OTHER, &announcement(), now + MAX_AGE);
        assert!(bindings[FIXTURE].check(now + MAX_AGE).is_ok());
        observe(&mut bindings, ADDRESS, &announcement(), now + MAX_AGE);
        observe(&mut bindings, ADDRESS, &announcement(), now + MAX_AGE * 3);
        assert!(bindings[FIXTURE].check(now + MAX_AGE * 3).is_err());
    }

    /// Reject conflicting enrollment and inhibit both roles when addresses collide.
    #[test]
    fn duplicate_claims_fail_closed() {
        let mut config = installation();
        let mut other = config["bindings"][0].clone();
        other["fixtureUid"] = json!("1123456789abcdef0123456789abcdef");
        config["bindings"].as_array_mut().unwrap().push(other);
        assert!(Installation::parse(config.to_string().as_bytes()).is_err());
        config["bindings"][1]["deviceId"] = json!("020304050608");
        let mut bindings = Installation::parse(config.to_string().as_bytes()).unwrap();
        let now = Instant::now();
        let mut packet = announcement();
        observe(&mut bindings, ADDRESS, &packet, now);
        packet[5] = 8;
        observe(&mut bindings, ADDRESS, &packet, now);
        assert!(bindings.values().all(|b| b.conflict));
    }

    /// Never recover a partial installation or print private data after validation errors.
    #[test]
    fn invalid_setup_does_not_disclose_identifiers() {
        for (key, value) in [
            ("fixtureUid", json!("not-a-uuid")),
            ("deviceId", json!("000000000000")),
            ("calibrationRevision", json!(0)),
            ("capacity", json!(999)),
            ("maxPointsPerSecond", json!(29999)),
            ("exclusions", json!([{"min":[1,1],"max":[-1,-1]}])),
            ("address", json!("private")),
        ] {
            let mut config = installation();
            config["bindings"][0][key] = value;
            let error = Installation::parse(config.to_string().as_bytes())
                .err()
                .unwrap();
            assert!(!error.contains("private") && !error.contains("020304050607"));
        }
    }
}
