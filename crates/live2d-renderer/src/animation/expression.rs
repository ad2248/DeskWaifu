use std::path::Path;

use anyhow::{Context, Result, ensure};
use ayagami::pose::{Key, Pose, PoseMap};
use serde::Deserialize;

use super::assets::read_json;
use super::{Fade, set_value};

#[derive(Debug)]
pub(super) struct Expression {
    pub(super) fade: Fade,
    parameters: Vec<(Key<'static>, Blend, f32)>,
}

#[derive(Debug, Deserialize)]
enum Blend {
    Add,
    Multiply,
    Overwrite,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Document {
    parameters: Vec<Parameter>,
    fade_in_time: Option<f32>,
    fade_out_time: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Parameter {
    id: String,
    value: f32,
    blend: Option<Blend>,
}

impl Expression {
    pub(super) fn load(path: &Path, map: &PoseMap, require_applicable: bool) -> Result<Self> {
        let document = read_json(path, "exp3.json")?;
        Self::compile(document, map, require_applicable)
            .with_context(|| format!("invalid exp3.json: {}", path.display()))
    }

    fn compile(document: Document, map: &PoseMap, require_applicable: bool) -> Result<Self> {
        let fade = Fade::motion(
            [None, None],
            [document.fade_in_time, document.fade_out_time],
        )?;
        let mut parameters = Vec::new();
        for parameter in document.parameters {
            ensure!(!parameter.id.is_empty(), "empty expression parameter ID");
            ensure!(
                parameter.value.is_finite(),
                "non-finite expression parameter {}",
                parameter.id
            );
            if map.has_key(&Key::param(&parameter.id)) {
                parameters.push((
                    Key::from_param(parameter.id),
                    parameter.blend.unwrap_or(Blend::Add),
                    parameter.value,
                ));
            }
        }
        ensure!(
            !require_applicable || !parameters.is_empty(),
            "expression has no applicable parameters"
        );
        Ok(Self { fade, parameters })
    }

    pub(super) fn apply(&self, pose: &mut Pose, weight: f32) {
        if weight <= 0.0 {
            return;
        }
        let weight = f64::from(weight);
        for (key, blend, value) in &self.parameters {
            if let Some(base) = pose.get_flattened(key) {
                let base = f64::from(base);
                let value = f64::from(*value);
                let result = match blend {
                    Blend::Add => base + value * weight,
                    Blend::Multiply => base * (1.0 + (value - 1.0) * weight),
                    Blend::Overwrite => base * (1.0 - weight) + value * weight,
                };
                set_value(pose, key, result);
            }
        }
    }
}

#[derive(Debug)]
pub(super) struct Toggle {
    pub(super) file: std::path::PathBuf,
    pub(super) asset: Expression,
    pub(super) active: bool,
    pub(super) fade: f32,
    pub(super) remaining: Option<f64>,
    pub(super) weight: f32,
}

impl Toggle {
    fn advance_weight(&mut self, dt: f32) {
        let step = if self.fade > 0.0 { dt / self.fade } else { 1.0 };
        self.weight = if self.active {
            (self.weight + step).min(1.0)
        } else {
            (self.weight - step).max(0.0)
        };
    }

    pub(super) fn update(&mut self, pose: &mut Pose, mut dt: f32) {
        if let Some(remaining) = self.remaining {
            if f64::from(dt) >= remaining {
                let elapsed = remaining as f32;
                if elapsed > 0.0 {
                    self.advance_weight(elapsed);
                }
                self.active = false;
                self.remaining = None;
                dt -= elapsed;
            } else {
                self.remaining = Some(remaining - f64::from(dt));
            }
        }
        self.advance_weight(dt);
        self.asset.apply(pose, self.weight);
    }
}
