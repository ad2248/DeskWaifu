use std::{
    collections::BTreeMap,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    rc::Rc,
    sync::{Arc, mpsc},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, ensure};
use ayagami::{
    core::{ArtMesh, Item, Model as Rig},
    file::ParsedModel,
    meta::Physics3,
    physics::{PhysicsEngine, PhysicsOptions},
};
use ayagami_render::{ModelRenderer, RenderColorspace, RenderOptions};
use glam::{Affine2, UVec2, Vec2};

use crate::{
    TapHit,
    animation::{Animation, ModelSettings, read_asset, resolve_asset},
    device::{self, DeviceSelector, RenderDevice},
    rgba_len,
};

const FRAME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const READBACK_TIMEOUT: Duration = Duration::from_secs(5);
type Renderer = ModelRenderer<ParsedModel, Arc<ParsedModel>>;

/// A Vulkan device and reusable offscreen buffers owned by the render thread.
pub struct Runtime {
    frame: FrameTarget,
    queue: wgpu::Queue,
    device: wgpu::Device,
    active_device: RenderDevice,
    adapter_name: String,
    _thread: PhantomData<Rc<()>>,
}

/// A loaded model with independent animation state and GPU resources.
pub struct Model<'runtime> {
    runtime: &'runtime Runtime,
    renderer: Renderer,
    animation: Animation,
    physics: Option<PhysicsEngine>,
    transform: Affine2,
    hit_areas: HitAreas,
    opacity: f32,
}

impl Runtime {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        Self::create(width, height, None)
    }

    /// Enumerate Vulkan adapter identities that may be used for rendering.
    pub fn devices() -> Result<Vec<RenderDevice>> {
        device::devices()
    }

    /// Initialize the specified adapter. An unavailable selector returns an error.
    pub fn new_on_device(width: u32, height: u32, selector: DeviceSelector<'_>) -> Result<Self> {
        Self::create(width, height, Some(selector))
    }

    fn create(width: u32, height: u32, selector: Option<DeviceSelector<'_>>) -> Result<Self> {
        let len = rgba_len(width, height).context("frame dimensions must be in 1..=8192")?;
        let (device, queue, active_device) = device::open(width, height, selector)?;
        let adapter_name = device.adapter_info().name;
        let frame = gpu_operation(&device, || {
            Ok(FrameTarget::new(&device, width, height, len))
        })?;
        Ok(Self {
            frame,
            queue,
            device,
            active_device,
            adapter_name,
            _thread: PhantomData,
        })
    }

    pub fn active_device(&self) -> Option<RenderDevice> {
        Some(self.active_device.clone())
    }

    pub fn renderer(&self) -> &str {
        &self.adapter_name
    }

    /// Load a model and assets from a trusted model package.
    pub fn load(&self, model_json: &Path) -> Result<Model<'_>> {
        gpu_operation(&self.device, || self.load_model(model_json))
            .map_err(|error| anyhow!("cannot load {}: {error:#}", model_json.display()))
    }

    fn load_model(&self, model_json: &Path) -> Result<Model<'_>> {
        let dir = model_json.parent().context("model path has no parent")?;
        let settings = ModelSettings::load(model_json)?;
        ensure!(!settings.files.textures.is_empty(), "model has no textures");
        let moc = resolve_asset(dir, Path::new(&settings.files.moc))?;
        let rig = Arc::new(
            ParsedModel::load(&mut read_asset(&moc)?.as_slice())
                .with_context(|| format!("invalid MOC3 {}", moc.display()))?,
        );
        for mesh in rig.artmeshes() {
            ensure!(
                (mesh.texture() as usize) < settings.files.textures.len(),
                "missing texture for ArtMesh {}",
                mesh.id()
            );
        }
        let transform = projection(&rig, &settings.layout, self.frame.size)?;
        let hit_areas = HitAreas::new(&rig, &settings);
        let textures = settings
            .files
            .textures
            .iter()
            .map(|file| read_asset(&resolve_asset(dir, Path::new(file))?))
            .collect::<Result<Vec<_>>>()?;
        let texture_bytes: Vec<&[u8]> = textures.iter().map(Vec::as_slice).collect();
        let physics = settings
            .files
            .physics
            .as_deref()
            .filter(|file| !file.is_empty())
            .map(|file| load_physics(dir, file, &rig))
            .transpose()?;
        let animation = Animation::new(settings, model_json, &*rig)?;
        let mut renderer = ModelRenderer::new(self.device.clone(), self.queue.clone())?;
        renderer.load_model(rig, &texture_bytes)?;
        Ok(Model {
            runtime: self,
            renderer,
            animation,
            physics,
            transform,
            hit_areas,
            opacity: 1.0,
        })
    }
}

