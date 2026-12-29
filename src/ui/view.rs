use super::*;
mod pages;
thread_local! {static DARK:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};}
fn rgb(value: u32) -> Rgba {
    gpui_kit::rgb(if DARK.get() {
        match value {
            INK => 0xe4edf5,
            MUTED => 0xadc1d1,
            TEAL => 0x46c7ac,
            0xf4f7f9 => 0x111d28,
            0xffffff => 0x1c2b39,
            0xdfe6ec | 0xe8eef1 | 0xd1dce1 => 0x354859,
            0xe5eef0 | 0xf0f4f7 => 0x263b4e,
            0xeffaf7 | 0xd6f4ea | 0xd4f0e8 | 0xe4f6f1 | 0xf8fffd => 0x183f42,
            0xb3362c | 0xb63628 => 0xff958c,
            0xfce8e7 => 0x49323e,
            _ => value,
        }
    } else {
        value
    })
}
fn bytes(n: u64) -> String {
    let mut size = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if size < 1024. || unit == "TiB" {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.;
    }
    unreachable!()
}
use crate::engine;
use gpui_kit::component::{Icon, IconName};
const INK: u32 = 0x182a3c;
const MUTED: u32 = 0x566b7d;
const TEAL: u32 = 0x007967;

fn row() -> Div {
    div().flex().items_center()
}
fn column() -> Div {
    div().flex().flex_col()
}
fn text(content: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .text_color(if color == 0xffffff {
            gpui_kit::rgb(color)
        } else {
            rgb(color)
        })
        .child(content.into())
}
fn bold(content: impl Into<SharedString>, size: f32, color: u32) -> Div {
    text(content, size, color).font_weight(FontWeight::SEMIBOLD)
}
fn panel() -> Div {
    column()
        .w_full()
        .rounded(px(14.))
        .bg(rgb(0xffffff))
        .border_1()
        .border_color(rgb(0xdfe6ec))
}
fn glyph(name: IconName, size: f32, color: u32) -> Icon {
    Icon::new(name)
        .size(px(size))
        .text_color(if color == 0xffffff {
            gpui_kit::rgb(color)
        } else {
            rgb(color)
        })
}

fn pill(label: impl Into<SharedString>, selected: bool) -> Div {
    row()
        .h(px(30.))
        .px(px(12.))
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .bg(rgb(if selected { 0xd6f4ea } else { 0xf4f7f9 }))
        .hover(|d| d.bg(rgb(0xe5eef0)))
        .child(bold(label, 13., if selected { TEAL } else { MUTED }))
}

fn switch(on: bool) -> Div {
    let bar = row()
        .rounded(px(10.))
        .px(px(3.))
        .w(px(35.))
        .h(px(20.))
        .bg(rgb(if on { TEAL } else { 0xaab7c3 }));
    (if on { bar.justify_end() } else { bar })
        .child(div().size(px(14.)).rounded(px(7.)).bg(rgb(0xffffff)))
}

