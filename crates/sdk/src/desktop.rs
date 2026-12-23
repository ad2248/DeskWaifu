//! 宿主提供的模型覆盖层能力。

use serde::Serialize;
use std::{collections::VecDeque, path::PathBuf, time::Instant};

pub const OVERLAY_UNAVAILABLE: &str = "terminal native support is unavailable";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Crop {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Crop {
    /// 裁剪使用输出的逻辑坐标，矩形允许超出输出范围。
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Option<Self> {
        (width > 0 && height > 0).then_some(Self {
            x,
            y,
            width,
            height,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Transform {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    pub crop: Option<Crop>,
}

impl Transform {
    pub fn new(x: f64, y: f64, zoom: f64, crop: Option<Crop>) -> Option<Self> {
        (x.is_finite() && y.is_finite() && (0.1..=10.0).contains(&zoom)).then_some(Self {
            x,
            y,
            zoom,
            crop,
        })
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
            crop: None,
        }
    }
}

pub struct OverlaySettings {
    pub opacity: f64,
    pub hover_opacity: Option<f64>,
    pub transform: Transform,
    pub mouse_look_radius: Option<f64>,
    pub requested_gpu: String,
    pub startup_output: Option<String>,
    pub animate: bool,
    pub expression_timeout: Option<f32>,
    /// 在宿主支持的会话中允许使用全局指针作为视线输入。
    pub global_gaze: bool,
}

/// 由覆盖层的工作线程调用，返回可供循环切换的模型路径。
pub type OverlayCatalog = Box<dyn Fn() -> Result<Vec<PathBuf>, String> + Send + 'static>;

pub enum OverlayCommand {
    Load(PathBuf),
    Show,
    Hide,
    Motion {
        group: String,
        index: u32,
    },
    Expression(String),
    ToggleExpression {
        session: u64,
        file: PathBuf,
        fade_seconds: f32,
        deactivate_after: Option<f32>,
    },
    LipSync(Option<f32>),
    Look(Option<(f32, f32)>),
    Output(Option<String>),
    FocusedOutput,
    Skin,
    Opacity(f64),
    HoverOpacity(Option<f64>),
    Crop(Option<Crop>),
    Transform(Transform),
    BeginTransform {
        owner: u64,
    },
    UpdateTransform {
        owner: u64,
        transform: Transform,
    },
    EndTransform {
        owner: u64,
        apply: bool,
    },
}

#[derive(Clone, Serialize)]
pub struct OverlayStatus {
    pub active_gpu: Option<GpuDevice>,
    pub gpu_devices: Vec<GpuDevice>,
    pub requested_gpu: String,
    pub state: &'static str,
    pub model: Option<PathBuf>,
    pub session: u64,
    pub visible: bool,
    pub opacity: f64,
    pub hover_opacity: Option<f64>,
    pub mouse_look_radius: Option<f64>,
    pub crop: Option<Crop>,
    pub transform: Transform,
    #[serde(skip)]
    pub wheel_change: Option<(Instant, Transform)>,
    pub edit_owner: Option<u64>,
    pub screen_editing: bool,
    pub screen_save: Option<ScreenSave>,
    pub screen_save_error: Option<String>,
    pub output_save: Option<OutputSave>,
    pub output: Option<String>,
    pub selected_output: Option<String>,
    pub outputs: Vec<String>,
    pub error: Option<String>,
    pub pending: Vec<u64>,
    pub motions: Vec<MotionGroup>,
    pub expressions: Vec<String>,
    pub active_expression_toggles: Vec<PathBuf>,
    pub completed: VecDeque<Operation>,
}

#[derive(Clone, Serialize)]
pub struct GpuDevice {
    pub render_node: Option<PathBuf>,
    pub pci: Option<String>,
}

#[derive(Clone, Copy, Serialize)]
pub struct ScreenSave {
    pub id: u64,
    pub transform: Transform,
}

#[derive(Clone, Serialize)]
pub struct OutputSave {
    pub id: u64,
    pub output: Option<String>,
    pub transform: Transform,
}

#[derive(Clone, Serialize)]
pub struct MotionGroup {
    pub name: String,
    pub count: u32,
}

#[derive(Clone, Serialize)]
pub struct Operation {
    pub id: u64,
    pub error: Option<String>,
}

/// 一个覆盖层实例。丢弃句柄会关闭覆盖层并等待其工作线程退出。
pub trait DesktopOverlay {
    fn status(&self) -> OverlayStatus;
    /// 返回队列接收的操作 ID。执行结果随后出现在状态快照中。
    fn submit(&mut self, command: OverlayCommand) -> Result<u64, String>;
    fn cancel_disconnected_edit(&mut self, owner: u64);
    /// 在持久化屏幕编辑或输出切换后回报写入结果。
    fn finish_screen_save(&mut self, id: u64, error: Option<String>);
    fn finish_output_save(&mut self, id: u64, error: Option<String>);
}
