//! A UIDragDetector reports the pointer in its ScreenGui's space, measured in Studio 0.748 (a playing client with Roblox's
//! top bar of 58, presses sent with UserInputService:CreateVirtualInput). A button at offset (300, 200) pressed at its centre
//! and dragged by (30, 20):
//!
//! | ScreenGui              | pressed at (screen) | DragStart | DragEnd  | InputObject.Position | AbsolutePosition |
//! |------------------------|---------------------|-----------|----------|----------------------|------------------|
//! | IgnoreGuiInset = false | 360, 318            | 360, 260  | 390, 280 | 360, 260             | 300, 200         |
//! | IgnoreGuiInset = true  | 360, 202            | 360, 202  | 390, 222 | 360, 144             | 300, 142         |
//!
//! (An integration test, so it builds where the library's unit tests' GLSL check does not: macOS. The same check is a unit
//! test in src/engine/input/tests.rs.)
use r_interface::engine::cli::{parse, run_once};

/// The printed lines of the drag scene with `extra` arguments
fn run(extra: &[&str]) -> Vec<String> {
    let repo = r_interface::engine::default_repo();
    let mut list: Vec<String> = vec![
        "--repo".into(), repo.to_string_lossy().into_owned(),
        "--roots".into(), repo.join("tools/tests/oracle-root").to_string_lossy().into_owned(),
        "--fixture".into(), repo.join("native/tests/fixtures/drag-detector-space.luau").to_string_lossy().into_owned(),
        "--no-snapshots".into(), "--mode".into(), "play".into(), "--topbar-inset".into(), "58".into(), "--time".into(), "1".into(),
        "--actions".into(),
        r#"[{"t":0.2,"type":"drag","from":{"x":360,"y":318},"to":{"x":390,"y":338},"steps":1,"duration":0.05},
            {"t":0.7,"type":"drag","from":{"x":360,"y":202},"to":{"x":390,"y":222},"steps":1,"duration":0.05}]"#.into(),
    ];
    list.extend(extra.iter().map(|arg| arg.to_string()));
    let output = run_once(&parse(&list).unwrap()).unwrap();
    output.scene["diagnostics"]["output"]
        .as_array()
        .map(|lines| lines.iter().filter_map(|line| line["message"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

const MEASURED: [&str; 8] = [
    "keeping DragStart 360,260",
    "keeping InputBegan 360,260",
    "keeping DragEnd 390,280",
    "keeping AbsolutePosition 300,200",
    "ignoring DragStart 360,202",
    "ignoring InputBegan 360,144",
    "ignoring DragEnd 390,222",
    "ignoring AbsolutePosition 300,142",
];

#[test]
fn a_mouse_drag_reads_its_screen_guis_space() {
    assert_eq!(run(&[]), MEASURED);
}

#[test]
fn a_finger_drag_reads_its_screen_guis_space() {
    assert_eq!(run(&["--device", "touch"]), MEASURED);
}
