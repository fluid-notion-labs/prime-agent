//! Startup (open to first drawn frame) and model-chooser open, headless.
//!
//! Recorded for diagnosis only: the numbers go to `PA_MERIDA_TIMING_DIR`, no
//! budget is asserted.

use crate::timing;

use std::time::Instant;

use gpui::TestAppContext;
use pa_merida::app_state::MessageSink;
use timing::{open_headless, timed_keystroke, Samples};

struct QuietSink;
impl MessageSink for QuietSink {
    fn send_message(&mut self, _text: &str) {}
}

#[gpui::test]
fn first_frame_is_recorded(cx: &mut TestAppContext) {
    let start = Instant::now();
    let (_app, _cx) = open_headless(cx, Box::new(QuietSink));
    let mut samples = Samples::new("startup first frame");
    samples.push(start.elapsed());
    samples.report();
}

#[gpui::test]
fn model_chooser_open_is_recorded(cx: &mut TestAppContext) {
    let (app, cx) = open_headless(cx, Box::new(QuietSink));
    let mut samples = Samples::new("model chooser open");
    for _ in 0..6 {
        samples.push(timed_keystroke(cx, &app, "alt-m"));
        samples.push(timed_keystroke(cx, &app, "escape"));
    }
    samples.report();
}
