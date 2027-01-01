// SPDX-License-Identifier: MPL-2.0

/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Reconstruct the browser's virtual projection on the native worker.
//! Device calibration, exclusions and final scanner validation belong downstream.

use std::{collections::BTreeMap, f64::consts::TAU};

use nightfall_laser_model::{LaserLibrary, LaserPattern};
use nightfall_laser_processing::{
    ReferencePattern, Sample,
    optimizer::{TimingProfile, optimize_path},
};

use super::queue::{HZ, MAX_POINTS as BUDGET, RATE};
const OVER_BUDGET: &str = "Laser cycle exceeds the virtual point budget";

type Point = (Sample, [u8; 3]);

/// Match the inclusive eight-bit function sets of the virtual laser fixture.
fn shape(level: f64) -> &'static str {
    match (level * 255.0).round() as u8 {
        0..=25 => "fan",
        26..=76 => "line",
        77..=114 => "wave",
        115..=152 => "circle",
        153..=216 => "tunnel",
        _ => "disconnected",
    }
}

/// Compile either a procedural scan or the designer's ordered coloured strokes.
fn compile(name: &str, pattern: Option<&LaserPattern>) -> Result<Vec<Point>, &'static str> {
    let timing = pattern
        .and_then(|p| p.timing)
        .map_or_else(TimingProfile::default, |t| TimingProfile {
            blank_before: t.blank_before.into(),
            blank_after: t.blank_after.into(),
            corner_dwell: t.corner_dwell,
        });
    let mut colors = Vec::new();
    let source = if let Some(strokes) = pattern.and_then(|p| p.strokes.as_ref()) {
        let mut source = Vec::new();
        for stroke in strokes {
            for vertex in stroke {
                source.push(Sample {
                    position: [vertex.x, vertex.y],
                    blanked: false,
                });
                let [_, r, g, b] = vertex.rgb.to_be_bytes();
                colors.push([r, g, b]);
            }
            // Pin the blanking edge to the endpoint before travelling to the next stroke.
            let end = *source.last().ok_or("Missing stroke endpoint")?;
            source.push(Sample {
                blanked: true,
                ..end
            });
            colors.push([0; 3]);
        }
        source
    } else {
        match name {
            "fan" => ReferencePattern::Fan,
            "line" => ReferencePattern::Line,
            "wave" => ReferencePattern::Wave,
            "circle" => ReferencePattern::Circle,
            "tunnel" => ReferencePattern::Tunnel,
            "disconnected" => ReferencePattern::Disconnected,
            _ => return Err("Unknown native laser pattern"),
        }
        .scan(BUDGET)
        .map_err(|_| OVER_BUDGET)?
    };
    let path = optimize_path(
        &source,
        (!colors.is_empty()).then_some(colors.as_slice()),
        RATE,
        HZ,
        timing,
    )
    .map_err(|_| "Invalid native laser path")?;
    if path.scan.samples.is_empty() {
        return Err(OVER_BUDGET);
    }
    if !colors.is_empty() && path.colors.len() != path.scan.samples.len() {
        return Err("Missing optimized laser colors");
    }
    Ok(path
        .scan
        .samples
        .into_iter()
        .enumerate()
        .map(|(index, point)| {
            let rgb = if point.blanked {
                [0; 3]
            } else {
                path.colors.get(index).copied().unwrap_or([255; 3])
            };
            (point, rgb)
        })
        .collect())
}

struct LayerCycle {
    points: Vec<Point>,
    speed: f32,
    radius: f64,
    angle: f64,
}

impl LayerCycle {
    /// Keep the loop cost stable while layers rotate relative to one another.
    fn travel_intervals(&self, next: &Self) -> usize {
        let distance = if self.speed == next.speed {
            let (s, c) = (next.angle - self.angle).sin_cos();
            (self.radius - next.radius * c).hypot(next.radius * s)
        } else {
            self.radius + next.radius
        };
        (distance * 16.0).ceil() as usize
    }
}

