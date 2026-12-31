// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Offline LaserCube Network sample audit. No device commands or sockets.
//! Wire layout follows laser-dac 0.14.3, protocols/lasercube_network.
//! Only a summary leaves this module. Actual device behavior requires measurement.

use crate::{
    Sample,
    optimizer::{ScanError, validate_cycle},
};

const PACKET_POINTS: usize = 140;
const RATE: u32 = 30_000;
const REFRESH: u32 = 30;

/// Simulated packet and FIFO costs for a single validated virtual cycle.
#[derive(Debug, PartialEq)]
pub struct Audit {
    pub points: usize,
    pub packets: usize,
    pub bytes: usize,
    pub blanked: usize,
    pub max_dwell: usize,
}

/// A rejected batch must never be truncated or silently resampled.
#[derive(Debug, PartialEq)]
pub enum Rejection {
    InvalidInput,
    Source(ScanError),
    Quantized(ScanError),
    InsufficientSpace,
    CorruptPacket,
}

/// Convert normalized coordinates to the scanner grid. Y increases down the wire.
fn grid(v: f32, inverted: bool) -> u16 {
    let unit = (v + 1.0) * 0.5;
    let position = if inverted { 1.0 - unit } else { unit };
    (position * 4095.0).round() as u16
}

/// Serialize a single in-memory datagram in commanded order, forcing blanked RGB to zero.
fn packet(points: &[Sample], colors: &[[u8; 3]], sequence: u8, transfer: u8) -> Vec<u8> {
    let mut data = Vec::with_capacity(4 + 10 * points.len());
    data.extend_from_slice(&[0xa9, 0, sequence, transfer]);
    for (point, rgb) in points.iter().zip(colors) {
        let [x, y] = point.position;
        let [r, g, b] = if point.blanked {
            [0; 3]
        } else {
            rgb.map(|v| (u16::from(v) * 257) >> 4)
        };
        for value in [grid(x, false), grid(y, true), r, g, b] {
            data.extend_from_slice(&value.to_le_bytes());
        }
    }
    data
}

/// Independently read packet boundaries, RGB blanking and positions back into a cycle.
fn decode(
    data: &[u8],
    sequence: u8,
    transfer: u8,
    expected: impl ExactSizeIterator<Item = [u8; 3]>,
    output: &mut Vec<Sample>,
) -> Result<(), Rejection> {
    if data.get(..4) != Some(&[0xa9, 0, sequence, transfer]) {
        return Err(Rejection::CorruptPacket);
    }
    let (records, rest) = data[4..].as_chunks::<10>();
    if records.is_empty() || records.len() > PACKET_POINTS || !rest.is_empty() {
        return Err(Rejection::CorruptPacket);
    }
    if records.len() != expected.len() {
        return Err(Rejection::CorruptPacket);
    }
    for (record, rgb) in records.iter().zip(expected) {
        let words: [[u8; 2]; 5] = record
            .as_chunks::<2>()
            .0
            .try_into()
            .map_err(|_| Rejection::CorruptPacket)?;
        let [x, y, r, g, b] = words.map(u16::from_le_bytes);
        // Check the replicated high nibble independently of the encoder's scaling.
        if x > 4095 || y > 4095 || [r, g, b] != rgb.map(|v| (u16::from(v) << 4) | u16::from(v >> 4))
        {
            return Err(Rejection::CorruptPacket);
        }
        output.push(Sample {
            position: [
                f32::from(x) * 2.0 / 4095.0 - 1.0,
                1.0 - f32::from(y) * 2.0 / 4095.0,
            ],
            blanked: r | g | b == 0,
        });
    }
    Ok(())
}

