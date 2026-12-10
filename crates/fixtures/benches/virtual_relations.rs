// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

use std::env;

use bevy_app::{App, Update};
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use nightfall_fixtures::relations::apply_virtual_relations;
use nightfall_fixtures::testing::{patch_bench_fixtures, patch_bench_virtual_dimmer_fixtures};
use nightfall_io::OutputTransport;

const DEFAULT_FIXTURE_COUNTS: &[usize] = &[64, 512, 2_048];

/// Registers the virtual relation benchmark group.
///
/// `rgbw_virtual_dimmer` patches LED fixtures dimmed by the built-in virtual dimmer, so every
/// frame the console scales their colors through relations. `spot` patches fixtures without
/// one, measuring the fixed per-frame cost the system adds to rigs with no virtual relations.
fn bench_virtual_relations(c: &mut Criterion) {
    let fixture_counts = configured_counts(
        "NIGHTFALL_VIRTUAL_RELATIONS_BENCH_FIXTURE_COUNTS",
        DEFAULT_FIXTURE_COUNTS,
    );

    let mut group = c.benchmark_group("virtual_relations_apply");
    for &fixture_count in &fixture_counts {
        group.throughput(Throughput::Elements(fixture_count as u64));
        for name in ["rgbw_virtual_dimmer", "spot"] {
            let mut app = App::new();
            if name == "spot" {
                patch_bench_fixtures(app.world_mut(), fixture_count, &OutputTransport::Disabled);
            } else {
                patch_bench_virtual_dimmer_fixtures(
                    app.world_mut(),
                    fixture_count,
                    &OutputTransport::Disabled,
                );
            }
            app.add_systems(Update, apply_virtual_relations);
            app.update();

            let id = format!("{name}/fixtures={fixture_count}");
            group.bench_function(BenchmarkId::from_parameter(id), |b| {
                b.iter(|| app.update());
            });
        }
    }
    group.finish();
}

/// Reads a comma-separated count list from the environment, falling back to `defaults`.
fn configured_counts(variable: &str, defaults: &[usize]) -> Vec<usize> {
    env::var(variable)
        .ok()
        .map(|value| {
            value
                .split(',')
                .filter_map(|part| part.trim().parse::<usize>().ok())
                .collect::<Vec<_>>()
        })
        .filter(|values| !values.is_empty())
        .unwrap_or_else(|| defaults.to_vec())
}

criterion_group!(benches, bench_virtual_relations);
criterion_main!(benches);
