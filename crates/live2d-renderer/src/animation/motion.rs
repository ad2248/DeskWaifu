use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use ayagami::pose::{Key, Pose, PoseMap};
use serde::Deserialize;

use super::assets::{MotionFile, read_json, resolve_asset};
use super::{Fade, blend_value, set_value};

#[derive(Debug)]
pub(super) struct Motion {
    pub(super) fade: Fade,
    pub(super) duration: f64,
    pub(super) looping: bool,
    curves: Vec<Curve>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Document {
    version: u32,
    meta: Meta,
    curves: Vec<RawCurve>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Meta {
    duration: f64,
    #[serde(rename = "Loop", default)]
    looping: bool,
    #[serde(default)]
    are_beziers_restricted: bool,
    fade_in_time: Option<f32>,
    fade_out_time: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawCurve {
    target: String,
    id: String,
    segments: Vec<f64>,
    fade_in_time: Option<f32>,
    fade_out_time: Option<f32>,
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Parameter(Key<'static>),
    Part(Key<'static>),
    Opacity,
    EyeBlink,
    LipSync,
}

#[derive(Debug)]
struct Curve {
    target: Target,
    fade: [Option<f64>; 2],
    points: Segments,
}

#[derive(Debug, Copy, Clone)]
struct Point {
    time: f64,
    value: f64,
}

impl Point {
    fn parse(time: f64, value: f64) -> Result<Self> {
        ensure!(
            time.is_finite() && time >= 0.0,
            "invalid segment time {time}"
        );
        ensure!((value as f32).is_finite(), "non-finite segment value");
        Ok(Self { time, value })
    }
}

#[derive(Debug)]
enum SegmentKind {
    Linear,
    Bezier(Point, Point),
    Stepped,
    InverseStepped,
}

#[derive(Debug)]
struct Segment {
    kind: SegmentKind,
    end: Point,
}

#[derive(Debug)]
struct Segments {
    start: Point,
    segments: Vec<Segment>,
    restricted: bool,
}

impl Segments {
    fn parse(raw: &[f64], restricted: bool) -> Result<Self> {
        let [time, value, rest @ ..] = raw else {
            bail!("curve requires an initial time and value");
        };
        let mut rest = rest;
        let start = Point::parse(*time, *value)?;
        let mut previous = start;
        let mut segments = Vec::new();
        while let Some((&kind, data)) = rest.split_first() {
            let (kind, end, next) = match (kind, data) {
                (1.0, [at, av, bt, bv, et, ev, next @ ..]) => {
                    let a = Point::parse(*at, *av)?;
                    let b = Point::parse(*bt, *bv)?;
                    let end = Point::parse(*et, *ev)?;
                    ensure!(
                        (previous.time..=end.time).contains(&a.time)
                            && (previous.time..=end.time).contains(&b.time),
                        "Bezier control point time is outside its segment"
                    );
                    (SegmentKind::Bezier(a, b), end, next)
                }
                (0.0..=3.0, [time, value, next @ ..]) if matches!(kind, 0.0 | 2.0 | 3.0) => {
                    let kind = match kind {
                        0.0 => SegmentKind::Linear,
                        2.0 => SegmentKind::Stepped,
                        _ => SegmentKind::InverseStepped,
                    };
                    (kind, Point::parse(*time, *value)?, next)
                }
                (0.0 | 1.0 | 2.0 | 3.0, _) => bail!("truncated segment type {kind}"),
                _ => bail!("unknown segment type {kind}"),
            };
            ensure!(end.time > previous.time, "segment times must increase");
            segments.push(Segment { kind, end });
            previous = end;
            rest = next;
        }
        Ok(Self {
            start,
            segments,
            restricted,
        })
    }

    fn value(&self, time: f64) -> f32 {
        if time < self.start.time {
            return self.start.value as f32;
        }
        let i = self
            .segments
            .partition_point(|segment| segment.end.time <= time);
        let start = if i == 0 {
            self.start
        } else {
            self.segments[i - 1].end
        };
        let Some(segment) = self.segments.get(i) else {
            return start.value as f32;
        };
        let end = segment.end;
        let frac = (time - start.time) / (end.time - start.time);
        let value = match segment.kind {
            SegmentKind::Linear => mix(start.value, end.value, frac),
            SegmentKind::Stepped => start.value,
            SegmentKind::InverseStepped => end.value,
            SegmentKind::Bezier(a, b) => {
                let t = if self.restricted {
                    frac
                } else {
                    // Invert the monotone time component, then evaluate the value component.
                    let mut lo = 0.0;
                    let mut hi = 1.0;
                    for _ in 0..28 {
                        let mid = (lo + hi) * 0.5;
                        if cubic(start.time, a.time, b.time, end.time, mid) < time {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    (lo + hi) * 0.5
                };
                cubic(start.value, a.value, b.value, end.value, t)
            }
        };
        value as f32
    }
}

fn mix(from: f64, to: f64, weight: f64) -> f64 {
    from * (1.0 - weight) + to * weight
}

fn cubic(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let a = mix(p0, p1, t);
    let b = mix(p1, p2, t);
    let c = mix(p2, p3, t);
    mix(mix(a, b, t), mix(b, c, t), t)
}

impl Motion {
    pub(super) fn load(file: &MotionFile, dir: &Path, map: &PoseMap) -> Result<Self> {
        let path = resolve_asset(dir, Path::new(&file.file))?;
        let document = read_json(&path, "motion3.json")?;
        Self::compile(document, file, map)
            .with_context(|| format!("invalid motion3.json: {}", path.display()))
    }

    fn compile(document: Document, file: &MotionFile, map: &PoseMap) -> Result<Self> {
        let meta = document.meta;
        ensure!(
            document.version == 3,
            "unsupported motion version {}",
            document.version
        );
        ensure!(
            meta.duration.is_finite() && meta.duration > 0.0,
            "motion duration must be finite and positive"
        );
        let fade = Fade::motion(
            [file.fade_in_time, file.fade_out_time],
            [meta.fade_in_time, meta.fade_out_time],
        )?;
        let mut curves = Vec::new();
        for raw in document.curves {
            ensure!(!raw.id.is_empty(), "empty motion curve ID");
            let points = Segments::parse(&raw.segments, meta.are_beziers_restricted)
                .with_context(|| format!("curve {}/{}", raw.target, raw.id))?;
            let fade = Fade::overrides([raw.fade_in_time, raw.fade_out_time])?;
            let target = match raw.target.as_str() {
                "Parameter" if map.has_key(&Key::param(&raw.id)) => {
                    Target::Parameter(Key::from_param(raw.id))
                }
                "PartOpacity" if map.has_key(&Key::part(&raw.id)) => {
                    Target::Part(Key::from_part(raw.id))
                }
                "Model" => match raw.id.as_str() {
                    "Opacity" => Target::Opacity,
                    "EyeBlink" => Target::EyeBlink,
                    "LipSync" => Target::LipSync,
                    _ => continue,
                },
                "Parameter" | "PartOpacity" => continue,
                _ => bail!("unknown curve target {:?}", raw.target),
            };
            curves.push(Curve {
                target,
                fade,
                points,
            });
        }
        Ok(Self {
            fade,
            duration: meta.duration,
            looping: meta.looping,
            curves,
        })
    }

    pub(super) fn apply(
        &self,
        pose: &mut Pose,
        opacity: &mut f32,
        elapsed: f64,
        remaining: f64,
        blink_ids: &[Key<'static>],
        lip_ids: &[Key<'static>],
    ) {
        let time = if self.looping {
            elapsed % self.duration
        } else {
            elapsed.min(self.duration)
        };
        let effect = |target| self.curves.iter().find(|curve| curve.target == target);
        let blink = effect(Target::EyeBlink);
        let lip = effect(Target::LipSync);
        for curve in &self.curves {
            let weight = self
                .fade
                .with_overrides(curve.fade)
                .weight(elapsed, remaining);
            let mut value = curve.points.value(time);
            match &curve.target {
                Target::Parameter(key) => {
                    if let Some(blink) = blink.filter(|_| blink_ids.contains(key)) {
                        value *= blink.points.value(time).clamp(0.0, 1.0);
                    }
                    if let Some(lip) = lip.filter(|_| lip_ids.contains(key)) {
                        value += lip.points.value(time);
                    }
                    blend_value(pose, key, value, weight);
                }
                Target::Part(key) => {
                    blend_value(pose, key, value, weight);
                    if let Key::Part(id) = key {
                        let selection = Key::param(id);
                        if pose.has_key(&selection) {
                            blend_value(pose, &selection, value, weight);
                        }
                    }
                }
                Target::Opacity => {
                    *opacity = mix(
                        (*opacity).into(),
                        value.clamp(0.0, 1.0).into(),
                        weight.into(),
                    ) as f32
                }
                Target::EyeBlink | Target::LipSync => {}
            }
        }
        for (curve, ids, is_blink) in [(blink, blink_ids, true), (lip, lip_ids, false)] {
            if let Some(curve) = curve {
                let value = curve.points.value(time);
                let weight = self
                    .fade
                    .with_overrides(curve.fade)
                    .weight(elapsed, remaining);
                for key in ids {
                    if self.curves.iter().any(|curve| matches!(&curve.target, Target::Parameter(animated) if animated == key)) {
                        continue;
                    }
                    if is_blink {
                        blend_value(pose, key, value, weight);
                    } else if let Some(base) = pose.get_flattened(key) {
                        set_value(pose, key, base as f64 + value as f64 * weight as f64);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_segments_at_boundaries_and_solves_bezier_time() {
        let curve =
            Segments::parse(&[0., 0., 0., 1., 1., 2., 2., 0.25, 3., 3., 0.75], false).unwrap();
        for (time, expected) in [
            (-0.1, 0.),
            (0.5, 0.5),
            (1., 1.),
            (1.9, 1.),
            (2., 0.75),
            (4., 0.75),
        ] {
            assert_eq!(curve.value(time), expected);
        }
        let points = [0., 0., 1., 0., 0., 0., 0., 1., 1.];
        let restricted = Segments::parse(&points, true).unwrap();
        let unrestricted = Segments::parse(&points, false).unwrap();
        assert_eq!(restricted.value(0.125), 0.125_f32.powi(3));
        assert!((unrestricted.value(0.125) - 0.125).abs() < 1e-6);
    }

    #[test]
    fn rejects_truncated_invalid_and_backwards_segments() {
        for points in [
            &[0., 1., 1., 0.5, 1.][..],
            &[0., 2., 9., 1., 2.],
            &[1., 2., 2., 0., 1.],
        ] {
            assert!(Segments::parse(points, false).is_err());
        }
    }
}
