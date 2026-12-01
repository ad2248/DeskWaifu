use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read as _,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, de, de::DeserializeOwned};

const MAX_ASSET_BYTES: u64 = 128 * 1024 * 1024;
const MAX_METADATA: usize = 128;

pub(crate) fn read_asset(path: &Path) -> Result<Vec<u8>> {
    let read = || -> Result<Vec<u8>> {
        let metadata = fs::metadata(path)?;
        ensure!(metadata.is_file(), "expected a regular file");
        ensure!(
            (1..=MAX_ASSET_BYTES).contains(&metadata.len()),
            "asset size must be in 1..={MAX_ASSET_BYTES} bytes"
        );
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_ASSET_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == metadata.len(),
            "asset size changed while reading"
        );
        Ok(bytes)
    };
    read().with_context(|| format!("cannot read asset {}", path.display()))
}

pub(super) fn relative_asset(path: &Path) -> Result<PathBuf> {
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) if !name.as_encoded_bytes().contains(&0) => relative.push(name),
            Component::CurDir => {}
            _ => anyhow::bail!("expected a relative model asset path: {}", path.display()),
        }
    }
    ensure!(
        !relative.as_os_str().is_empty(),
        "expected a nonempty relative model asset path: {}",
        path.display()
    );
    Ok(relative)
}

pub(crate) fn resolve_asset(dir: &Path, relative: &Path) -> Result<PathBuf> {
    Ok(dir.join(relative_asset(relative)?))
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path, format: &str) -> Result<T> {
    let bytes = read_asset(path)?;
    serde_json::from_slice(&bytes).with_context(|| format!("invalid {format}: {}", path.display()))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct ModelSettings {
    version: u32,
    #[serde(rename = "FileReferences")]
    pub(crate) files: ModelFiles,
    #[serde(default)]
    pub(crate) layout: BTreeMap<String, f32>,
    #[serde(default)]
    pub(crate) hit_areas: Vec<HitArea>,
    #[serde(default)]
    pub(super) groups: Vec<ParameterGroup>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct ModelFiles {
    pub(crate) moc: String,
    pub(crate) textures: Vec<String>,
    pub(crate) physics: Option<String>,
    pub(super) pose: Option<String>,
    #[serde(default, deserialize_with = "motion_groups")]
    pub(super) motions: Vec<(String, Vec<MotionFile>)>,
    #[serde(default)]
    pub(super) expressions: Vec<ExpressionFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct HitArea {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct ParameterGroup {
    pub(super) target: String,
    pub(super) name: String,
    pub(super) ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct MotionFile {
    pub(super) file: String,
    pub(super) fade_in_time: Option<f32>,
    pub(super) fade_out_time: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct ExpressionFile {
    pub(super) name: String,
    pub(super) file: String,
}

// Motion groups are a JSON object, with skin order taken from the file.
fn motion_groups<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<(String, Vec<MotionFile>)>, D::Error> {
    struct OrderedGroups;

    impl<'de> de::Visitor<'de> for OrderedGroups {
        type Value = Vec<(String, Vec<MotionFile>)>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an object of named motion groups")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut groups = Vec::new();
            while let Some((name, files)) = map.next_entry::<String, Vec<MotionFile>>()? {
                if groups.iter().any(|(previous, _)| previous == &name) {
                    return Err(de::Error::custom(format!("duplicate motion group {name}")));
                }
                if groups.len() == MAX_METADATA {
                    return Err(de::Error::custom("too many motion groups"));
                }
                groups.push((name, files));
            }
            Ok(groups)
        }
    }

    deserializer.deserialize_map(OrderedGroups)
}

impl ModelSettings {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let mut settings: Self = read_json(path, "model3.json")?;
        settings.files.physics = settings.files.physics.filter(|file| !file.is_empty());
        settings.files.pose = settings.files.pose.filter(|file| !file.is_empty());
        settings
            .validate()
            .with_context(|| format!("invalid model3.json: {}", path.display()))?;
        Ok(settings)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 3,
            "unsupported model version {}",
            self.version
        );
        ensure!(!self.files.textures.is_empty(), "model has no textures");
        ensure!(
            self.files.expressions.len() <= MAX_METADATA,
            "too many expressions"
        );
        ensure!(
            self.layout.values().all(|value| value.is_finite()),
            "non-finite layout value"
        );
        for name in self.files.motions.iter().map(|(group, _)| group).chain(
            self.files
                .expressions
                .iter()
                .map(|expression| &expression.name),
        ) {
            ensure!(
                !name.is_empty() && name.len() <= MAX_METADATA && !name.contains('\0'),
                "invalid animation name {name:?}"
            );
        }
        for motion in self.files.motions.iter().flat_map(|(_, motions)| motions) {
            ensure!(
                motion.fade_in_time.is_none_or(f32::is_finite),
                "non-finite FadeInTime in {}",
                motion.file
            );
            ensure!(
                motion.fade_out_time.is_none_or(f32::is_finite),
                "non-finite FadeOutTime in {}",
                motion.file
            );
        }
        for file in std::iter::once(&self.files.moc)
            .chain(&self.files.textures)
            .chain(self.files.physics.iter().filter(|file| !file.is_empty()))
            .chain(self.files.pose.iter().filter(|file| !file.is_empty()))
            .chain(
                self.files
                    .motions
                    .iter()
                    .flat_map(|(_, motions)| motions.iter().map(|motion| &motion.file)),
            )
            .chain(
                self.files
                    .expressions
                    .iter()
                    .map(|expression| &expression.file),
            )
        {
            relative_asset(Path::new(file))?;
        }
        Ok(())
    }
}
