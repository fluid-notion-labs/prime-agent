//! Opening the 3D graph demo (six nodes), phase by phase. Headless, needs a GPU adapter.
//!
//! Recorded for diagnosis only: the numbers go to `PA_MERIDA_TIMING_DIR`, no budget is asserted.
//! The renderer phases come from the one `demo_load` line the view logs at target
//! `pa_merida::timing`; this test captures that line with a global subscriber.
#![cfg(feature = "bevy-3d")]

use crate::timing;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{AppContext, Focusable, HeadlessAppContext, px, size};
use pa_merida::demo_screen::DemoScreen;
use pa_merida::demos::DemoId;
use timing::Samples;
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<u8>>>);

impl Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log lock").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogCapture {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

fn leaked(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

#[test]
fn graph_3d_demo_load_phases_are_recorded() {
    if gpui_platform::current_headless_renderer().is_none() {
        eprintln!("SKIPPED: no GPU adapter for the headless renderer");
        return;
    }
    let capture = LogCapture::default();
    let installed = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(capture.clone())
        .try_init()
        .is_ok();
    let text_system = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let window = cx
        .open_window(size(px(640.0), px(480.0)), |window, app| {
            let screen = app.new(|cx| DemoScreen::new(None, cx));
            let focus = screen.read(app).focus_handle(app);
            window.focus(&focus, app);
            screen
        })
        .expect("open demo screen");
    cx.update_window(window.into(), |_, window, _| window.activate_window())
        .expect("activate window");
    cx.run_until_parked();

    let selected = Instant::now();
    window
        .update(&mut cx, |screen, _, cx| screen.show(DemoId::Graph3d, cx))
        .expect("select graph 3d demo");
    let select_to_built = selected.elapsed();
    let deadline = selected + Duration::from_secs(90);
    loop {
        cx.update_window(window.into(), |_, window, _| {
            window.force_a11y_active();
            window.refresh();
        })
        .expect("refresh window");
        cx.run_until_parked();
        cx.simulate_frame(window.into()).expect("draw frame");
        let tree = cx
            .update_window(window.into(), |_, window, _| window.debug_a11y_tree_json())
            .expect("read a11y tree")
            .unwrap_or_default();
        if tree.contains("graph 3d:") && tree.contains("ready;") {
            break;
        }
        assert!(Instant::now() < deadline, "3D demo not ready: {tree}");
        std::thread::yield_now();
    }
    let select_to_ready = selected.elapsed();

    let mut built = Samples::new("demo load select to built");
    built.push(select_to_built);
    built.report();
    let mut ready = Samples::new("demo load select to ready");
    ready.push(select_to_ready);
    ready.report();

    let log = String::from_utf8(capture.0.lock().expect("log lock").clone()).expect("utf8 log");
    let summary = log.lines().find(|line| line.contains("demo_load"));
    match summary {
        Some(line) => {
            println!("{line}");
            let phases = line.split("phases_ms=").nth(1).unwrap_or_default();
            for pair in phases.trim_matches('"').split_whitespace() {
                let Some((name, times)) = pair.split_once('=') else {
                    continue;
                };
                let delta_ms: f64 = times
                    .split('@')
                    .next()
                    .and_then(|ms| ms.parse().ok())
                    .unwrap_or_default();
                let mut phase = Samples::new(leaked(format!("demo load phase {name}")));
                phase.push(Duration::from_secs_f64(delta_ms / 1000.0));
                phase.report();
            }
        }
        None => println!("no demo_load line captured (global subscriber installed: {installed})"),
    }
}