/// Reproduce laser-layer-scan.ts, including the final dark return to layer one.
fn layers(uid: &str, library: &LaserLibrary, seconds: f64) -> Result<Vec<Point>, &'static str> {
    let Some(projector) = library
        .projectors
        .iter()
        .find(|p| p.fixture_uid.simple().encode_lower(&mut [0; 32]) == uid)
    else {
        return Ok(Vec::new());
    };
    let mut cycles = Vec::new();
    let mut count = 0;
    for layer in projector.layers.layers() {
        let pattern = library
            .patterns
            .iter()
            .find(|p| p.id == layer.pattern_id)
            .ok_or("Missing laser layer pattern")?;
        if layer.intensity == 0.0 {
            continue;
        }
        pattern.validate()?;
        let mut points = compile(&pattern.shape, Some(pattern))?;
        count += points.len();
        if count > BUDGET {
            return Err(OVER_BUDGET);
        }
        let [x, y] = points[0].0.position.map(f64::from);
        let scale = f64::from(pattern.scale) / 100.0;
        let offset = f64::from(pattern.rotation) + f64::from(layer.phase);
        let angle = y.atan2(x) + offset.to_radians();
        let radius = x.hypot(y) * f64::from(pattern.scale) / 100.0;
        let rotation = (offset + f64::from(layer.speed) * 6.0 * seconds) % 360.0;
        let (s, c) = rotation.to_radians().sin_cos();
        let gain = f64::from(layer.intensity) / 100.0;
        for (sample, rgb) in &mut points {
            let [x, y] = sample.position.map(f64::from);
            sample.position = [
                (c * scale * x - s * scale * y) as f32,
                (s * scale * x + c * scale * y) as f32,
            ];
            *rgb = rgb.map(|value| (f64::from(value) * gain).round() as u8);
        }
        cycles.push(LayerCycle {
            points,
            speed: layer.speed,
            radius,
            angle,
        });
    }
    let mut result = Vec::with_capacity(count);
    for (index, cycle) in cycles.iter().enumerate() {
        let next = &cycles[(index + 1) % cycles.len()];
        let intervals = cycle.travel_intervals(next);
        if result.len() + cycle.points.len() + intervals.saturating_sub(1) > BUDGET {
            return Err(OVER_BUDGET);
        }
        result.extend_from_slice(&cycle.points);
        let start = cycle.points[0].0.position.map(f64::from);
        let end = next.points[0].0.position.map(f64::from);
        for step in 1..intervals {
            let fraction = step as f64 / intervals as f64;
            let position = std::array::from_fn(|axis| {
                (start[axis] + (end[axis] - start[axis]) * fraction) as f32
            });
            result.push((
                Sample {
                    position,
                    blanked: true,
                },
                [0; 3],
            ));
        }
    }
    Ok(result)
}

/// Convert normalized eight-bit steering to symmetric angles around code 128.
fn deflection(level: f64) -> f64 {
    let step = (level * 255.0).round();
    20_f64.to_radians() * (step - 128.0) / if step < 128.0 { 128.0 } else { 127.0 }
}

