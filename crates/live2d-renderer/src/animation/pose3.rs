use std::path::Path;

use anyhow::{Context, Result, ensure};
use ayagami::pose::{Descriptor, Key, Pose};
use serde::Deserialize;

use super::assets::read_json;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Document {
    fade_in_time: Option<f32>,
    groups: Vec<Vec<RawPart>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawPart {
    id: String,
    #[serde(default)]
    link: Vec<String>,
}

pub(super) struct PoseController {
    fade: f32,
    groups: Vec<Vec<Part>>,
}

struct Part {
    selection: Key<'static>,
    key: Key<'static>,
    links: Vec<Key<'static>>,
    opacity: f32,
}

impl PoseController {
    pub(super) fn load(path: &Path, baseline: &mut Pose) -> Result<Self> {
        let document = read_json(path, "pose3.json")?;
        Self::compile(document, baseline)
            .with_context(|| format!("invalid pose3.json: {}", path.display()))
    }

    fn compile(document: Document, baseline: &mut Pose) -> Result<Self> {
        let fade = document.fade_in_time.unwrap_or(0.5);
        ensure!(fade.is_finite() && fade >= 0.0, "invalid pose fade-in time");
        let mut groups = Vec::new();
        for group in document.groups {
            let mut parts = Vec::new();
            for part in group {
                ensure!(!part.id.is_empty(), "empty pose part ID");
                let key = Key::from_part(part.id.clone());
                if !baseline.has_key(&key) {
                    continue;
                }
                let selection = Key::from_param(part.id);
                if !baseline.has_key(&selection) {
                    baseline.map_mut().add(Descriptor {
                        key: selection.clone(),
                        uid: 0,
                        name: None,
                        min: 0.0,
                        max: 1.0,
                        default: 0.0,
                    });
                }
                let opacity = if parts.is_empty() { 1.0 } else { 0.0 };
                baseline.set(&selection, opacity);
                let links = part
                    .link
                    .into_iter()
                    .map(Key::from_part)
                    .filter(|key| baseline.has_key(key))
                    .collect();
                parts.push(Part {
                    selection,
                    key,
                    links,
                    opacity,
                });
            }
            if !parts.is_empty() {
                groups.push(parts);
            }
        }
        Ok(Self { fade, groups })
    }

    pub(super) fn apply(&mut self, pose: &mut Pose, dt: f32) {
        for group in &mut self.groups {
            let visible = group
                .iter()
                .position(|part| {
                    pose.get_flattened(&part.selection)
                        .is_some_and(|value| value > 0.001)
                })
                .unwrap_or(0);
            let step = if self.fade == 0.0 {
                1.0
            } else {
                dt / self.fade
            };
            let opacity = (group[visible].opacity + step).min(1.0);
            group[visible].opacity = opacity;
            // Limit the outgoing opacity as the selected part fades in.
            let limit = 1.0 - opacity;
            let limit = if (1.0 - limit) * (1.0 - opacity) > 0.15 {
                1.0 - 0.15 / (1.0 - opacity)
            } else {
                limit
            };
            for (index, part) in group.iter_mut().enumerate() {
                if index != visible {
                    part.opacity = part.opacity.min(limit);
                }
                pose.set(&part.key, part.opacity);
            }
        }
        for part in self.groups.iter().flatten() {
            for link in &part.links {
                pose.set(link, part.opacity);
            }
        }
    }
}
