//! 托管 Wayland 模型覆盖层及合成器集成。

use deskwaifu_sdk::desktop::{
    Crop, DesktopOverlay, GpuDevice, MotionGroup, Operation, OutputSave, OverlayCatalog,
    OverlayCommand, OverlaySettings, OverlayStatus, ScreenSave, Transform,
};
use layer_shell_probe::{
    Command, Crop as WaylandCrop, DragOutput, GlobalGaze, Status, Transform as WaylandTransform,
    Worker, WorkerSettings,
};

mod compositor;
#[cfg(feature = "terminal-kwin-cursor")]
mod kwin_cursor;

pub(crate) fn open_overlay(
    settings: OverlaySettings,
    catalog: OverlayCatalog,
) -> Result<Box<dyn DesktopOverlay>, String> {
    let worker = Worker::start(
        WorkerSettings {
            opacity: settings.opacity,
            hover_opacity: settings.hover_opacity,
            transform: to_wayland_transform(settings.transform)?,
            mouse_look_radius: settings.mouse_look_radius,
            requested_gpu: settings.requested_gpu,
            animate: settings.animate,
            expression_timeout: settings.expression_timeout,
            startup_output: settings.startup_output,
        },
        catalog,
        (
            || compositor::focused_output().map_err(|error| error.to_string()),
            drag_output,
            global_gaze(settings.global_gaze),
        ),
    )?;
    Ok(Box::new(Overlay(worker)))
}

fn drag_output() -> Result<Option<DragOutput>, String> {
    match compositor::hyprland_pointer() {
        Ok(sample) => Ok(Some(DragOutput {
            connector: sample.output,
            pointer: (f64::from(sample.position.0), f64::from(sample.position.1)),
            origin: (
                f64::from(sample.output_origin.0),
                f64::from(sample.output_origin.1),
            ),
        })),
        Err(compositor::FocusedOutputError::Unsupported) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn global_gaze(_enabled: bool) -> Option<GlobalGaze> {
    #[cfg(feature = "terminal-kwin-cursor")]
    if _enabled
        && std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
            desktop
                .split(':')
                .any(|name| name.eq_ignore_ascii_case("KDE"))
        })
    {
        let mut provider = None;
        return Some(Box::new(move |connector, (width, height)| {
            let cursor = provider.get_or_insert_with(|| kwin_cursor::KWinCursor::start().ok());
            let cursor = cursor.as_ref()?;
            cursor.set_output(connector);
            cursor.local_position(width, height)
        }));
    }
    None
}

fn to_wayland_crop(crop: Crop) -> Result<WaylandCrop, String> {
    WaylandCrop::new(crop.x, crop.y, crop.width, crop.height)
        .ok_or_else(|| "invalid_arguments".into())
}

fn to_wayland_transform(transform: Transform) -> Result<WaylandTransform, String> {
    let crop = transform.crop.map(to_wayland_crop).transpose()?;
    WaylandTransform::new(transform.x, transform.y, transform.zoom, crop)
        .ok_or_else(|| "invalid_arguments".into())
}

fn from_wayland_crop(crop: WaylandCrop) -> Crop {
    let (x, y, width, height) = crop.parts();
    Crop {
        x,
        y,
        width,
        height,
    }
}

fn from_wayland_transform(transform: WaylandTransform) -> Transform {
    let (x, y, zoom, crop) = transform.parts();
    Transform {
        x,
        y,
        zoom,
        crop: crop.map(from_wayland_crop),
    }
}