fn projection(rig: &ParsedModel, layout: &BTreeMap<String, f32>, size: UVec2) -> Result<Affine2> {
    let canvas = rig.canvas_properties();
    let dimensions = canvas.dimensions / canvas.scale;
    ensure!(
        canvas.scale.is_finite()
            && canvas.scale > 0.0
            && dimensions.is_finite()
            && dimensions.cmpgt(Vec2::ZERO).all(),
        "invalid model canvas dimensions"
    );
    let aspect = size.x as f32 / size.y as f32;
    let fit = (2.0 / dimensions.y).min(2.0 * aspect / dimensions.x);
    let scale = Vec2::new(fit / aspect, fit);
    let offset = layout_offset(layout, dimensions)?;
    ensure!(
        scale.is_finite() && (offset * scale).is_finite(),
        "invalid model projection"
    );
    Ok(Affine2::from_scale(scale) * Affine2::from_translation(offset))
}

fn layout_offset(layout: &BTreeMap<String, f32>, canvas: Vec2) -> Result<Vec2> {
    let layout_scale = layout
        .get("height")
        .map(|height| height / canvas.y)
        .or_else(|| layout.get("width").map(|width| width / canvas.x))
        .unwrap_or(2.0 / canvas.y);
    ensure!(
        layout_scale.is_finite() && layout_scale > 0.0,
        "invalid model layout scale"
    );
    let position = |keys: [&str; 4], size: f32| {
        keys.into_iter()
            .zip([0.0, 0.0, 0.5, 1.0])
            .rev()
            .find_map(|(key, anchor)| {
                layout
                    .get(key)
                    .map(|value| value / layout_scale - size * anchor)
            })
            .unwrap_or(0.0)
    };
    Ok(Vec2::new(
        position(["x", "left", "center_x", "right"], canvas.x),
        position(["y", "top", "center_y", "bottom"], canvas.y),
    ))
}

fn load_physics(dir: &Path, file: &str, rig: &ParsedModel) -> Result<PhysicsEngine> {
    let path = resolve_asset(dir, Path::new(file))?;
    let data: Physics3 = serde_json::from_slice(&read_asset(&path)?)
        .with_context(|| format!("invalid physics file {}", path.display()))?;
    // Stabilize pendulums against the rig defaults before the first visible frame.
    let mut engine = PhysicsEngine::new(data, PhysicsOptions::compatible(None));
    engine.settle(&ayagami::pose::Pose::new(rig));
    Ok(engine)
}

/// Ayagami and wgpu can panic when rejecting an inconsistent model or a GPU operation.
fn gpu_operation<T>(device: &wgpu::Device, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = catch_unwind(AssertUnwindSafe(work));
    let errors = [
        pollster::block_on(validation.pop()),
        pollster::block_on(internal.pop()),
        pollster::block_on(oom.pop()),
    ];
    if let Some(error) = errors.into_iter().flatten().next() {
        return Err(error.into());
    }
    result.map_err(|payload| {
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("unknown error");
        anyhow!("Ayagami rendering failed: {message}")
    })?
}

struct FrameTarget {
    size: UVec2,
    len: usize,
    row_stride: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
}

impl FrameTarget {
    fn new(device: &wgpu::Device, width: u32, height: u32, len: usize) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Live2D offscreen RGBA"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FRAME_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let row_stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Live2D readback"),
            size: u64::from(row_stride) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            size: UVec2::new(width, height),
            len,
            row_stride,
            texture,
            view,
            readback,
        }
    }

    fn copy_to_buffer(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.row_stride),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
    }

    fn read(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        rgba: &mut [u8],
    ) -> Result<()> {
        let (send, receive) = mpsc::sync_channel(1);
        let slice = self.readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        let result = (|| {
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(READBACK_TIMEOUT),
                })
                .context("waiting for the Vulkan frame")?;
            receive
                .try_recv()
                .context("Vulkan readback did not complete")??;
            let mapped = slice.get_mapped_range();
            let row_len = self.size.x as usize * 4;
            for (src, dst) in mapped
                .chunks_exact(self.row_stride as usize)
                .zip(rgba.chunks_exact_mut(row_len))
            {
                dst.copy_from_slice(&src[..row_len]);
            }
            Ok(())
        })();
        self.readback.unmap();
        result
    }
}

struct HitAreas {
    declared: bool,
    meshes: Vec<(TapHit, u32)>,
}

impl HitAreas {
    fn new(rig: &ParsedModel, settings: &ModelSettings) -> Self {
        let mut meshes = Vec::new();
        for area in &settings.hit_areas {
            let hit = match area.name.as_str() {
                "Head" => TapHit::Head,
                "Body" => TapHit::Body,
                _ => continue,
            };
            if let Some(mesh) = rig
                .artmeshes()
                .into_iter()
                .find(|mesh| mesh.id() == area.id)
            {
                meshes.push((hit, mesh.uid()));
            }
        }
        Self {
            declared: !settings.hit_areas.is_empty(),
            meshes,
        }
    }