impl Dashboard {
    fn header(&self, _window: &Window, cx: &mut Context<Self>) -> Div {
        #[cfg(target_os = "linux")]
        let local_controls = self.extra.wayland
            && matches!(_window.window_decorations(), Decorations::Client { .. });
        #[cfg(not(target_os = "linux"))]
        let local_controls = false;
        let available = self.tray.as_ref().is_some_and(Tray::available);
        let mut right = row().gap(px(6.));
        if !available && !local_controls {
            right = right.child(text(
                if engine::resolve().is_ok() {
                    "Xray-core"
                } else {
                    "Xray ?"
                },
                12.,
                MUTED,
            ));
        }
        if available {
            right = right
                .child(div().mx(px(6.)).h(px(16.)).w(px(1.)).bg(rgb(0xd1dce1)))
                .child(
                    pill(
                        if local_controls {
                            tr("收起", "Hide")
                        } else {
                            tr("收起到托盘", "Hide")
                        },
                        false,
                    )
                    .id("hide")
                    .on_click(cx.listener(|v, _, window, cx| {
                        if v.tray.as_ref().is_some_and(Tray::available) {
                            cx.set_quit_mode(QuitMode::Explicit);
                            window.remove_window();
                        }
                    })),
                );
        }
        if local_controls {
            for (id, label) in [
                ("minimize-control", "−"),
                ("maximize-control", "□"),
                ("close-control", "×"),
            ] {
                right = right.child(
                    row()
                        .id(id)
                        .size(px(28.))
                        .rounded_full()
                        .justify_center()
                        .cursor_pointer()
                        .bg(rgb(0xe8eef1))
                        .hover(move |d| {
                            d.bg(rgb(if id == "close-control" {
                                0xfce8e7
                            } else {
                                0xd6f4ea
                            }))
                        })
                        .child(bold(label, 17., INK))
                        .on_click(cx.listener(move |v, _, window, cx| match id {
                            "minimize-control" if v.tray_ready() => {
                                cx.set_quit_mode(QuitMode::Explicit);
                                window.remove_window();
                            }
                            "minimize-control" => window.minimize_window(),
                            "maximize-control" => window.zoom_window(),
                            _ => window.remove_window(),
                        })),
                );
            }
        }
        let mut brand = row()
            .gap(px(10.))
            .child(
                row()
                    .size(px(35.))
                    .justify_center()
                    .rounded(px(10.))
                    .bg(gpui_kit::rgb(TEAL))
                    .child(
                        svg()
                            .data(include_bytes!("raykoi.svg"))
                            .size(px(35.))
                            .text_color(gpui_kit::rgb(0xffffff)),
                    ),
            )
            .child(bold("RayKoi", 22., INK));
        if local_controls {
            brand = brand
                .on_mouse_down(MouseButton::Left, |event, window, _| {
                    if event.click_count == 2 {
                        window.zoom_window()
                    } else {
                        window.start_window_move()
                    }
                })
                .on_mouse_down(MouseButton::Right, |event, window, _| {
                    window.show_window_menu(event.position)
                });
        }
        row()
            .w_full()
            .h(px(36.))
            .justify_between()
            .child(brand)
            .child(self.navigation(cx))
            .child(right)
    }