/// Evaluate one complete virtual cycle with the fixture's final RGB and intensity.
/// Unlike a partial browser preview, native playback rejects incomplete active controls.
pub(super) fn build(
    uid: &str,
    controls: &BTreeMap<String, f64>,
    library: &LaserLibrary,
) -> Result<Vec<Point>, &'static str> {
    let level = |key: &str| {
        controls
            .get(key)
            .copied()
            .filter(|v| (0.0..=1.0).contains(v))
            .ok_or("Missing or invalid laser fixture control")
    };
    let intensity = level("Intensity")?;
    if intensity == 0.0 {
        return Ok(Vec::new());
    }
    let gains = [level("Red")?, level("Green")?, level("Blue")?].map(|value| value * intensity);
    if gains == [0.0; 3] {
        return Ok(Vec::new());
    }
    let mut points = if level("LayerMode")? >= 0.5 {
        let ms = controls
            .get("ShowTimeMs")
            .copied()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or("Invalid laser show time")?;
        layers(uid, library, ms / 1000.0)?
    } else {
        compile(shape(level("Pattern")?), None)?
    };

    // Same YXZ steering and aperture orientation as projectCycle in laser-frame.ts.
    let slope = (6.0 + 24.0 * level("Zoom")?).to_radians().tan();
    let (sp, cp) = (-deflection(level("ScanY")?)).sin_cos();
    let (sy, cy) = (-deflection(level("ScanX")?)).sin_cos();
    let (s, c) = (-TAU * level("ScanRotation")?).sin_cos();
    let radius = (5.0_f64 / 3.0).sqrt();
    for (sample, rgb) in &mut points {
        let [x, y] = sample.position.map(f64::from);
        let (x, y) = (-x * slope, y * slope);
        let (u, v) = (x * c - y * s, x * s + y * c);
        sample.position = [
            (-(u * cy + (v * sp + cp) * sy) / radius) as f32,
            ((v * cp - sp) / radius) as f32,
        ];
        if !sample.position.iter().all(|v| (-1.0..=1.0).contains(v)) {
            return Err("Invalid projected laser coordinates");
        }
        *rgb = std::array::from_fn(|i| (f64::from(rgb[i]) * gains[i]).round() as u8);
    }
    if points.iter().all(|(_, rgb)| *rgb == [0; 3]) {
        points.clear();
    }
    Ok(points)
}

#[cfg(test)]
mod tests {
    use nightfall_laser_model::{
        LaserLayer, LaserProjector, LaserTiming, LaserVertex, LayerId, PatternId,
    };
    use nightfall_laser_processing::optimizer::validate_cycle;

    use super::*;

    const UID: &str = "11111111111111111111111111111111";

