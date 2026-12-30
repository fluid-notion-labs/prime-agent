//! Hello window for the Android M0 check. Built as a cdylib and loaded by NativeActivity.

#[cfg(target_os = "android")]
mod app {
    use gpui::{div, prelude::*, rgb, App, Application, Context, Window, WindowOptions};
    use pa_mobile::android::jni;

    struct Hello;

    impl Render for Hello {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x14161a))
                .text_color(rgb(0xe8e8e8))
                .text_size(gpui::px(48.0))
                .child("Prime Agent")
        }
    }

    #[no_mangle]
    fn android_main(app: android_activity::AndroidApp) {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("pa-mobile-hello"),
        );
        jni::install_panic_hook();
        let _platform = jni::init_platform(&app);
        let Some(shared) = jni::shared_platform() else {
            log::error!("shared_platform() returned None");
            return;
        };
        Application::with_platform(shared.into_rc()).run(|cx: &mut App| {
            cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Hello))
                .expect("open_window");
        });
    }
}
