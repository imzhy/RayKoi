use gpui_kit::component::{
    button::{Button, ButtonVariants},
    label::Label,
};
use gpui_kit::*;

struct Diagnostics;

impl log::Log for Diagnostics {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Error
            || metadata.target().starts_with("gpui_renderer_")
            || metadata.target().starts_with("gpui_platform_")
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("{} {}: {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

struct Probe {
    clicked: bool,
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (color, status) = if self.clicked {
            (0x09735a, "已收到点击 · Click received")
        } else {
            (0x2442a0, "界面测试 · Display check")
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .bg(rgb(0xf2f5fb))
            .text_color(rgb(0x1e293b))
            .child(Label::new("GPUI Kit  /  1.1.0"))
            .child(
                Button::new("probe-click")
                    .primary()
                    .label("测试点击 · Test click")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clicked = !this.clicked;
                        println!("PROBE_CLICKED={}", this.clicked);
                        cx.notify();
                    })),
            )
            .child(div().text_color(rgb(color)).child(status))
    }
}

fn main() {
    log::set_logger(&Diagnostics).expect("install probe logger");
    log::set_max_level(log::LevelFilter::Info);
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(540.), px(320.)),
                cx,
            ))),
            ..Default::default()
        };
        let window = open_window(options, cx, |_, cx| cx.new(|_| Probe { clicked: false }));
        cx.spawn(async move |_| {
            if let Err(error) = window.await {
                eprintln!("PROBE_OPEN_ERROR: {error:#}");
                std::process::exit(1);
            }
            println!("PROBE_OPENED");
        })
        .detach();
    });
}
