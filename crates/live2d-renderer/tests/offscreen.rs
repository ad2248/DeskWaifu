#![cfg(target_os = "linux")]

use std::{
    fs,
    path::{Path, PathBuf},
};

use live2d_renderer::{DeviceSelector, Model, Runtime, TapHit, rgba_len};

// An uneven row width exercises Vulkan readback padding as well as top-down RGBA order.
const WIDTH: u32 = 131;
const HEIGHT: u32 = 137;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture/fixture.model3.json")
}

fn frame(model: &mut Model<'_>, dt: f32) -> Vec<u8> {
    let mut pixels = vec![0xaa; rgba_len(WIDTH, HEIGHT).unwrap()];
    model.render(dt, &mut pixels).unwrap();
    pixels
}

fn sample(pixels: &[u8], x: f32, y: f32) -> [u8; 4] {
    let x = (x * WIDTH as f32) as usize;
    let y = (y * HEIGHT as f32) as usize;
    let offset = (y * WIDTH as usize + x) * 4;
    pixels[offset..offset + 4].try_into().unwrap()
}

#[test]
fn renders_transparent_top_down_pixels_and_uses_deformed_hit_areas() {
    let runtime = Runtime::new(WIDTH, HEIGHT).unwrap();
    let mut model = runtime.load(&fixture()).unwrap();
    let pixels = frame(&mut model, 0.0);
    assert_eq!(sample(&pixels, 0.05, 0.05), [0, 0, 0, 0]);
    let [r, g, b, a] = sample(&pixels, 0.5, 0.3);
    assert!(r > g && r > b && a > 0, "head sample: {r}, {g}, {b}, {a}");
    let [r, g, b, a] = sample(&pixels, 0.5, 0.7);
    assert!(
        g > r && b > r && a == 192,
        "body sample: {r}, {g}, {b}, {a}"
    );
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[..3].iter().all(|c| *c <= p[3].saturating_add(1)))
    );
    assert_eq!(model.tap(0.05, 0.05).unwrap(), TapHit::Miss);
    assert_eq!(model.tap(0.8, 0.3).unwrap(), TapHit::Miss);
    model.set_look(Some((1.0, 0.0))).unwrap();
    assert!(frame(&mut model, 0.0) != pixels, "gaze must move the head");
    assert_eq!(model.tap(0.8, 0.3).unwrap(), TapHit::Head);
    assert_eq!(model.tap(0.5, 0.7).unwrap(), TapHit::Body);
}

#[test]
fn plays_motion_and_expires_expression_toggles_on_the_render_clock() {
    let runtime = Runtime::new(WIDTH, HEIGHT).unwrap();
    let mut model = runtime.load(&fixture()).unwrap();
    let initial = frame(&mut model, 0.0);
    assert_eq!(model.motion_groups().unwrap(), [("TapBody".into(), 1)]);
    assert_eq!(model.expressions().unwrap(), ["Smile", "Frown"]);

    let expression = Path::new("expressions/smile.exp3.json");
    assert!(model.toggle_expression(expression, 0.0, Some(0.1)).unwrap());
    let toggled = frame(&mut model, 0.05);
    assert!(toggled != initial, "toggle must change the pixels");
    assert_ne!(sample(&toggled, 0.5, 0.325), sample(&initial, 0.5, 0.325));
    assert_eq!(sample(&toggled, 0.5, 0.44), [0, 0, 0, 0]);
    assert!(model.expression_toggle_active(expression).unwrap());
    assert!(
        frame(&mut model, 0.1) == initial,
        "expired toggle must clear"
    );
    assert!(!model.expression_toggle_active(expression).unwrap());

    model.play_motion("TapBody", 0).unwrap();
    let first = frame(&mut model, 0.0);
    assert!(
        frame(&mut model, 0.5) != first,
        "motion must change the pixels"
    );
    assert!(model.play_motion("TapBody", 1).is_err());
}

#[test]
fn rejects_invalid_model_and_preserves_the_live_model() {
    let runtime = Runtime::new(WIDTH, HEIGHT).unwrap();
    let mut model = runtime.load(&fixture()).unwrap();
    let initial = frame(&mut model, 0.0);
    let dir = tempfile::tempdir().unwrap();
    let invalid = dir.path().join("invalid.model3.json");
    fs::write(
        &invalid,
        r#"{"Version":3,"FileReferences":{"Moc":"invalid.moc3","Textures":["invalid.png"]}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("invalid.moc3"), b"not a model").unwrap();
    let error = runtime.load(&invalid).err().unwrap().to_string();
    assert!(error.contains("invalid.moc3"), "{error}");
    assert_eq!(frame(&mut model, 0.0), initial);
    assert!(model.render(0.0, &mut [0; 4]).is_err());
    assert!(model.render(f32::NAN, &mut initial.clone()).is_err());
}

#[test]
fn reports_the_selected_vulkan_device_and_rejects_unknown_selectors() {
    let runtime = Runtime::new(WIDTH, HEIGHT).unwrap();
    let active = runtime.active_device().unwrap();
    assert!(Runtime::devices().unwrap().contains(&active));
    assert!(Runtime::new_on_device(WIDTH, HEIGHT, DeviceSelector::Pci("ffff:ff:1f.7")).is_err());
    if let Some(pci) = &active.pci {
        let selected =
            Runtime::new_on_device(WIDTH, HEIGHT, DeviceSelector::Pci(&pci.to_uppercase()))
                .unwrap();
        assert_eq!(selected.active_device().unwrap(), active);
    }
    if let Some(node) = &active.render_node {
        let selected =
            Runtime::new_on_device(WIDTH, HEIGHT, DeviceSelector::RenderNode(node)).unwrap();
        assert_eq!(selected.active_device().unwrap(), active);
    }
}
