use super::*;
use std::{collections::VecDeque, time::Instant};

#[test]
fn adapter_preserves_snapshot_json_and_wheel_save() {
    let crop = WaylandCrop::new(-10, 20, 50, 80).unwrap();
    let transform = WaylandTransform::new(35.0, -7.0, 1.5, Some(crop)).unwrap();
    let changed = Instant::now();
    let status = Status {
        active_gpu: None,
        gpu_devices: Vec::new(),
        requested_gpu: "auto".into(),
        state: "ready",
        model: Some("test.model3.json".into()),
        session: 4,
        visible: true,
        opacity: 0.9,
        hover_opacity: Some(0.5),
        mouse_look_radius: Some(0.3),
        crop: Some(crop),
        transform,
        wheel_change: Some((changed, transform)),
        edit_owner: None,
        screen_editing: false,
        screen_save: Some(layer_shell_probe::ScreenSave { id: 7, transform }),
        screen_save_error: None,
        output_save: Some(layer_shell_probe::OutputSave {
            id: 10,
            output: Some("HDMI-A-1".into()),
            transform,
        }),
        output: Some("DP-1".into()),
        selected_output: None,
        outputs: vec!["DP-1".into(), "HDMI-A-1".into()],
        error: None,
        pending: vec![1],
        motions: vec![layer_shell_probe::MotionGroup {
            name: "Idle".into(),
            count: 1,
        }],
        expressions: vec!["smile".into()],
        active_expression_toggles: vec!["smile.exp3.json".into()],
        completed: VecDeque::new(),
    };

    let json = serde_json::to_value(&status).unwrap();
    let status = overlay_status(status);
    assert_eq!(serde_json::to_value(&status).unwrap(), json);
    assert_eq!(status.wheel_change, Some((changed, status.transform)));
    assert_eq!(to_wayland_transform(status.transform), Ok(transform));
}