    /// Use full spread and centered aim so one unit projects to 1/sqrt(5).
    fn controls() -> BTreeMap<String, f64> {
        [
            ("Intensity", 1.0),
            ("Red", 1.0),
            ("Green", 0.5),
            ("Blue", 0.0),
            ("Zoom", 1.0),
            ("ScanY", 0.5),
            ("ScanX", 0.5),
            ("ScanRotation", 0.0),
            ("Pattern", 0.0),
            ("ShowTimeMs", 0.0),
            ("LayerMode", 1.0),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
    }

    /// Create a single pattern shared by independent instances with different velocities.
    fn library(name: &str, speeds: &[f32]) -> LaserLibrary {
        let id = PatternId("22222222222222222222222222222222".parse().unwrap());
        let layers = speeds
            .iter()
            .enumerate()
            .map(|(i, &speed)| LaserLayer {
                id: LayerId(format!("{:032x}", i + 3).parse().unwrap()),
                pattern_id: id,
                phase: 0.0,
                intensity: 50.0,
                speed,
            })
            .collect::<Vec<_>>();
        LaserLibrary {
            patterns: vec![LaserPattern {
                id,
                name: "Test".into(),
                shape: name.into(),
                scale: 100.0,
                rotation: 0.0,
                strokes: None,
                timing: None,
            }],
            projectors: vec![LaserProjector {
                fixture_uid: UID.parse().unwrap(),
                layers: layers.try_into().unwrap(),
            }],
        }
    }

    /// Every projected seam and blanking edge must pass the virtual scanner's validator.
    fn check(points: &[Point]) {
        assert!(!points.is_empty());
        assert!(
            points
                .iter()
                .all(|(point, color)| !point.blanked || *color == [0; 3])
        );
        let samples: Vec<_> = points.iter().map(|(p, _)| *p).collect();
        validate_cycle(&samples, RATE, HZ).unwrap();
    }

    /// Verify all selector boundaries and independently check the sign of centered rotation.
    #[test]
    fn selector_and_projection() {
        let library = LaserLibrary::default();
        let mut desk = controls();
        desk.insert("LayerMode".into(), 0.0);
        for (start, end, name) in [
            (0, 25, "fan"),
            (26, 76, "line"),
            (77, 114, "wave"),
            (115, 152, "circle"),
            (153, 216, "tunnel"),
            (217, 255, "disconnected"),
        ] {
            for code in [start, end] {
                let value = f64::from(code) / 255.0;
                assert_eq!(shape(value), name);
                desk.insert("Pattern".into(), value);
                let points = build(UID, &desk, &library).unwrap();
                check(&points);
                assert!(points.iter().any(|(_, rgb)| *rgb == [255, 128, 0]));
            }
        }
        desk.insert("Pattern".into(), 0.0);
        desk.insert("ScanRotation".into(), 0.25);
        let points = build(UID, &desk, &library).unwrap();
        let [x, y] = points[0].0.position;
        assert!(x.abs() < 1e-6 && (y + 1.0 / 5_f32.sqrt()).abs() < 1e-6);
    }

    /// Counter-rotating scans reserve their worst-case dark travel even when aligned.
    #[test]
    fn animation_keeps_seam_cost_stable() {
        let library = library("fan", &[15.0, -15.0]);
        let mut desk = controls();
        let start = build(UID, &desk, &library).unwrap();
        desk.insert("ShowTimeMs".into(), 1000.0);
        let turned = build(UID, &desk, &library).unwrap();
        check(&turned);
        assert_eq!(start.len(), turned.len());
        assert_ne!(start, turned);
        let fan = compile("fan", None).unwrap();
        assert_eq!(turned.len(), 2 * (fan.len() + 31));
        assert!(turned[0].0.position[1] < -0.44);
        assert!(turned[fan.len() + 31].0.position[1] > 0.44);
        assert!(turned.iter().any(|(_, rgb)| *rgb == [128, 64, 0]));
        desk.insert("ShowTimeMs".into(), 0.0);
        assert_eq!(build(UID, &desk, &library).unwrap(), start);
    }

    /// Timed vector strokes keep segment RGB and explicit dark travel after master scaling.
    #[test]
    fn ordered_coloured_strokes() {
        let mut library = library("vector", &[0.0]);
        library.patterns[0].strokes = Some(vec![
            vec![
                LaserVertex {
                    x: -1.0,
                    y: 0.0,
                    rgb: 0xff0000,
                },
                LaserVertex {
                    x: -0.5,
                    y: 0.0,
                    rgb: 0xff0000,
                },
            ],
            vec![
                LaserVertex {
                    x: 0.5,
                    y: 0.0,
                    rgb: 0x00ff00,
                },
                LaserVertex {
                    x: 1.0,
                    y: 0.0,
                    rgb: 0x00ff00,
                },
            ],
        ]);
        let mut desk = controls();
        desk.insert("Intensity".into(), 0.5);
        let plain = build(UID, &desk, &library).unwrap();
        library.patterns[0].timing = Some(LaserTiming {
            blank_before: 2,
            blank_after: 3,
            corner_dwell: false,
        });
        let timed = build(UID, &desk, &library).unwrap();
        check(&timed);
        assert_eq!(timed.len(), plain.len() + 10);
        for (point, rgb) in timed {
            let x = point.position[0];
            if x.abs() < 0.22 {
                assert!(point.blanked);
            }
            if !point.blanked {
                assert_eq!(rgb, if x < 0.0 { [64, 0, 0] } else { [0, 32, 0] });
            }
        }
    }

    /// Dark controls produce an empty cycle, while invalid or excessive work rejects atomically.
    #[test]
    fn no_partial_scans() {
        let library = library("tunnel", &[0.0, 0.0]);
        let mut desk = controls();
        assert_eq!(build(UID, &desk, &library), Err(OVER_BUDGET));
        assert!(build("unassigned", &desk, &library).unwrap().is_empty());
        desk.insert("Intensity".into(), 0.0);
        assert!(build(UID, &desk, &library).unwrap().is_empty());
        desk.insert("Intensity".into(), f64::NAN);
        assert!(build(UID, &desk, &library).is_err());
        desk.insert("Intensity".into(), 1.0);
        desk.insert("LayerMode".into(), 0.0);
        desk.remove("ScanX");
        assert!(build(UID, &desk, &library).is_err());
    }
}
