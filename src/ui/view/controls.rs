use super::*;

// Each role owns both of its colors so an accent or a hover state never
// accidentally inherits the light palette on a dark background.
#[derive(Clone, Copy)]
pub(super) struct Tone(u32, u32);

pub(super) const SURFACE: Tone = Tone(0xffffff, 0x1e2025);
pub(super) const SHELL_TOP: Tone = Tone(0xeff2f9, 0x191c23);
pub(super) const SHELL_LEFT: Tone = Tone(0xe4f7f6, 0x152324);
pub(super) const SHELL_RIGHT: Tone = Tone(0xfcf6df, 0x252321);
pub(super) const SUBTLE: Tone = Tone(0xf6f7f9, 0x191b20);
pub(super) const LINE: Tone = Tone(0xe1e4e9, 0x33363e);
pub(super) const RULE: Tone = Tone(0xedf0f3, 0x2c2f36);
pub(super) const EDGE: Tone = Tone(0xd4d8df, 0x464a55);
pub(super) const HOVER: Tone = Tone(0xebeef2, 0x30333c);
pub(super) const SELECTED: Tone = Tone(0xe3ebfa, 0x293d5b);
pub(super) const ROW_SELECTED: Tone = Tone(0xeff4fd, 0x23324a);
pub(super) const INK: Tone = Tone(0x1e222b, 0xe9ebef);
pub(super) const MUTED: Tone = Tone(0x626b79, 0xa8afbc);
pub(super) const FAINT: Tone = Tone(0x9199a6, 0x858f9f);
pub(super) const ACCENT: Tone = Tone(0x2859af, 0x95baff);
pub(super) const POSITIVE: Tone = Tone(0x117953, 0x62d5a7);
pub(super) const DANGER: Tone = Tone(0xbb372f, 0xff9388);
pub(super) const WARNING_BG: Tone = Tone(0xffefec, 0x472c30);
pub(super) const WHITE: Tone = Tone(0xffffff, 0xffffff);
const PRIMARY: Tone = Tone(0x2e60ba, 0x3c68be);
const PRIMARY_HOVER: Tone = Tone(0x254f9b, 0x4877d1);
const TRACK: Tone = Tone(0xb1b8c2, 0x555d6a);
const NAV_OVERLAY: Tone = Tone(0x000000, 0xffffff);
const NAV_INDICATOR: Tone = Tone(0x0067c0, 0x4cc2ff);

thread_local! {
    pub(super) static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub(super) fn rgb(tone: Tone) -> Rgba {
    gpui_kit::rgb(if DARK.get() { tone.1 } else { tone.0 })
}
pub(super) fn row() -> Div {
    div().flex().items_center()
}
pub(super) fn column() -> Div {
    div().flex().flex_col()
}
pub(super) fn text(content: impl Into<SharedString>, size: f32, color: Tone) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * 1.45).ceil()))
        .text_color(rgb(color))
        .child(content.into())
}
pub(super) fn bold(content: impl Into<SharedString>, size: f32, color: Tone) -> Div {
    text(content, size, color).font_weight(FontWeight::SEMIBOLD)
}
pub(super) fn mono(content: impl Into<SharedString>, size: f32, color: Tone) -> Div {
    text(content, size, color).font_family(if cfg!(windows) {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    })
}
pub(super) fn glyph(name: IconName, size: f32, color: Tone) -> Icon {
    Icon::new(name).size(px(size)).text_color(rgb(color))
}
pub(super) fn separator() -> Div {
    div().flex_none().h(px(15.)).w(px(1.)).bg(rgb(LINE))
}

pub(super) fn navigation_row(
    id: impl Into<ElementId>,
    label: &'static str,
    selected: bool,
) -> Stateful<Div> {
    let overlay = rgb(NAV_OVERLAY);
    let item = row()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(selected)
        .w_full()
        .flex_none()
        .h(px(36.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(overlay.opacity(if selected { 0.078 } else { 0.035 })))
        .active(|s| s.bg(overlay.opacity(0.09)));
    if !selected {
        return item;
    }

    // Tint the existing backdrop and keep the accent confined to the marker.
    let indicator = div()
        .absolute()
        .left(px(0.))
        .w(px(3.))
        .rounded_full()
        .bg(rgb(NAV_INDICATOR))
        .with_animation(
            "nav-indicator",
            Animation::new(Duration::from_millis(150)).with_easing(ease_in_out),
            |bar, progress| {
                let height = 8. + 8. * progress;
                bar.top(px((36. - height) / 2.)).h(px(height))
            },
        );
    item.bg(overlay.opacity(0.058)).child(indicator)
}

pub(super) fn button_base(primary: bool) -> Div {
    row()
        .flex_none()
        .h(px(30.))
        .px(px(10.))
        .gap(px(6.))
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(if primary { PRIMARY } else { EDGE }))
        .bg(rgb(if primary { PRIMARY } else { SURFACE }))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(if primary { PRIMARY_HOVER } else { HOVER })))
}
pub(super) fn button(label: impl Into<SharedString>, primary: bool) -> Div {
    button_base(primary).child(text(label, 13., if primary { WHITE } else { INK }))
}
pub(super) fn quiet() -> Div {
    quiet_with_hover(HOVER)
}
pub(super) fn quiet_with_hover(color: Tone) -> Div {
    row()
        .flex_none()
        .justify_center()
        .h(px(28.))
        .gap(px(5.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(color)))
}
pub(super) fn switch(on: bool) -> Div {
    let bar = row()
        .flex_none()
        .rounded_full()
        .px(px(2.))
        .w(px(30.))
        .h(px(17.))
        .bg(rgb(if on { PRIMARY } else { TRACK }));
    (if on { bar.justify_end() } else { bar })
        .child(div().size(px(13.)).rounded_full().bg(rgb(WHITE)))
}

pub(super) fn page_controls(
    page: usize,
    last: usize,
    cx: &mut Context<Dashboard>,
    change: impl Fn(&mut Dashboard, usize) + Copy + 'static,
) -> Div {
    if last == 0 {
        return div();
    }
    let mut pager = row().flex_none().gap(px(6.));
    for (id, icon, to, hint) in [
        (
            "prev",
            IconName::ChevronLeft,
            page.saturating_sub(1),
            tr("上一页", "Previous page", "前のページ", "이전 페이지"),
        ),
        (
            "next",
            IconName::ChevronRight,
            (page + 1).min(last),
            tr("下一页", "Next page", "次のページ", "다음 페이지"),
        ),
    ] {
        let control = quiet().w(px(28.)).child(glyph(icon, 16., INK));
        pager = if page == to {
            pager.child(control.opacity(0.35).cursor_default())
        } else {
            pager.child(
                control
                    .id(id)
                    .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        change(v, to);
                        cx.notify();
                    })),
            )
        };
        if id == "prev" {
            pager = pager.child(mono(format!("{} / {}", page + 1, last + 1), 12., MUTED));
        }
    }
    pager
}
