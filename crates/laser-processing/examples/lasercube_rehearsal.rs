// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Exercise two synthetic routes against the actual virtual transport and scanner grid.
//! This example has no network access and accepts no hardware addresses.

#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use nightfall_laser_processing::{
    ReferencePattern, Sample,
    lasercube::audit,
    optimizer::optimize,
    transport::{Binding, Client, Ticket, VirtualTransport, poll_group},
    virtual_dac::Publication,
};

/// Build the shared preview wave at 70% scale, with a horizontal reflection
/// and quarter-turn phase offset for the second virtual projector.
#[cfg(not(target_arch = "wasm32"))]
fn wave(right: bool, elapsed: Duration) -> Vec<Sample> {
    let phase =
        (elapsed.as_secs_f32() / 4.0 + if right { 0.25 } else { 0.0 }) * std::f32::consts::TAU;
    let (sin, cos) = phase.sin_cos();
    let source = ReferencePattern::Wave.scan(1000).expect("reference budget");
    let mut points = optimize(&source, 30_000, 30)
        .expect("reference path")
        .samples;
    for point in &mut points {
        let [x, y] = point.position;
        let x = if right { -x } else { x };
        point.position = [(x * cos - y * sin) * 0.7, (x * sin + y * cos) * 0.7];
    }
    points
}

/// Check role-specific delivery and interruption with both queues occupied.
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let ms = Duration::from_millis;
    let paths = [wave(false, ms(0)), wave(true, ms(0))];
    let next = [wave(false, ms(1000)), wave(true, ms(1000))];
    for (initial, advanced) in paths.iter().zip(&next) {
        for (a, b) in initial.iter().zip(advanced) {
            assert!((a.position[0] - b.position[1]).abs() < 1e-6);
            assert!((a.position[1] + b.position[0]).abs() < 1e-6);
        }
        audit(advanced, &vec![[0, 200, 255]; advanced.len()], 1000, 0, 0).expect("advanced wave");
    }
    let mut pair = [1, 2].map(|device| {
        let mut sink = VirtualTransport::new(Binding {
            device,
            projector: device,
            show: 1,
            calibration: 1,
        });
        assert!(sink.promote(1, 1, true));
        let status = sink.status();
        assert!(sink.verify(
            status.session,
            status.binding,
            vec![],
            &paths[(device - 1) as usize]
        ));
        assert!(sink.arm(
            ms(0),
            sink.status().session,
            Client::Local {
                host: 1,
                confirmed: true
            }
        ));
        sink
    });
    assert!(poll_group(ms(1), &mut pair));
    assert_ne!(paths[0], paths[1]);
    for (index, sink) in pair.iter_mut().enumerate() {
        let source = &paths[index];
        for sequence in [1, 2] {
            let ticket = Ticket {
                session: sink.status().session,
                sequence,
            };
            assert!(sink.submit(
                ms(sequence),
                ticket,
                Publication {
                    source,
                    published_at: ms(sequence),
                    deadline: ms(sequence + 500)
                }
            ));
            if sequence == 1 {
                let (receipt, points) = sink.dispatch(ms(sequence)).expect("first virtual cycle");
                assert_eq!(receipt, ticket);
                assert_eq!(sink.status().binding.projector, index as u64 + 1);
                assert_eq!(points, *source);
                let rgb = vec![[0, 200, 255]; points.len()];
                let result = audit(&points, &rgb, 1000, 255, 255).expect("wire round trip");
                println!("Simulated route {} · {result:?}", index + 1);
            }
        }
        assert!(sink.status().pending_points > 0 && sink.status().unacknowledged_points > 0);
    }
    let old = pair[0].status().session;
    pair[0].set_connected(false);
    assert!(pair[1].status().armed);
    assert!(!poll_group(ms(3), &mut pair));
    pair[0].set_connected(true);
    assert!(!pair[0].acknowledge(
        ms(4),
        Ticket {
            session: old,
            sequence: 1
        }
    ));
    for sink in &mut pair {
        assert!(!sink.status().armed);
        assert!(sink.dispatch(ms(5)).is_none());
    }
    println!("Simulated group stopped. Reconnect stayed disarmed. Physical timing unmeasured.");
}

/// Keep workspace example enumeration portable without a browser transport.
#[cfg(target_arch = "wasm32")]
fn main() {}
