mod assets;
mod expression;
mod motion;
mod pose3;

use std::{
    f64::consts::PI,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use ayagami::{
    core::Model,
    pose::{Key, Pose, PoseMap},
};

use assets::{ExpressionFile, MotionFile, relative_asset};
pub(crate) use assets::{ModelSettings, read_asset, resolve_asset};
use expression::{Expression, Toggle};
use motion::Motion;
use pose3::PoseController;

use crate::TapHit;

#[derive(Clone, Copy, Debug)]
struct Fade([f64; 2]);

impl Fade {
    fn overrides(times: [Option<f32>; 2]) -> Result<[Option<f64>; 2]> {
        ensure!(
            times.iter().flatten().all(|time| time.is_finite()),
            "non-finite fade time"
        );
        Ok(times.map(|time| time.filter(|&time| time >= 0.0).map(f64::from)))
    }

    fn motion(model: [Option<f32>; 2], asset: [Option<f32>; 2]) -> Result<Self> {
        Ok(Self([1.0; 2])
            .with_overrides(Self::overrides(asset)?)
            .with_overrides(Self::overrides(model)?))
    }

    fn with_overrides(self, fade: [Option<f64>; 2]) -> Self {
        Self([fade[0].unwrap_or(self.0[0]), fade[1].unwrap_or(self.0[1])])
    }

    fn weight(self, elapsed: f64, remaining: f64) -> f32 {
        fn ease(time: f64, duration: f64) -> f64 {
            if duration == 0.0 || time >= duration {
                1.0
            } else if time <= 0.0 {
                0.0
            } else {
                (1.0 - (PI * (time / duration)).cos()) * 0.5
            }
        }
        (ease(elapsed, self.0[0]) * ease(remaining, self.0[1])) as f32
    }
}

struct Playback<T> {
    asset: T,
    elapsed: Option<f64>,
    stop_at: f64,
}

impl<T> Playback<T> {
    fn new(asset: T, stop_at: f64) -> Self {
        Self {
            asset,
            elapsed: None,
            stop_at,
        }
    }

    fn fade_out(&mut self, duration: f64) {
        if let Some(elapsed) = self.elapsed {
            self.stop_at = self.stop_at.min(elapsed + duration);
        } else {
            self.stop_at = 0.0;
        }
    }

    fn advance(&mut self, dt: f64) -> (f64, f64) {
        let elapsed = self.elapsed.map_or(0.0, |elapsed| elapsed + dt);
        self.elapsed = Some(elapsed);
        (elapsed, self.stop_at - elapsed)
    }

    fn finished(&self) -> bool {
        self.elapsed.is_some_and(|elapsed| elapsed >= self.stop_at)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    Tap,
    Forced,
}

struct Blink {
    until: f64,
}

impl Blink {
    fn new() -> Self {
        Self {
            until: rand::random_range(2.0..6.0),
        }
    }

    fn update(&mut self, dt: f64) -> f32 {
        self.until -= dt;
        let elapsed = -self.until;
        if elapsed <= 0.0 {
            1.0
        } else if elapsed < 0.1 {
            (1.0 - elapsed / 0.1) as f32
        } else if elapsed < 0.15 {
            0.0
        } else if elapsed < 0.3 {
            ((elapsed - 0.15) / 0.15) as f32
        } else {
            self.until = rand::random_range(2.0..6.0) - (elapsed - 0.3);
            1.0
        }
    }
}

pub(crate) struct Animation {
    dir: PathBuf,
    motion_groups: Vec<(String, Vec<MotionFile>)>,
    expression_files: Vec<ExpressionFile>,
    motion_priority: Option<Priority>,
    motions: Vec<Playback<Motion>>,
    expressions: Vec<Playback<Expression>>,
    expression_age: Option<f64>,
    expression_timeout: Option<f32>,
    toggles: Vec<Toggle>,
    skin_index: usize,
    next_expression: usize,
    initial_pose: Pose,
    motion_pose: Pose,
    pose: Pose,
    opacity: f32,
    pose_control: Option<PoseController>,
    blink: Option<Blink>,
    blink_ids: Vec<Key<'static>>,
    lip_ids: Vec<Key<'static>>,
    lip: Option<f32>,
    gaze: Vec<(Key<'static>, [f32; 3])>,
    look: Option<(f32, f32)>,
}

impl Animation {
    pub(crate) fn new(
        settings: ModelSettings,
        model_json: &Path,
        model: &impl Model,
    ) -> Result<Self> {
        Self::with_map(settings, model_json, model.pose_map().clone())
    }

    fn with_map(settings: ModelSettings, model_json: &Path, map: Arc<PoseMap>) -> Result<Self> {
        let dir = model_json.parent().unwrap_or(Path::new("")).to_owned();
        let mut initial_pose = Pose::with_map(map.clone());
        let pose_control = settings
            .files
            .pose
            .as_deref()
            .filter(|file| !file.is_empty())
            .map(|file| {
                PoseController::load(&resolve_asset(&dir, Path::new(file))?, &mut initial_pose)
            })
            .transpose()?;
        let ids = |name| {
            let mut result = Vec::new();
            for id in settings
                .groups
                .iter()
                .filter(|group| group.target == "Parameter" && group.name == name)
                .flat_map(|group| &group.ids)
            {
                if map.has_key(&Key::param(id)) && !result.contains(&Key::param(id)) {
                    result.push(Key::from_param(id.clone()));
                }
            }
            result
        };
        let lip_ids = ids("LipSync");
        let blink_ids = ids("EyeBlink");
        let gaze = [
            ("ParamAngleX", [30.0, 0.0, 0.0]),
            ("ParamAngleY", [0.0, 30.0, 0.0]),
            ("ParamAngleZ", [0.0, 0.0, -30.0]),
            ("ParamBodyAngleX", [10.0, 0.0, 0.0]),
            ("ParamBodyAngleY", [0.0, 10.0, 0.0]),
            ("ParamBodyAngleZ", [0.0, 0.0, -10.0]),
            ("ParamEyeBallX", [1.0, 0.0, 0.0]),
            ("ParamEyeBallY", [0.0, 1.0, 0.0]),
        ]
        .into_iter()
        .filter_map(|(id, weights)| {
            let key = Key::param(id);
            map.has_key(&key).then_some((key, weights))
        })
        .collect();
        Ok(Self {
            dir,
            motion_groups: settings.files.motions,
            expression_files: settings.files.expressions,
            motion_priority: None,
            motions: Vec::new(),
            expressions: Vec::new(),
            expression_age: None,
            expression_timeout: None,
            toggles: Vec::new(),
            skin_index: 0,
            next_expression: 0,
            motion_pose: initial_pose.clone(),
            pose: initial_pose.clone(),
            initial_pose,
            opacity: 1.0,
            pose_control,
            blink: (!blink_ids.is_empty()).then(Blink::new),
            blink_ids,
            lip_ids,
            lip: None,
            gaze,
            look: None,
        })
    }

    pub(crate) fn motion_groups(&self) -> Result<Vec<(String, u32)>> {
        self.motion_groups
            .iter()
            .map(|(name, files)| {
                let count = u32::try_from(files.len()).context("motion count out of range")?;
                Ok((name.clone(), count))
            })
            .collect()
    }

    pub(crate) fn expressions(&self) -> Result<Vec<String>> {
        Ok(self
            .expression_files
            .iter()
            .map(|entry| entry.name.clone())
            .collect())
    }

    fn load_motion(&self, group: &str, index: usize) -> Result<Motion> {
        let file = self
            .motion_groups
            .iter()
            .find(|(name, _)| name == group)
            .and_then(|(_, files)| files.get(index))
            .with_context(|| format!("unknown motion group/index: {group}/{index}"))?;
        Motion::load(file, &self.dir, self.initial_pose.map())
    }

    fn start_motion(&mut self, motion: Motion, priority: Priority) {
        self.motions.retain(|playback| playback.elapsed.is_some());
        for playback in &mut self.motions {
            playback.fade_out(playback.asset.fade.0[1]);
        }
        let stop_at = if motion.looping {
            f64::INFINITY
        } else {
            motion.duration
        };
        self.motions.push(Playback::new(motion, stop_at));
        self.motion_priority = Some(priority);
    }

    pub(crate) fn play_motion(&mut self, group: &str, index: u32) -> Result<()> {
        let motion = self.load_motion(group, index as usize)?;
        self.start_motion(motion, Priority::Forced);
        Ok(())
    }

    fn expression_at(&mut self, index: usize) -> Result<()> {
        let file = &self.expression_files[index].file;
        let path = resolve_asset(&self.dir, Path::new(file))?;
        let expression = Expression::load(&path, self.initial_pose.map(), false)?;
        self.expressions
            .retain(|playback| playback.elapsed.is_some());
        for playback in &mut self.expressions {
            playback.fade_out(playback.asset.fade.0[1]);
        }
        self.expressions
            .push(Playback::new(expression, f64::INFINITY));
        self.expression_age = Some(0.0);
        Ok(())
    }

    pub(crate) fn play_expression(&mut self, name: &str) -> Result<()> {
        let index = self
            .expression_files
            .iter()
            .position(|entry| entry.name == name)
            .with_context(|| format!("unknown expression: {name}"))?;
        self.expression_at(index)
    }

    fn cycle_expression(&mut self) -> Result<()> {
        let count = self.expression_files.len();
        if count > 0 {
            self.expression_at(self.next_expression)?;
            self.next_expression = (self.next_expression + 1) % count;
        }
        Ok(())
    }

    pub(crate) fn set_expression_timeout(&mut self, timeout: Option<f32>) -> Result<()> {
        validate_seconds(timeout)?;
        self.expression_timeout = timeout;
        Ok(())
    }

    pub(crate) fn toggle_expression(
        &mut self,
        file: &Path,
        fade_seconds: f32,
        deactivate_after: Option<f32>,
    ) -> Result<bool> {
        validate_seconds(Some(fade_seconds))?;
        validate_seconds(deactivate_after)?;
        let file = relative_asset(file)?;
        let index = if let Some(index) = self.toggles.iter().position(|toggle| toggle.file == file)
        {
            index
        } else {
            let asset = Expression::load(&self.dir.join(&file), self.initial_pose.map(), true)?;
            self.toggles.push(Toggle {
                file,
                asset,
                active: false,
                fade: 0.0,
                remaining: None,
                weight: 0.0,
            });
            self.toggles.len() - 1
        };
        let toggle = &mut self.toggles[index];
        toggle.active = !toggle.active;
        toggle.fade = fade_seconds;
        toggle.remaining = if toggle.active {
            deactivate_after.map(f64::from)
        } else {
            None
        };
        Ok(toggle.active)
    }

    pub(crate) fn expression_toggle_active(&self, file: &Path) -> Result<bool> {
        let file = relative_asset(file)?;
        Ok(self
            .toggles
            .iter()
            .any(|toggle| toggle.active && toggle.file == file))
    }

    pub(crate) fn reset_expression_toggles(&mut self) {
        self.toggles.clear();
    }

    pub(crate) fn switch_skin(&mut self) -> Result<()> {
        let count = self.motion_groups.len();
        if count == 0 {
            return self.cycle_expression();
        }
        let next = (self.skin_index + 1) % count;
        let (name, files) = &self.motion_groups[next];
        if !files.is_empty() {
            let motion = self.load_motion(name, 0)?;
            self.motions.clear();
            if count > 1 {
                self.motion_pose.clone_from(&self.initial_pose);
                self.opacity = 1.0;
            }
            self.start_motion(motion, Priority::Forced);
        }
        self.skin_index = next;
        Ok(())
    }

    pub(crate) fn tap(&mut self, hit: TapHit) -> Result<()> {
        self.look = None;
        let motion = if matches!(hit, TapHit::Body) && self.motion_priority < Some(Priority::Tap) {
            let count = self
                .motion_groups
                .iter()
                .find(|(name, _)| name == "TapBody")
                .map_or(0, |(_, files)| files.len());
            if count > 0 {
                Some(self.load_motion("TapBody", rand::random_range(0..count))?)
            } else {
                None
            }
        } else {
            None
        };
        if !matches!(hit, TapHit::Miss) {
            self.cycle_expression()?;
        }
        if let Some(motion) = motion {
            self.start_motion(motion, Priority::Tap);
        }
        Ok(())
    }

    pub(crate) fn set_lip_sync(&mut self, opening: Option<f32>) -> Result<()> {
        ensure!(
            opening.is_none_or(|value| (0.0..=1.0).contains(&value)),
            "lip sync must be finite and in 0..=1"
        );
        self.lip = opening;
        Ok(())
    }

    pub(crate) fn set_look(&mut self, target: Option<(f32, f32)>) -> Result<()> {
        ensure!(
            target.is_none_or(|(x, y)| (-1.0..=1.0).contains(&x) && (-1.0..=1.0).contains(&y)),
            "look axes must be finite and in -1..=1"
        );
        self.look = target;
        Ok(())
    }

    fn update_motions(&mut self, dt: f64) -> bool {
        if self.motions.is_empty() {
            return false;
        }
        if dt == 0.0
            && self
                .motions
                .iter()
                .all(|playback| playback.elapsed.is_some())
        {
            return true;
        }
        // Preserve motion values across frames and keep later layers out of this baseline.
        for playback in &mut self.motions {
            if playback.finished() {
                continue;
            }
            let (elapsed, remaining) = playback.advance(dt);
            let motion = &playback.asset;
            if remaining >= 0.0 || (!motion.looping && playback.stop_at == motion.duration) {
                motion.apply(
                    &mut self.motion_pose,
                    &mut self.opacity,
                    elapsed,
                    remaining.max(0.0),
                    &self.blink_ids,
                    &self.lip_ids,
                );
            }
        }
        self.motions.retain(|playback| !playback.finished());
        if self.motions.is_empty() {
            self.motion_priority = None;
        }
        true
    }

    fn update_expressions(&mut self, dt: f64) {
        if let Some(age) = &mut self.expression_age {
            *age += dt;
            if self
                .expression_timeout
                .is_some_and(|timeout| *age > f64::from(timeout))
            {
                self.expressions.clear();
                self.expression_age = None;
            }
        }
        for playback in &mut self.expressions {
            let (elapsed, remaining) = playback.advance(dt);
            if remaining > 0.0 {
                playback.asset.apply(
                    &mut self.pose,
                    playback.asset.fade.weight(elapsed, remaining),
                );
            }
        }
        self.expressions.retain(|playback| !playback.finished());
    }

    pub(crate) fn advance(&mut self, dt: f32, physics: impl FnOnce(&mut Pose)) -> (&Pose, f32) {
        let motion_updated = self.update_motions(f64::from(dt));
        self.pose.clone_from(&self.motion_pose);
        if let Some(blink) = &mut self.blink
            && !motion_updated
        {
            let opening = blink.update(f64::from(dt));
            for key in &self.blink_ids {
                set_value(&mut self.pose, key, opening.into());
            }
        }
        self.update_expressions(f64::from(dt));
        if let Some((x, y)) = self.look {
            for (key, [gain_x, gain_y, gain_xy]) in &self.gaze {
                let offset = gain_x * x + gain_y * y + gain_xy * x * y;
                if let Some(base) = self.pose.get_flattened(key) {
                    set_value(&mut self.pose, key, f64::from(base) + f64::from(offset));
                }
            }
        }
        physics(&mut self.pose);
        if let Some(controller) = &mut self.pose_control {
            controller.apply(&mut self.pose, dt);
        }
        for toggle in &mut self.toggles {
            toggle.update(&mut self.pose, dt);
        }
        if let Some(opening) = self.lip {
            for key in &self.lip_ids {
                set_value(&mut self.pose, key, opening.into());
            }
        }
        (&self.pose, self.opacity)
    }
}

fn validate_seconds(value: Option<f32>) -> Result<()> {
    ensure!(
        value.is_none_or(|value| value.is_finite() && value >= 0.0),
        "expression duration must be finite and nonnegative"
    );
    Ok(())
}

fn set_value(pose: &mut Pose, key: &Key, value: f64) {
    if let Some((_, descriptor)) = pose.map().get(key) {
        let min = f64::from(descriptor.min);
        let max = f64::from(descriptor.max);
        pose.set(key, value.clamp(min, max) as f32);
    }
}

fn blend_value(pose: &mut Pose, key: &Key, value: f32, weight: f32) {
    if weight > 0.0
        && let Some(base) = pose.get_flattened(key)
    {
        let weight = f64::from(weight);
        set_value(
            pose,
            key,
            f64::from(base) * (1.0 - weight) + f64::from(value) * weight,
        );
    }
}

#[cfg(test)]
mod tests;
