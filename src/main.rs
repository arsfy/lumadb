use gpui::{
    App, Bounds, Context, FontWeight, QuitMode, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

const APP_NAME: &str = "LumaDB";

struct LumaDb;

impl Render for LumaDb {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(rgb(0x11151c))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children([16., 32., 24.].map(|height| {
                        div()
                            .w(px(6.))
                            .h(px(height))
                            .rounded_full()
                            .bg(rgb(0x64dfc4))
                    })),
            )
            .text_3xl()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xf1f5f9))
            .child(APP_NAME)
    }
}

fn main() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
            cx.open_window(
                WindowOptions {
                    titlebar: Some(TitlebarOptions {
                        title: Some(APP_NAME.into()),
                        ..Default::default()
                    }),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| LumaDb),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