    fn status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self
            .active
            .as_deref()
            .and_then(|l| node::parse(l).ok())
            .or_else(|| self.store.data.current().map(|e| e.node()));
        let (status, label, icon) = match self.state {
            State::Idle if current.is_none() && self.store.data.rules.mode != Mode::Direct => (
                tr("尚未配置", "Not configured"),
                tr("粘贴节点", "Paste nodes"),
                IconName::Plus,
            ),
            State::Idle => (
                tr("代理已停止", "Offline"),
                tr("启动代理", "Start proxy"),
                IconName::Play,
            ),
            State::Starting => (
                tr("正在配置代理", "Starting"),
                tr("请稍候", "Please wait"),
                IconName::Loader,
            ),
            State::Running(_) => (
                tr("本地代理运行中", "Running"),
                tr("停止代理", "Stop proxy"),
                IconName::Square,
            ),
            State::Stopping => (
                tr("正在恢复设置", "Restoring settings"),
                tr("停止中", "Stopping"),
                IconName::Loader,
            ),
        };
        let (name, details) = match current {
            _ if self.store.data.rules.mode == Mode::Direct => (
                tr("全局直连", "Direct").to_owned(),
                tr(
                    "通过本机网络直接连接目标地址",
                    "Connect via the local network",
                )
                .to_owned(),
            ),
            Some(n) => (
                n.name.clone(),
                format!(
                    "{}:{}    ·    {}    ·    {}",
                    n.address,
                    n.port,
                    n.label(),
                    n.sni
                ),
            ),
            None => (
                tr("导入第一个节点", "Add your first node").into(),
                tr(
                    "按 Ctrl + V 导入节点或二维码，订阅地址请在订阅页添加。",
                    "Press Ctrl + V to add a node or paste a subscription in Feeds.",
                )
                .into(),
            ),
        };
        let mut banner = row()
            .w_full()
            .relative()
            .overflow_hidden()
            .flex_none()
            .h(px(132.))
            .rounded(px(16.))
            .bg(rgb(0x102d3a))
            .px(px(28.))
            .justify_between()
            .gap(px(16.));
        for radius in [93., 122., 151., 180., 209.] {
            banner = banner.child(
                div()
                    .absolute()
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(0x204454))
                    .size(px(radius * 2.))
                    .right(px(97. - radius))
                    .top(px(66. - radius)),
            );
        }
        banner
            .child(
                column()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(6.))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(div().rounded_full().size(px(7.)).bg(rgb(if self.running() {
                                0x55ebc4
                            } else {
                                0x99afbe
                            })))
                            .child(bold(status, 13., 0xc2d8e0))
                            .child(text(
                                format!(
                                    " · {}{}  {}",
                                    self.mode_label(self.store.data.rules.mode),
                                    if self.extra.tun { " · TUN" } else { "" },
                                    if self.running() {
                                        format!(
                                            "↑ {}/s   ↓ {}/s",
                                            bytes(self.extra.data.tx),
                                            bytes(self.extra.data.rx)
                                        )
                                    } else {
                                        String::new()
                                    }
                                ),
                                12.,
                                0xc2d8e0,
                            )),
                    )
                    .child(bold(name, 24., 0xffffff).truncate())
                    .child(text(details, 13., 0xc2d8e0).truncate()),
            )
            .child(
                row()
                    .id("toggle")
                    .flex_none()
                    .gap(px(9.))
                    .justify_center()
                    .h(px(45.))
                    .w(px(140.))
                    .rounded(px(10.))
                    .bg(rgb(if self.running() { 0xf0fffc } else { 0x65e4c3 }))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0xb1f6e3)))
                    .opacity(if self.busy() { 0.6 } else { 1. })
                    .child(glyph(icon, 17., 0x0b3640))
                    .child(bold(label, 15., 0x0b3640))
                    .on_click(cx.listener(|v, _, _, cx| v.toggle(cx))),
            )
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let db = &self.store.data;
        let mut controls = row().gap(px(8.));
        if self.feeds {
            controls = controls
                .child(
                    row()
                        .id("auto-refresh")
                        .cursor_pointer()
                        .gap(px(6.))
                        .mr(px(8.))
                        .child(switch(db.auto_refresh))
                        .child(text(tr("每 6 小时", "Every 6h"), 12., MUTED))
                        .on_click(cx.listener(|v, _, _, cx| {
                            let mut next = v.store.data.clone();
                            next.auto_refresh = !next.auto_refresh;
                            if v.commit(next) {
                                v.notice(if v.store.data.auto_refresh {
                                    tr(
                                        "客户端运行期间每 6 小时检查订阅。",
                                        "Refresh every six hours while RayKoi is open.",
                                    )
                                } else {
                                    tr("已关闭自动更新。", "Auto-refresh disabled.")
                                });
                                v.refresh_due(cx);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    pill(
                        if self.fetching {
                            tr("更新中…", "Updating…")
                        } else {
                            tr("全部更新", "Refresh all")
                        },
                        false,
                    )
                    .id("refresh-all")
                    .on_click(cx.listener(|v, _, _, cx| {
                        let urls = v.store.data.feeds.iter().map(|f| f.url.clone()).collect();
                        v.download(urls, cx);
                    })),
                );
        }
        if !self.feeds
            && self.state == State::Idle
            && db.current().is_some_and(|e| e.feed.is_none())
        {
            controls = controls.child(
                pill(tr("粘贴替换选中项", "Replace"), false)
                    .id("replace")
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.replace_selected(cx);
                        cx.notify();
                    })),
            );
        }
        controls = controls.child(
            row()
                .id("paste")
                .gap(px(4.))
                .h(px(32.))
                .px(px(12.))
                .rounded(px(8.))
                .bg(rgb(TEAL))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0x006253)))
                .child(glyph(IconName::Plus, 15., 0xffffff))
                .child(bold(
                    if self.feeds {
                        tr("粘贴订阅", "Paste feed")
                    } else {
                        tr("粘贴节点", "Paste nodes")
                    },
                    13.,
                    0xffffff,
                ))
                .on_click(cx.listener(|v, _, _, cx| v.paste(cx))),
        );
        row()
            .w_full()
            .h(px(36.))
            .justify_between()
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        pill(
                            format!("{}  {}", tr("节点", "Nodes"), db.nodes.len()),
                            !self.feeds,
                        )
                        .id("nodes")
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.toggle_tab(false);
                            cx.notify();
                        })),
                    )
                    .child(
                        pill(
                            format!("{}  {}", tr("订阅", "Feeds"), db.feeds.len()),
                            self.feeds,
                        )
                        .id("feeds")
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.toggle_tab(true);
                            cx.notify();
                        })),
                    ),
            )
            .child(controls)
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let db = &self.store.data;
        let mut list = panel().h(px(250.)).flex_none().overflow_hidden();
        if self.total() == 0 {
            let (title, hint) = if !self.feeds && !db.nodes.is_empty() {
                (
                    tr("没有匹配的节点", "No matching nodes"),
                    tr(
                        "清空搜索框以查看全部节点",
                        "Clear the filter to see all nodes.",
                    ),
                )
            } else if self.feeds {
                (
                    tr("添加订阅", "Add a subscription"),
                    tr(
                        "复制 HTTPS 订阅地址，在这里按 Ctrl + V。支持明文和 Base64 节点列表。",
                        "Paste an HTTPS feed with Ctrl + V. Plain text and Base64 are supported.",
                    ),
                )
            } else {
                (
                    tr("还没有节点", "No nodes yet"),
                    tr(
                        "支持 VLESS、VMess、Trojan 和 Shadowsocks，每行一个分享链接。",
                        "Paste one share link per line or import a QR image.",
                    ),
                )
            };
            list = list
                .items_center()
                .justify_center()
                .gap(px(9.))
                .child(
                    row()
                        .size(px(42.))
                        .justify_center()
                        .rounded(px(12.))
                        .bg(rgb(0xe4f6f1))
                        .child(glyph(IconName::Globe, 22., TEAL)),
                )
                .child(bold(title, 16., INK))
                .child(text(hint, 13., MUTED));
        }
        let first = self.page * ROWS;
        for i in first..(first + ROWS).min(self.total()) {
            let (id, name, details, source, selected) = if self.feeds {
                let f = &db.feeds[i];
                let count = db.nodes.iter().filter(|n| n.feed == Some(f.id)).count();
                let min = catalog::now().saturating_sub(f.updated) / 60;
                let age = match min {
                    0 => tr("刚刚", "Now").into(),
                    1..60 => format!("{min} min"),
                    60..1440 => format!("{} h", min / 60),
                    _ => format!("{} d", min / 1440),
                };
                (
                    f.id,
                    f.name(),
                    format!("{} #{}   ·   {age}", tr("订阅", "Feed"), f.id),
                    format!("{count} {}", tr("个节点", "nodes")),
                    false,
                )
            } else {
                let e = &db.nodes[self.extra.visible[i]];
                let n = e.node();
                let source = db.groups.get(&e.id).cloned().unwrap_or_else(|| {
                    e.feed
                        .and_then(|id| db.feed(id))
                        .map(|f| f.name())
                        .unwrap_or_else(|| tr("手动导入", "Manual").to_string())
                });
                let score = self.extra.scores.get(&e.id).copied().unwrap_or_default();
                let result = if score.failed {
                    tr("失败", "Failed").to_string()
                } else {
                    format!(
                        "{}  {}",
                        score.ms.map(|s| format!("{s} ms")).unwrap_or_default(),
                        score
                            .speed
                            .map(|s| format!("{}/s", bytes(s)))
                            .unwrap_or_default()
                    )
                };
                (
                    e.id,
                    n.name.clone(),
                    format!("{result}   {}:{}   ·   {}", n.address, n.port, n.label())
                        .trim()
                        .to_string(),
                    source,
                    db.selected == Some(e.id) && !self.active_changed(),
                )
            };
            let label = if self.feeds {
                tr("更新", "Update")
            } else if selected {
                tr("已选中", "Chosen")
            } else if self.running() {
                tr("切换", "Switch")
            } else {
                tr("选择", "Select")
            };
            let mut item = row()
                .w_full()
                .h(px(62.))
                .flex_none()
                .px(px(16.))
                .gap(px(12.))
                .bg(rgb(if selected { 0xeffaf7 } else { 0xffffff }));
            if i != first {
                item = item.border_t_1().border_color(rgb(0xe8eef1));
            } else {
                item = item.rounded_t(px(13.));
            }
            if i + 1 == first + ROWS {
                item = item.rounded_b(px(13.));
            }
            let icon = if selected {
                IconName::Check
            } else if self.feeds {
                IconName::Network
            } else {
                IconName::Globe
            };
            list =
                list.child(
                    item.child(
                        row()
                            .size(px(34.))
                            .rounded(px(10.))
                            .bg(rgb(if selected { 0xd4f0e8 } else { 0xf0f4f7 }))
                            .justify_center()
                            .child(glyph(icon, 17., if selected { TEAL } else { MUTED })),
                    )
                    .child(
                        column()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(bold(name, 14., INK).truncate())
                            .child(text(details, 12., MUTED).truncate()),
                    )
                    .child(text(source, 12., MUTED).w(px(128.)).truncate())
                    .child(pill(label, selected).w(px(70.)).id(("select", i)).on_click(
                        cx.listener(move |v, _, _, cx| {
                            if v.feeds {
                                if let Some(f) = v.store.data.feed(id) {
                                    v.download(vec![f.url.clone()], cx);
                                }
                            } else {
                                v.select(id);
                            }
                            cx.notify();
                        }),
                    ))
                    .child(
                        row()
                            .id(("remove", i))
                            .w(px(66.))
                            .h(px(30.))
                            .cursor_pointer()
                            .justify_center()
                            .rounded(px(8.))
                            .hover(|d| d.bg(rgb(0xfce8e7)))
                            .child(text(
                                if self.pending_delete == Some(id) {
                                    tr("确认删除", "Confirm")
                                } else {
                                    tr("删除", "Delete")
                                },
                                13.,
                                if self.pending_delete == Some(id) {
                                    0xb3362c
                                } else {
                                    MUTED
                                },
                            ))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.remove(id);
                                cx.notify();
                            })),
                    ),
                );
        }
        list
    }

    fn pager(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tip = if self.feeds {
            tr(
                "订阅更新仅替换该来源的节点。",
                "Refreshing replaces only this feed’s nodes.",
            )
        } else {
            tr(
                "Ctrl + V  导入节点      Enter  启动或停止",
                "Ctrl + V · Paste   Enter · Toggle",
            )
        };
        row()
            .h(px(30.))
            .justify_between()
            .w_full()
            .child(if self.feeds {
                text(tip, 12., MUTED)
            } else {
                row()
                    .gap(px(7.))
                    .child(
                        div()
                            .w(px(224.))
                            .child(Input::new(&self.extra.fields[SEARCH]).cleanable(true)),
                    )
                    .child(
                        pill(
                            [
                                tr("默认顺序", "Default"),
                                tr("按名称", "Name"),
                                tr("按延迟", "Latency"),
                                tr("按速度", "Speed"),
                                tr("按分组", "Group"),
                            ][self.extra.sort],
                            self.extra.sort != 0,
                        )
                        .id("sort")
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.extra.sort = (v.extra.sort + 1) % 5;
                            v.reindex();
                            v.page = 0;
                            cx.notify();
                        })),
                    )
                    .child(text(
                        format!(
                            "{} / {}",
                            self.extra.visible.len(),
                            self.store.data.nodes.len()
                        ),
                        12.,
                        MUTED,
                    ))
            })
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        pill(tr("上一页", "Back"), false)
                            .id("prev")
                            .opacity(if self.page > 0 { 1. } else { 0.45 })
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.page = v.page.saturating_sub(1);
                                v.pending_delete = None;
                                cx.notify();
                            })),
                    )
                    .child(text(
                        format!("{} / {}", self.page + 1, self.last() + 1),
                        12.,
                        MUTED,
                    ))
                    .child(
                        pill(tr("下一页", "Next"), false)
                            .id("next")
                            .opacity(if self.page < self.last() { 1. } else { 0.45 })
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.page = (v.page + 1).min(v.last());
                                v.pending_delete = None;
                                cx.notify();
                            })),
                    ),
            )
    }
    fn endpoint(&self, label: &'static str, port: u16, cx: &mut Context<Self>) -> impl IntoElement {
        row()
            .id(label)
            .flex_1()
            .justify_between()
            .h(px(70.))
            .px(px(16.))
            .border_1()
            .border_color(rgb(0xdfe6ec))
            .bg(rgb(0xffffff))
            .rounded(px(12.))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(0x58bda7)).bg(rgb(0xf8fffd)))
            .child(
                column()
                    .gap(px(4.))
                    .child(bold(label, 12., MUTED))
                    .child(bold(format!("127.0.0.1:{port}"), 16., INK)),
            )
            .child(glyph(IconName::Copy, 16., MUTED))
            .on_click(cx.listener(move |v, _, _, cx| {
                let scheme = if port == v.ports.socks {
                    "socks5h"
                } else {
                    "http"
                };
                cx.write_to_clipboard(ClipboardItem::new_string(format!(
                    "{scheme}://127.0.0.1:{port}"
                )));
                v.notice(format!(
                    "{label}  {}",
                    tr("代理地址已复制。", "address copied.")
                ));
                cx.notify();
            }))
    }

    fn settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let auto = self.system_proxy_enabled();
        let description = if !self.proxy_supported {
            tr("请在应用中手动设置代理", "Set proxy in each app")
        } else if auto {
            tr("启动时切换，停止时恢复", "Restore on stop")
        } else {
            tr("不自动切换", "Manual")
        };
        let proxy = row()
            .id("proxy")
            .flex_1()
            .h(px(70.))
            .justify_between()
            .px(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(0xdfe6ec))
            .bg(rgb(0xffffff))
            .child(
                column()
                    .gap(px(4.))
                    .child(bold(tr("系统代理", "System proxy"), 14., INK))
                    .child(text(description, 12., MUTED)),
            );
        let proxy = if self.proxy_supported {
            proxy
                .cursor_pointer()
                .hover(|s| s.border_color(rgb(0x58bda7)))
                .child(switch(auto))
                .on_click(cx.listener(|v, _, _, cx| {
                    v.auto_proxy();
                    cx.notify();
                }))
        } else {
            proxy
        };
        row()
            .w_full()
            .gap(px(12.))
            .child(self.endpoint("SOCKS5", self.ports.socks, cx))
            .child(self.endpoint("HTTP", self.ports.http, cx))
            .child(proxy)
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        DARK.set(self.store.data.dark);
        // A compositor may reserve space for client-side decorations. Keep
        // the status line and all four rows inside the actual viewport.
        let frame = gpui_kit::component::window_paddings(window);
        let height = window.viewport_size().height - frame.top - frame.bottom;
        let (top, gap) = if height < px(660.) {
            (6., 5.)
        } else if height < px(690.) {
            (12., 10.)
        } else {
            (20., 16.)
        };
        let color = if self.error { 0xb63628 } else { MUTED };
        let icon = if self.error {
            IconName::CircleAlert
        } else {
            IconName::Info
        };
        let footer = row()
            .gap(px(8.))
            .h(px(24.))
            .child(glyph(icon, 15., color))
            .child(text(self.message.clone(), 13., color).truncate());
        column()
            .size_full()
            .items_center()
            .bg(rgb(0xf4f7f9))
            .text_color(rgb(INK))
            .font_family(if cfg!(windows) {
                "Microsoft YaHei UI"
            } else {
                "Noto Sans CJK SC"
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                if v.extra
                    .fields
                    .iter()
                    .any(|f| f.read(cx).focus_handle(cx).is_focused(window))
                {
                    if e.keystroke.key == "escape" {
                        window.focus(&v.focus, cx);
                    }
                    return;
                }
                if v.extra.screen != Screen::Home {
                    if e.keystroke.key == "escape" {
                        v.screen(Screen::Home, window, cx);
                    }
                    return;
                }
                let key = &e.keystroke;
                if e.is_held {
                    return;
                }
                if key.modifiers.control && key.key == "v" {
                    v.paste(cx);
                } else if key.key == "enter" {
                    v.toggle(cx);
                } else if key.key == "escape" {
                    v.pending_delete = None;
                    cx.notify();
                }
            }))
            .child(
                column()
                    .w_full()
                    .max_w(px(960.))
                    .px(px(28.))
                    .pt(px(top))
                    .gap(px(gap))
                    .child(self.header(window, cx))
                    .child(if self.extra.screen == Screen::Home {
                        column()
                            .w_full()
                            .gap(px(gap))
                            .child(self.status(cx))
                            .child(
                                column()
                                    .gap(px(9.))
                                    .child(self.tabs(cx))
                                    .child(self.list(cx))
                                    .child(self.pager(cx)),
                            )
                            .child(self.settings(cx))
                    } else {
                        self.page_view(cx)
                    })
                    .child(footer),
            )
    }
}
