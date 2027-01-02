//! Real-GPU regression coverage for the 3D view's GPUI image lifetime.
//! Runs offscreen with no display server. Skips when no GPU adapter exists.
#![cfg(all(debug_assertions, feature = "bevy-3d"))]

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, AppContext, Focusable, HeadlessAppContext, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent,
    WindowHandle, point, px, size,
};
use pa_merida::demo_screen::DemoScreen;
use pa_merida::demos::DemoId;

fn handle(window: &WindowHandle<DemoScreen>) -> AnyWindowHandle {
    (*window).into()
}

fn paint(
    cx: &mut HeadlessAppContext,
    window: &WindowHandle<DemoScreen>,
    frame_index: usize,
) -> String {
    let handle = handle(window);
    cx.update_window(handle, |_, window, _| {
        window.force_a11y_active();
        window.refresh();
    })
    .expect("refresh 3D window");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, app| window.draw(app).clear(app))
        .expect("draw 3D frame");
    cx.capture_screenshot(handle).unwrap_or_else(|error| {
        panic!("GPU error during 3D headless frame {frame_index}: {error:#}")
    });
    cx.update_window(handle, |_, window, _| window.debug_a11y_tree_json())
        .expect("read 3D accessibility tree")
        .unwrap_or_default()
}

fn wait_until_ready(
    cx: &mut HeadlessAppContext,
    window: &WindowHandle<DemoScreen>,
    scene_label: &str,
    frame_count: &mut usize,
) {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        *frame_count += 1;
        let tree = paint(cx, window, *frame_count);
        if tree.contains(scene_label) && tree.contains("ready;") {
            return;
        }
        assert!(Instant::now() < deadline, "3D render not ready: {tree}");
        std::thread::yield_now();
    }
}

fn key(cx: &mut HeadlessAppContext, window: &WindowHandle<DemoScreen>, key: &str) {
    let keystroke = Keystroke::parse(key).expect("keystroke");
    cx.update_window(handle(window), |_, window, app| {
        window.dispatch_keystroke(keystroke, app)
    })
    .expect("dispatch key");
    cx.run_until_parked();
}

fn input(cx: &mut HeadlessAppContext, window: &WindowHandle<DemoScreen>, input: PlatformInput) {
    cx.update_window(handle(window), |_, window, app| {
        let _ = window.dispatch_event(input, app);
    })
    .expect("dispatch input");
    cx.run_until_parked();
}

fn drag(
    cx: &mut HeadlessAppContext,
    window: &WindowHandle<DemoScreen>,
    delta_x: f32,
    delta_y: f32,
) {
    let start = point(px(470.0), px(250.0));
    let end = point(start.x + px(delta_x), start.y + px(delta_y));
    input(
        cx,
        window,
        PlatformInput::MouseMove(MouseMoveEvent {
            position: start,
            modifiers: Modifiers::default(),
            pressed_button: None,
        }),
    );
    input(
        cx,
        window,
        PlatformInput::MouseDown(MouseDownEvent {
            position: start,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        }),
    );
    input(
        cx,
        window,
        PlatformInput::MouseMove(MouseMoveEvent {
            position: end,
            modifiers: Modifiers::default(),
            pressed_button: Some(MouseButton::Left),
        }),
    );
    input(
        cx,
        window,
        PlatformInput::MouseUp(MouseUpEvent {
            position: end,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count: 1,
        }),
    );
}

fn zoom(cx: &mut HeadlessAppContext, window: &WindowHandle<DemoScreen>, delta_y: f32) {
    input(
        cx,
        window,
        PlatformInput::ScrollWheel(ScrollEvent {
            position: point(px(470.0), px(250.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(delta_y))),
            ..Default::default()
        }),
    );
}

fn resize(cx: &mut HeadlessAppContext, window: &WindowHandle<DemoScreen>, width: f32, height: f32) {
    cx.update_window(handle(window), |_, window, app| {
        window.resize(size(px(width), px(height)));
        window.bounds_changed(app);
    })
    .expect("resize 3D window");
    cx.run_until_parked();
}

#[test]
fn graph_3d_survives_camera_scene_and_resize_frames() {
    if gpui_platform::current_headless_renderer().ok().flatten().is_none() {
        eprintln!("SKIPPED: no GPU adapter for the headless renderer");
        return;
    }
    let text_system = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let window = cx
        .open_window(size(px(640.0), px(480.0)), |window, app| {
            let screen = app.new(|cx| DemoScreen::new(None, cx));
            screen.update(app, |screen, cx| screen.show(DemoId::Graph3d, cx));
            let focus = screen.read(app).focus_handle(app);
            window.focus(&focus, app);
            screen
        })
        .expect("open 3D demo");
    cx.update_window(handle(&window), |_, window, _| window.activate_window())
        .expect("activate 3D window");
    cx.run_until_parked();
    let mut frame_count = 0;
    wait_until_ready(&mut cx, &window, "graph 3d:", &mut frame_count);

    for _ in 0..12 {
        key(&mut cx, &window, "ctrl-alt-r");
        wait_until_ready(&mut cx, &window, "graph 3d:", &mut frame_count);
    }
    for scene_label in [
        "molecule 3d: water",
        "molecule 3d: ammonia",
        "molecule 3d: ethanol",
        "graph 3d:",
    ] {
        key(&mut cx, &window, "m");
        wait_until_ready(&mut cx, &window, scene_label, &mut frame_count);
    }
    for (delta_x, delta_y) in [(25.0, 20.0), (-35.0, 15.0), (45.0, -25.0), (-20.0, -30.0)] {
        drag(&mut cx, &window, delta_x, delta_y);
        wait_until_ready(&mut cx, &window, "graph 3d:", &mut frame_count);
    }
    for delta_y in [100.0, -40.0, 80.0, -120.0] {
        zoom(&mut cx, &window, delta_y);
        wait_until_ready(&mut cx, &window, "graph 3d:", &mut frame_count);
    }
    for (width, height) in [
        (650.0, 480.0),
        (640.0, 500.0),
        (700.0, 460.0),
        (640.0, 480.0),
    ] {
        resize(&mut cx, &window, width, height);
        wait_until_ready(&mut cx, &window, "graph 3d:", &mut frame_count);
    }
}
