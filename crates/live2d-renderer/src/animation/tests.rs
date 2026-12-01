use std::fs;

use ayagami::pose::Descriptor;
use tempfile::TempDir;

use super::*;

struct Fixture(TempDir);

impl Fixture {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn asset(&self, name: &str, data: &str) -> PathBuf {
        let path = self.0.path().join(name);
        fs::write(&path, data).unwrap();
        path
    }

    fn model(&self, references: &str, settings: &str) -> PathBuf {
        self.asset(
            "fixture.model3.json",
            &format!(r#"{{"Version":3,"FileReferences":{{"Moc":"fixture.moc3","Textures":["atlas.png"]{references}}}{settings}}}"#),
        )
    }

    fn motion(&self, name: &str, looping: bool, curves: &str) {
        self.asset(name, &format!(
            r#"{{"Version":3,"Meta":{{"Duration":1,"Loop":{looping},"FadeInTime":0,"FadeOutTime":0}},"Curves":[{curves}]}}"#
        ));
    }

    fn animation(&self, references: &str, settings: &str) -> Animation {
        let path = self.model(references, settings);
        Animation::with_map(ModelSettings::load(&path).unwrap(), &path, test_map()).unwrap()
    }
}

fn test_map() -> Arc<PoseMap> {
    let mut map = PoseMap::new();
    for (key, (min, max, default)) in [
        (Key::param("ParamAngleX"), (-30., 30., 0.)),
        (Key::param("ParamAngleY"), (-30., 30., 0.)),
        (Key::param("Mouth"), (0., 1., 0.)),
        (Key::param("Eye"), (0., 1., 1.)),
        (Key::part("PartA"), (0., 1., 1.)),
        (Key::part("PartB"), (0., 1., 1.)),
        (Key::part("Linked"), (0., 1., 1.)),
    ] {
        map.add(Descriptor {
            key,
            uid: 1,
            name: None,
            min,
            max,
            default,
        });
    }
    Arc::new(map)
}

fn param(pose: &Pose, key: &str) -> f32 {
    pose.get_flattened(&Key::param(key)).unwrap()
}

fn part(pose: &Pose, key: &str) -> f32 {
    pose.get_flattened(&Key::part(key)).unwrap()
}

#[test]
fn model_settings_preserve_skin_order_and_restrict_asset_paths() {
    let fixture = Fixture::new();
    let path = fixture.model(
        r#", "Physics":"physics.json", "Motions":{"B":[],"A":[]}"#,
        r#", "Layout":{"x":0.5}, "HitAreas":[{"Id":"HeadMesh","Name":"Head"}]"#,
    );
    let settings = ModelSettings::load(&path).unwrap();
    assert_eq!(settings.files.moc, "fixture.moc3");
    assert_eq!(settings.files.textures, ["atlas.png"]);
    assert_eq!(settings.files.physics.as_deref(), Some("physics.json"));
    assert_eq!(settings.layout["x"], 0.5);
    assert_eq!(
        (&*settings.hit_areas[0].id, &*settings.hit_areas[0].name),
        ("HeadMesh", "Head")
    );
    let animation = Animation::with_map(settings, &path, test_map()).unwrap();
    assert_eq!(
        animation.motion_groups().unwrap(),
        [("B".into(), 0), ("A".into(), 0)]
    );
    assert_eq!(
        resolve_asset(fixture.0.path(), Path::new("./a/./b")).unwrap(),
        fixture.0.path().join("a/b")
    );
    for path in ["", ".", "a/../b", "/a", "a\0b"] {
        assert!(resolve_asset(fixture.0.path(), Path::new(path)).is_err());
    }
    let invalid = fixture.asset("empty.json", "");
    assert!(format!("{:#}", read_asset(&invalid).unwrap_err()).contains("asset size"));
}

#[test]
fn motion_blends_params_part_and_model_opacity_and_wraps() {
    let fixture = Fixture::new();
    fixture.motion(
        "loop.json",
        true,
        r#"
        {"Target":"Parameter","Id":"ParamAngleX","FadeInTime":0.5,"Segments":[0,0,0,1,20]},
        {"Target":"Parameter","Id":"Unknown","Segments":[0,10]},
        {"Target":"PartOpacity","Id":"PartA","Segments":[0,1,0,1,0]},
        {"Target":"Model","Id":"Opacity","Segments":[0,1,0,1,0]}
    "#,
    );
    let mut animation = fixture.animation(r#", "Motions":{"Loop":[{"File":"loop.json"}]}"#, "");
    animation.play_motion("Loop", 0).unwrap();
    assert_eq!(animation.advance(0., |_| {}).1, 1.0);
    let (pose, opacity) = animation.advance(0.25, |_| {});
    assert_eq!(param(pose, "ParamAngleX"), 2.5);
    assert_eq!(part(pose, "PartA"), 0.75);
    assert_eq!(opacity, 0.75);
    assert_eq!(param(animation.advance(0., |_| {}).0, "ParamAngleX"), 2.5);
    animation.advance(1., |_| {});
    let (pose, opacity) = animation.advance(0., |_| {});
    assert_eq!(param(pose, "ParamAngleX"), 5.);
    assert_eq!(part(pose, "PartA"), 0.75);
    assert_eq!(opacity, 0.75);
}

#[test]
fn skin_resets_previous_channels_and_tap_respects_motion_priority() {
    let fixture = Fixture::new();
    fixture.motion(
        "skin-a.json",
        false,
        r#"{"Target":"Parameter","Id":"ParamAngleX","Segments":[0,8]}"#,
    );
    fixture.motion(
        "skin-z.json",
        false,
        r#"{"Target":"Parameter","Id":"ParamAngleY","Segments":[0,6]}"#,
    );
    fixture.motion(
        "tap.json",
        false,
        r#"{"Target":"Parameter","Id":"ParamAngleX","Segments":[0,2]}"#,
    );
    let mut animation = fixture.animation(r#", "Motions":{"TapBody":[{"File":"tap.json"}],"Z":[{"File":"skin-z.json"}],"A":[{"File":"skin-a.json"}]}"#, "");
    animation.switch_skin().unwrap();
    animation.tap(TapHit::Body).unwrap();
    let (pose, _) = animation.advance(0., |_| {});
    assert_eq!(param(pose, "ParamAngleY"), 6.);
    assert_eq!(param(pose, "ParamAngleX"), 0.);
    animation.switch_skin().unwrap();
    let (pose, _) = animation.advance(0., |_| {});
    assert_eq!(param(pose, "ParamAngleY"), 0.);
    assert_eq!(param(pose, "ParamAngleX"), 8.);
    animation.advance(1., |_| {});
    animation.tap(TapHit::Body).unwrap();
    assert_eq!(param(animation.advance(0., |_| {}).0, "ParamAngleX"), 2.);
    animation.switch_skin().unwrap();
    assert_eq!(animation.skin_index, 0);
}

#[test]
fn expressions_gaze_physics_toggles_and_lip_compose_in_order() {
    let fixture = Fixture::new();
    fixture.asset(
        "ordinary.json",
        r#"{"FadeInTime":0,"FadeOutTime":0,"Parameters":[
        {"Id":"ParamAngleX","Value":2},{"Id":"ParamAngleX","Value":3,"Blend":"Multiply"},
        {"Id":"Mouth","Value":0.8,"Blend":"Overwrite"},{"Id":"Missing","Value":3}]}"#,
    );
    fixture.asset("toggle.json", r#"{"Parameters":[{"Id":"ParamAngleX","Value":8},{"Id":"Mouth","Value":1,"Blend":"Overwrite"}]}"#);
    let mut animation = fixture.animation(
        r#", "Expressions":[{"Name":"face","File":"ordinary.json"}]"#,
        r#", "Groups":[{"Target":"Parameter","Name":"LipSync","Ids":["Mouth","Missing"]}]"#,
    );
    assert_eq!(animation.expressions().unwrap(), ["face"]);
    animation.set_expression_timeout(Some(0.125)).unwrap();
    animation.tap(TapHit::Head).unwrap();
    animation.set_look(Some((0.1, 0.))).unwrap();
    animation.set_lip_sync(Some(0.)).unwrap();
    let path = Path::new("toggle.json");
    assert!(
        animation
            .toggle_expression(path, 0.25, Some(0.375))
            .unwrap()
    );
    let (pose, _) = animation.advance(0.125, |pose| {
        assert_eq!(param(pose, "ParamAngleX"), 9.);
        assert_eq!(param(pose, "Mouth"), 0.8);
        pose.set(&Key::param("ParamAngleX"), 10.);
        pose.set(&Key::param("Mouth"), 0.4);
    });
    assert_eq!(param(pose, "ParamAngleX"), 14.);
    assert_eq!(param(pose, "Mouth"), 0.);
    animation.set_lip_sync(None).unwrap();
    animation.tap(TapHit::Miss).unwrap();
    let (pose, _) = animation.advance(0.375, |_| {});
    assert_eq!(param(pose, "ParamAngleX"), 4.);
    assert_eq!(param(pose, "Mouth"), 0.5);
    assert!(
        !animation
            .expression_toggle_active(Path::new("./toggle.json"))
            .unwrap()
    );
    assert!(animation.toggle_expression(path, 0., None).unwrap());
    assert_eq!(param(animation.advance(0., |_| {}).0, "ParamAngleX"), 8.);
    animation.reset_expression_toggles();
    assert_eq!(param(animation.advance(0., |_| {}).0, "ParamAngleX"), 0.);
}

#[test]
fn pose_selects_and_links_parts_after_physics_and_blink_only_runs_without_motion() {
    let fixture = Fixture::new();
    fixture.asset("pose.json", r#"{"FadeInTime":0.5,"Groups":[[{"Id":"Unknown"},{"Id":"PartA","Link":["Linked","Missing"]},{"Id":"PartB"}]]}"#);
    fixture.motion(
        "idle.json",
        true,
        r#"{"Target":"Model","Id":"EyeBlink","Segments":[0,0.75]}"#,
    );
    let mut animation = fixture.animation(
        r#", "Pose":"pose.json","Motions":{"Idle":[{"File":"idle.json"}]}"#,
        r#", "Groups":[{"Target":"Parameter","Name":"EyeBlink","Ids":["Eye"]}]"#,
    );
    animation.blink.as_mut().unwrap().until = 0.125;
    let (pose, _) = animation.advance(0., |_| {});
    assert_eq!(part(pose, "PartA"), 1.);
    assert_eq!(part(pose, "PartB"), 0.);
    assert_eq!(part(pose, "Linked"), 1.);
    let (pose, _) = animation.advance(0.25, |pose| {
        pose.set(&Key::param("PartA"), 0.);
        pose.set(&Key::param("PartB"), 1.);
    });
    assert_eq!(part(pose, "PartB"), 0.5);
    assert_eq!(part(pose, "Linked"), part(pose, "PartA"));
    assert_eq!(param(pose, "Eye"), 0.);
    animation.play_motion("Idle", 0).unwrap();
    let (pose, _) = animation.advance(0.25, |pose| {
        pose.set(&Key::param("PartA"), 0.);
        pose.set(&Key::param("PartB"), 1.);
    });
    assert_eq!(part(pose, "PartB"), 1.);
    assert_eq!(part(pose, "PartA"), 0.);
    assert_eq!(part(pose, "Linked"), 0.);
    assert_eq!(param(pose, "Eye"), 0.75);
}

#[test]
fn malformed_clip_does_not_replace_a_running_motion() {
    let fixture = Fixture::new();
    fixture.motion(
        "valid.json",
        true,
        r#"{"Target":"Parameter","Id":"ParamAngleX","Segments":[0,6]}"#,
    );
    fixture.motion(
        "invalid.json",
        true,
        r#"{"Target":"Parameter","Id":"Unknown","Segments":[0,0,1,0,0]}"#,
    );
    fixture.asset(
        "inapplicable.json",
        r#"{"Parameters":[{"Id":"Unknown","Value":1}]}"#,
    );
    let mut animation = fixture.animation(
        r#", "Motions":{"Idle":[{"File":"valid.json"},{"File":"invalid.json"}]}"#,
        "",
    );
    animation.play_motion("Idle", 0).unwrap();
    let error = animation.play_motion("Idle", 1).unwrap_err();
    assert!(format!("{error:#}").contains("truncated segment"));
    let error = animation
        .toggle_expression(Path::new("inapplicable.json"), 0., None)
        .unwrap_err();
    assert!(format!("{error:#}").contains("no applicable parameters"));
    assert_eq!(param(animation.advance(0.5, |_| {}).0, "ParamAngleX"), 6.);
}
