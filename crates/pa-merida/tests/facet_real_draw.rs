//! Real-draw headless facet switching: the real `MeridaApp` on gpui's
//! headless context with the real text system and the offscreen wgpu
//! renderer, so every measured frame is shaped, rasterised on the GPU and
//! read back, not just laid out. Prints frame times; skips when no GPU adapter
//! exists. Run with `--nocapture`; timings only count from `--release`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, HeadlessAppContext, Keystroke, px, size};
use pa_merida::app_state::{AppMode, AppState, MessageSink, UiUpdate};
use pa_merida::devforge::dead_seam;
use pa_merida::devforge_panel::DevforgePanel;
use pa_merida::merida_app::MeridaApp;
use pa_merida::sidebar::SidebarView;

struct QuietSink;
impl MessageSink for QuietSink {
    fn send_message(&mut self, _text: &str) {}
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

#[test]
fn facet_switches_draw_every_frame_on_the_gpu() {
    if gpui_platform::current_headless_renderer().is_none() {
        eprintln!("skipped: no GPU adapter for the headless renderer");
        return;
    }
    let text_system = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let (seam, _notices, _commands) = dead_seam();
    cx.update(|app| {
        gpui_kit::init(app);
        gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, app);
    });
    let state = cx.update(|app| app.new(|_| AppState::new("/test/daemon.sock")));
    cx.update(|app| {
        state.update(app, |state, _| {
            state.apply_update(UiUpdate::Ready, &mut || {})
        });
    });
    let window = cx
        .open_window(size(px(1280.0), px(800.0)), {
            let state = state.clone();
            move |window, cx| {
                cx.new(|cx| {
                    let devforge = cx.new(|_| DevforgePanel::new(seam.handle.clone()));
                    let sidebar = cx.new(|cx| SidebarView::from_forest(&[], cx));
                    MeridaApp::new(state, devforge, sidebar, Box::new(QuietSink), window, cx)
                })
            }
        })
        .expect("open window");
    let handle = window.into();
    cx.run_until_parked();

    let mut draw_frame = |cx: &mut HeadlessAppContext| {
        let start = Instant::now();
        cx.update_window(handle, |_, window, _| window.refresh())
            .expect("refresh");
        cx.run_until_parked();
        cx.simulate_frame(handle).expect("draw");
        cx.capture_screenshot(handle).expect("read back");
        start.elapsed()
    };
    draw_frame(&mut cx);

    let idle: Vec<Duration> = (0..60).map(|_| draw_frame(&mut cx)).collect();
    let mut switches = Vec::new();
    for _ in 0..30 {
        let keystroke = Keystroke::parse("ctrl-shift-right").expect("keystroke");
        let start = Instant::now();
        cx.update_window(handle, |_, window, app| {
            window.dispatch_keystroke(keystroke, app)
        })
        .expect("dispatch");
        cx.run_until_parked();
        cx.simulate_frame(handle).expect("draw");
        cx.capture_screenshot(handle).expect("read back");
        switches.push(start.elapsed());
    }
    let mode = cx.update(|app| state.read(app).mode());
    assert_eq!(
        mode,
        AppMode::Chat,
        "30 presses through 3 facets end where they began"
    );

    let mean = |frames: &[Duration]| millis(frames.iter().sum::<Duration>()) / frames.len() as f64;
    let max = |frames: &[Duration]| millis(*frames.iter().max().expect("frames"));
    eprintln!(
        "real-draw idle: {} frames, mean {:.2} ms, max {:.2} ms ({:.0} frames/s)",
        idle.len(),
        mean(&idle),
        max(&idle),
        1000.0 / mean(&idle),
    );
    eprintln!(
        "real-draw facet switch: {} presses, mean {:.2} ms, max {:.2} ms",
        switches.len(),
        mean(&switches),
        max(&switches),
    );
}