/// Audit an already processed 30 kpps cycle, including the return seam, against
/// one simulated FIFO reading. This has no transport or authorization side effects.
pub fn audit(
    points: &[Sample],
    colors: &[[u8; 3]],
    free: u16,
    sequence: u8,
    transfer: u8,
) -> Result<Audit, Rejection> {
    if points.is_empty()
        || points.len() != colors.len()
        || points.len() > 1000
        || points
            .iter()
            .any(|p| p.position.iter().any(|n| !(-1.0..=1.0).contains(n)))
        || points
            .iter()
            .zip(colors)
            .any(|(p, c)| !p.blanked && *c == [0; 3])
    {
        return Err(Rejection::InvalidInput);
    }
    validate_cycle(points, RATE, REFRESH).map_err(Rejection::Source)?;
    if points.len() > usize::from(free) {
        return Err(Rejection::InsufficientSpace);
    }
    let mut output = Vec::with_capacity(points.len());
    let mut bytes = 0;
    let mut packets = 0;
    for (i, (chunk, rgb)) in points
        .chunks(PACKET_POINTS)
        .zip(colors.chunks(PACKET_POINTS))
        .enumerate()
    {
        let index = sequence.wrapping_add(i as u8);
        // Match the 0.14.3 FIFO implementation for this offline comparison.
        let transfer = transfer.wrapping_add(i as u8);
        let data = packet(chunk, rgb, index, transfer);
        bytes += data.len();
        packets += 1;
        let expected = chunk
            .iter()
            .zip(rgb)
            .map(|(p, c)| if p.blanked { [0; 3] } else { *c });
        decode(&data, index, transfer, expected, &mut output)?;
    }
    if output.len() != points.len()
        || points.iter().zip(&output).any(|(a, b)| {
            a.blanked != b.blanked
                || (a.position[0] - b.position[0]).abs() > 1.0 / 4095.0 + f32::EPSILON
                || (a.position[1] - b.position[1]).abs() > 1.0 / 4095.0 + f32::EPSILON
        })
    {
        return Err(Rejection::CorruptPacket);
    }
    let scan = validate_cycle(&output, RATE, REFRESH).map_err(Rejection::Quantized)?;
    Ok(Audit {
        points: output.len(),
        packets,
        bytes,
        blanked: scan.diagnostics.blanked,
        max_dwell: scan.diagnostics.max_dwell,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ReferencePattern, optimizer::optimize};

    /// Verify little-endian XYRGB, inverted Y, zero blanking and exact header counter order.
    #[test]
    fn wire_layout() {
        let p = Sample {
            position: [-1.0, -1.0],
            blanked: false,
        };
        let off = Sample { blanked: true, ..p };
        let bytes = packet(&[p, off], &[[255, 128, 1]; 2], 255, 7);
        assert_eq!(
            bytes,
            [
                169, 0, 255, 7, 0, 0, 255, 15, 255, 15, 8, 8, 16, 0, 0, 0, 255, 15, 0, 0, 0, 0, 0,
                0
            ]
        );
        let mut out = vec![];
        let expected = [[255, 128, 1], [0; 3]];
        assert!(decode(&bytes, 0, 7, expected.into_iter(), &mut out).is_err());
        assert!(decode(&bytes[..23], 255, 7, expected.into_iter(), &mut out).is_err());
        let mut corrupt = bytes;
        corrupt[8] ^= 1;
        assert!(decode(&corrupt, 255, 7, expected.into_iter(), &mut out).is_err());
        assert!(out.is_empty());
    }

    /// A motion-valid source can collapse into a stationary stroke after grid rounding.
    #[test]
    fn rejects_coincident_coordinates() {
        let point = Sample {
            position: [0.1, 0.1],
            blanked: false,
        };
        let start = Sample {
            blanked: true,
            ..point
        };
        let last = Sample {
            position: [0.100001, 0.1],
            ..point
        };
        let end = Sample {
            blanked: true,
            ..last
        };
        assert!(matches!(
            audit(
                &[start, point, last, end, start],
                &[[255, 0, 0]; 5],
                1000,
                0,
                0
            ),
            Err(Rejection::Quantized(ScanError::StationaryStroke(_)))
        ));
    }

    /// Never release a partial packet or allow rounding to create an excessive lit step.
    #[test]
    fn rejects_rounding_and_short_fifo() {
        let mut points = optimize(&ReferencePattern::Fan.scan(1000).unwrap(), RATE, REFRESH)
            .unwrap()
            .samples;
        let colors = vec![[0, 255, 255]; points.len()];
        assert!(matches!(
            audit(&points, &colors, 1000, 255, 0),
            Err(Rejection::Quantized(ScanError::InvalidStep(_)))
        ));
        for p in &mut points {
            p.position[0] *= 0.75;
        }
        assert_eq!(
            audit(&points, &colors, 100, 255, 0),
            Err(Rejection::InsufficientSpace)
        );
        let report = audit(&points, &colors, 1000, 255, 0).unwrap();
        assert_eq!(report.packets, 2);
        assert_eq!(report.points, points.len());
        assert_eq!(report.bytes, 8 + 10 * points.len());
    }
}