    fn hit(&self, renderer: &mut Renderer, transform: Affine2, x: f32, y: f32) -> TapHit {
        if !self.declared {
            return if y < 0.5 { TapHit::Head } else { TapHit::Body };
        }
        let point = transform
            .inverse()
            .transform_point2(Vec2::new(2.0 * x - 1.0, 1.0 - 2.0 * y));
        // The camera flips the rig's vertical axis when preparing the render pass.
        let point = Vec2::new(point.x, -point.y);
        let driver = renderer.driver();
        let mut hit = TapHit::Miss;
        for &(area, mesh) in &self.meshes {
            let Some(state) = driver.artmesh_state(mesh) else {
                continue;
            };
            let mut min = Vec2::splat(f32::INFINITY);
            let mut max = Vec2::splat(f32::NEG_INFINITY);
            for &vertex in state.vertices {
                min = min.min(vertex);
                max = max.max(vertex);
            }
            if point.cmpge(min).all() && point.cmple(max).all() {
                if area == TapHit::Head {
                    return area;
                }
                hit = area;
            }
        }
        hit
    }
}

impl Model<'_> {
    pub fn motion_groups(&self) -> Result<Vec<(String, u32)>> {
        self.animation.motion_groups()
    }

    pub fn expressions(&self) -> Result<Vec<String>> {
        self.animation.expressions()
    }

    pub fn play_motion(&mut self, group: &str, index: u32) -> Result<()> {
        self.animation.play_motion(group, index)
    }

    pub fn play_expression(&mut self, name: &str) -> Result<()> {
        self.animation.play_expression(name)
    }

    pub fn set_expression_timeout(&mut self, timeout: Option<f32>) -> Result<()> {
        self.animation.set_expression_timeout(timeout)
    }

    pub fn toggle_expression(
        &mut self,
        file: &Path,
        fade_seconds: f32,
        deactivate_after: Option<f32>,
    ) -> Result<bool> {
        self.animation
            .toggle_expression(file, fade_seconds, deactivate_after)
    }

    pub fn expression_toggle_active(&self, file: &Path) -> Result<bool> {
        self.animation.expression_toggle_active(file)
    }

    pub fn reset_expression_toggles(&mut self) {
        self.animation.reset_expression_toggles();
    }

    pub fn switch_skin(&mut self) -> Result<()> {
        self.animation.switch_skin()
    }

    pub fn set_lip_sync(&mut self, opening: Option<f32>) -> Result<()> {
        self.animation.set_lip_sync(opening)
    }

    pub fn set_look(&mut self, target: Option<(f32, f32)>) -> Result<()> {
        self.animation.set_look(target)
    }

    /// Tap in normalized top-left frame coordinates. Only fully opaque models receive a hit.
    pub fn tap(&mut self, x: f32, y: f32) -> Result<TapHit> {
        ensure!(
            (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
            "tap coordinates must be finite and in 0..=1"
        );
        let hit = if self.opacity >= 1.0 {
            self.hit_areas.hit(&mut self.renderer, self.transform, x, y)
        } else {
            TapHit::Miss
        };
        self.animation.tap(hit)?;
        Ok(hit)
    }

    /// Advance by `dt` seconds and draw a tightly packed, top-down, premultiplied RGBA8 frame.
    pub fn render(&mut self, dt: f32, rgba: &mut [u8]) -> Result<()> {
        ensure!(
            (0.0..=1.0).contains(&dt),
            "frame step must be finite and in 0..=1 seconds"
        );
        ensure!(
            rgba.len() == self.runtime.frame.len,
            "invalid RGBA buffer length"
        );
        gpu_operation(&self.runtime.device, || self.draw(dt, rgba))
    }

    fn draw(&mut self, dt: f32, rgba: &mut [u8]) -> Result<()> {
        let runtime = self.runtime;
        let frame = &runtime.frame;
        let (pose, opacity) = self.animation.advance(dt, |pose| {
            if let Some(physics) = &mut self.physics {
                physics.update(pose, dt);
            }
        });
        self.opacity = opacity;
        self.renderer.driver().set_pose(pose);
        let mut encoder = runtime
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Live2D offscreen frame"),
            });
        self.renderer.prepare(
            &mut encoder,
            &RenderOptions {
                mask_dimensions: frame.size,
                colorspace: RenderColorspace::SRgb,
                transform: self.transform,
            },
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.renderer.render(&mut pass, FRAME_FORMAT);
        }
        frame.copy_to_buffer(&mut encoder);
        let submission = runtime.queue.submit([encoder.finish()]);
        frame.read(&runtime.device, submission, rgba)?;
        if opacity < 1.0 {
            for channel in rgba {
                *channel = (f32::from(*channel) * opacity).round() as u8;
            }
        }
        Ok(())
    }
}