fn to_wayland_command(command: OverlayCommand) -> Result<Command, String> {
    Ok(match command {
        OverlayCommand::Load(path) => Command::Load(path),
        OverlayCommand::Show => Command::Show,
        OverlayCommand::Hide => Command::Hide,
        OverlayCommand::Motion { group, index } => Command::Motion { group, index },
        OverlayCommand::Expression(name) => Command::Expression(name),
        OverlayCommand::ToggleExpression {
            session,
            file,
            fade_seconds,
            deactivate_after,
        } => Command::ToggleExpression {
            session,
            file,
            fade_seconds,
            deactivate_after,
        },
        OverlayCommand::LipSync(opening) => Command::LipSync(opening),
        OverlayCommand::Look(target) => Command::Look(target),
        OverlayCommand::Output(output) => Command::Output(output),
        OverlayCommand::FocusedOutput => Command::FocusedOutput,
        OverlayCommand::Skin => Command::Skin,
        OverlayCommand::Opacity(opacity) => Command::Opacity(opacity),
        OverlayCommand::HoverOpacity(opacity) => Command::HoverOpacity(opacity),
        OverlayCommand::Crop(crop) => Command::Crop(crop.map(to_wayland_crop).transpose()?),
        OverlayCommand::Transform(transform) => {
            Command::Transform(to_wayland_transform(transform)?)
        }
        OverlayCommand::BeginTransform { owner } => Command::BeginTransform { owner },
        OverlayCommand::UpdateTransform { owner, transform } => Command::UpdateTransform {
            owner,
            transform: to_wayland_transform(transform)?,
        },
        OverlayCommand::EndTransform { owner, apply } => Command::EndTransform { owner, apply },
    })
}

fn overlay_status(status: Status) -> OverlayStatus {
    OverlayStatus {
        active_gpu: status.active_gpu.map(|gpu| GpuDevice {
            render_node: gpu.render_node,
            pci: gpu.pci,
        }),
        gpu_devices: status
            .gpu_devices
            .into_iter()
            .map(|gpu| GpuDevice {
                render_node: gpu.render_node,
                pci: gpu.pci,
            })
            .collect(),
        requested_gpu: status.requested_gpu,
        state: status.state,
        model: status.model,
        session: status.session,
        visible: status.visible,
        opacity: status.opacity,
        hover_opacity: status.hover_opacity,
        mouse_look_radius: status.mouse_look_radius,
        crop: status.crop.map(from_wayland_crop),
        transform: from_wayland_transform(status.transform),
        wheel_change: status
            .wheel_change
            .map(|(changed, transform)| (changed, from_wayland_transform(transform))),
        edit_owner: status.edit_owner,
        screen_editing: status.screen_editing,
        screen_save: status.screen_save.map(|save| ScreenSave {
            id: save.id,
            transform: from_wayland_transform(save.transform),
        }),
        screen_save_error: status.screen_save_error,
        output_save: status.output_save.map(|save| OutputSave {
            id: save.id,
            output: save.output,
            transform: from_wayland_transform(save.transform),
        }),
        output: status.output,
        selected_output: status.selected_output,
        outputs: status.outputs,
        error: status.error,
        pending: status.pending,
        motions: status
            .motions
            .into_iter()
            .map(|motion| MotionGroup {
                name: motion.name,
                count: motion.count,
            })
            .collect(),
        expressions: status.expressions,
        active_expression_toggles: status.active_expression_toggles,
        completed: status
            .completed
            .into_iter()
            .map(|operation| Operation {
                id: operation.id,
                error: operation.error,
            })
            .collect(),
    }
}

struct Overlay(Worker);

impl DesktopOverlay for Overlay {
    fn status(&self) -> OverlayStatus {
        overlay_status(self.0.status())
    }

    fn submit(&mut self, command: OverlayCommand) -> Result<u64, String> {
        self.0.submit(to_wayland_command(command)?)
    }

    fn cancel_disconnected_edit(&mut self, owner: u64) {
        self.0.cancel_disconnected_edit(owner);
    }

    fn finish_screen_save(&mut self, id: u64, error: Option<String>) {
        self.0.finish_screen_save(id, error);
    }

    fn finish_output_save(&mut self, id: u64, error: Option<String>) {
        self.0.finish_output_save(id, error);
    }
}

#[cfg(test)]
mod tests;
