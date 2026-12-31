use super::*;
use crate::i18n::{Language, current};
use controls::{rgb, *};
use gpui_kit::component::{Icon, IconName, TitleBar, tooltip::Tooltip};

mod controls;
mod home;
mod library;
mod pages;
mod settings;

pub(super) const DEFAULT_HEIGHT: f32 = 704.;
const TITLE_BAR: f32 = 48.;
const SIDEBAR: f32 = 176.;
const PANEL_GAP: f32 = 12.;
const PANEL_BORDER: f32 = 1.;
const HEADER: f32 = 64.;
const STATUS_BAR: f32 = 32.;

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

impl Dashboard {
    fn nav_item(
        &self,
        id: &'static str,
        label: &'static str,
        icon: IconName,
        screen: Screen,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let feeds = id == "feeds";
        let selected =
            self.extra.screen == screen && (screen != Screen::Library || self.feeds == feeds);
        let mut item = navigation_row(id, label, selected)
            .px(px(11.))
            .gap(px(11.))
            .child(glyph(icon, 16., MUTED))
            .child(text(label, 14., INK));
        if screen == Screen::Preferences && self.extra.updates.has_update() {
            item = item.child(div().flex_1()).child(bold(
                tr("有更新", "Update", "更新あり", "업데이트"),
                12.,
                ACCENT,
            ));
        }
        if screen == Screen::Library {
            let n = if feeds {
                self.store.data.feeds.len()
            } else {
                self.store.data.nodes.len()
            };
            if n > 0 {
                item = item
                    .child(div().flex_1())
                    .child(mono(n.to_string(), 12., MUTED));
            }
        }
        item.on_click(cx.listener(move |v, _, w, cx| {
            if screen == Screen::Library && (v.feeds != feeds || selected) {
                v.toggle_tab(feeds);
            }
            v.screen(screen, w, cx);
            if screen == Screen::Preferences && v.extra.updates.has_update() {
                v.extra.settings.anchor = Some(settings::UPDATE_SECTION);
                v.extra
                    .settings
                    .scroll
                    .scroll_to_top_of_item(settings::UPDATE_SECTION);
            }
        }))
    }

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> TitleBar {
        let brand = row()
            .flex_none()
            .h_full()
            .gap(px(5.))
            .child(img(crate::icon::TITLE.clone()).size(px(32.)))
            .child(bold("RayKoi", 16., INK))
            .children(crate::update::preview_label().map(|label| {
                bold(label, 11., ACCENT)
                    .ml(px(2.))
                    .px(px(7.))
                    .py(px(1.))
                    .rounded_full()
                    .bg(rgb(SELECTED))
            }));

        // The bar owns dragging and double-clicks. Interactive children occlude
        // its drag hitbox so Windows can also hit-test the caption buttons.
        TitleBar::new()
            .window_controls(false)
            .h(px(TITLE_BAR))
            .pl(px(14.))
            .border_b(px(0.))
            .bg(transparent_black())
            .child(brand)
            .child(Self::window_controls(window, cx))
    }

    fn window_controls(window: &Window, cx: &mut Context<Self>) -> Div {
        let (layout, label) = if window.is_maximized() {
            (
                IconName::WindowRestore,
                tr("还原", "Restore", "元のサイズに戻す", "이전 크기로 복원"),
            )
        } else {
            (
                IconName::WindowMaximize,
                tr("最大化", "Maximize", "最大化", "최대화"),
            )
        };
        let hint = tr(
            "在 GitHub 上查看 RayKoi",
            "View RayKoi on GitHub",
            "GitHub で RayKoi を表示",
            "GitHub에서 RayKoi 보기",
        );
        let github = quiet_with_hover(LINE)
            .w(px(46.))
            .h(px(34.))
            .id("github")
            .role(Role::Link)
            .aria_label(hint)
            .aria_description(env!("CARGO_PKG_REPOSITORY"))
            .occlude()
            .child(glyph(IconName::Github, 18., INK))
            .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(|_, _, cx| {
                cx.stop_propagation();
                cx.open_url(env!("CARGO_PKG_REPOSITORY"));
            });
        let mut controls = row().flex_none().h_full().items_start().child(github);
        for (id, area, icon, hint) in [
            (
                "minimize-control",
                WindowControlArea::Min,
                IconName::WindowMinimize,
                tr("最小化", "Minimize", "最小化", "최소화"),
            ),
            ("layout-control", WindowControlArea::Max, layout, label),
            (
                "close-control",
                WindowControlArea::Close,
                IconName::WindowClose,
                tr("关闭", "Close", "閉じる", "닫기"),
            ),
        ] {
            let close = area == WindowControlArea::Close;
            let button = row()
                .justify_center()
                .w(px(46.))
                .h(px(34.))
                .text_color(rgb(INK))
                .hover(move |s| {
                    if close {
                        s.bg(gpui_kit::rgb(0xc42b1c)).text_color(rgb(WHITE))
                    } else {
                        s.bg(rgb(LINE))
                    }
                })
                .id(id)
                .role(Role::Button)
                .aria_label(hint)
                .occlude()
                .child(Icon::new(icon).size(px(15.)));
            let button = if cfg!(windows) {
                // Windows handles the click as well as the Snap Layouts flyout.
                button
                    .window_control_area(area)
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            } else {
                button
                    .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                    .on_click(cx.listener(move |v, _, w, cx| match area {
                        WindowControlArea::Min if v.tray_ready() => v.hide_to_tray(w, cx),
                        WindowControlArea::Min => w.minimize_window(),
                        WindowControlArea::Max => w.zoom_window(),
                        WindowControlArea::Close => w.remove_window(),
                        WindowControlArea::Drag => unreachable!(),
                    }))
            };
            controls = controls.child(button);
        }
        controls
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        column()
            .w(px(SIDEBAR))
            .h_full()
            .flex_none()
            .px(px(10.))
            .pb(px(10.))
            .gap(px(2.))
            .child(self.nav_item(
                "home",
                tr("首页", "Home", "ホーム", "홈"),
                IconName::LayoutDashboard,
                Screen::Home,
                cx,
            ))
            .child(self.nav_item(
                "nodes",
                tr("节点", "Nodes", "ノード", "노드"),
                IconName::Globe,
                Screen::Library,
                cx,
            ))
            .child(self.nav_item(
                "feeds",
                tr("订阅", "Feeds", "購読", "구독"),
                IconName::Inbox,
                Screen::Library,
                cx,
            ))
            .child(self.nav_item(
                "routes",
                tr("分流", "Routes", "ルーティング", "라우팅"),
                IconName::Network,
                Screen::Routes,
                cx,
            ))
            .child(self.nav_item(
                "traffic",
                tr("流量", "Traffic", "通信量", "트래픽"),
                IconName::ChartPie,
                Screen::Traffic,
                cx,
            ))
            .child(self.nav_item(
                "logs",
                tr("日志", "Logs", "ログ", "로그"),
                IconName::SquareTerminal,
                Screen::Logs,
                cx,
            ))
            .child(div().flex_1())
            .child(self.nav_item(
                "prefs",
                tr("设置", "Settings", "設定", "설정"),
                IconName::Settings,
                Screen::Preferences,
                cx,
            ))
    }

    fn system_proxy_control(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.proxy_supported {
            return text(
                tr(
                    "请手动设置代理",
                    "Set proxy in each app",
                    "プロキシは手動で設定",
                    "앱별로 프록시 설정",
                ),
                12.,
                MUTED,
            )
            .flex_none()
            .into_any_element();
        }
        let label = tr(
            "系统代理",
            "System proxy",
            "システムプロキシ",
            "시스템 프록시",
        );
        let on = self.system_proxy_enabled();
        quiet()
            .h(px(36.))
            .gap(px(10.))
            .px(px(8.))
            .mr(px(-8.))
            .id("proxy")
            .role(Role::Switch)
            .aria_label(label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .child(bold(label, 13., INK))
            .child(switch(on))
            .tooltip(|w, cx| {
                Tooltip::new(tr(
                    "开启时自动关闭 TUN。关闭后恢复原系统代理设置，本地代理继续运行。",
                    "Enabling this stops TUN. Turning it off restores the previous proxy settings and keeps the local proxy running.",
                    "オンにすると TUN を停止します。オフにすると元の設定に戻り、ローカルプロキシは動作を続けます。",
                    "켜면 TUN이 꺼집니다. 끄면 이전 프록시 설정이 복원되고 로컬 프록시는 계속 실행됩니다.",
                ))
                .build(w, cx)
            })
            .on_click(cx.listener(|v, _, _, cx| {
                v.toggle_proxy(ProxyMode::System);
                cx.notify();
            }))
            .into_any_element()
    }

    fn connection(&self, cx: &mut Context<Self>) -> Div {
        let db = &self.store.data;
        let current = self
            .active
            .as_ref()
            .or_else(|| db.current())
            .map(catalog::Entry::node);
        let direct = db.rules.mode == Mode::Direct;
        let status = match self.state {
            State::Idle if self.can_run() => {
                tr("连接失败", "Connection failed", "接続失敗", "연결 실패")
            }
            State::Idle => tr(
                "等待选择节点",
                "Select a node",
                "ノードを選択",
                "노드 선택 대기 중",
            ),
            State::Starting { .. } => tr("正在启动", "Starting", "起動中", "시작 중"),
            State::Running { .. } | State::UpdatingSystemProxy(_) => {
                tr("代理运行中", "Running", "稼働中", "실행 중")
            }
            State::Stopping => tr(
                "正在恢复设置",
                "Restoring settings",
                "設定を復元中",
                "설정 복원 중",
            ),
        };
        let details = match current {
            _ if direct => tr(
                "直接使用本机网络",
                "Using the local network",
                "ローカルネットワークで直接接続",
                "로컬 네트워크로 직접 연결",
            )
            .to_string(),
            Some(n) => {
                let mut line = format!(
                    "{}    ·    {}    ·    {}    ·    {}:{}",
                    n.name,
                    n.label(),
                    crate::engine::Core::for_node(&n).name(),
                    n.address,
                    n.port,
                );
                if !n.sni.is_empty() && n.sni != n.address {
                    line.push_str(&format!("    ·    SNI {}", n.sni));
                }
                line
            }
            None => tr(
                "导入节点或添加订阅后自动连接",
                "Import a node or add a feed to connect automatically",
                "ノードを追加するか購読すると自動的に接続します",
                "노드나 구독을 추가하면 자동으로 연결됩니다",
            )
            .to_owned(),
        };
        let mut state = row()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .size(px(8.))
                    .rounded_full()
                    .bg(rgb(if self.running() {
                        POSITIVE
                    } else if self.busy() {
                        ACCENT
                    } else {
                        FAINT
                    })),
            )
            .child(bold(status, 15., INK).min_w(px(0.)).truncate())
            .child(separator())
            .child(
                quiet()
                    .px(px(5.))
                    .h(px(24.))
                    .id("current-mode")
                    .child(text(self.mode_label(db.rules.mode), 13., MUTED))
                    .child(glyph(IconName::ChevronRight, 13., MUTED))
                    .on_click(cx.listener(|v, _, w, cx| v.screen(Screen::Routes, w, cx))),
            );
        if self.tun_enabled() {
            state = state.child(bold("TUN", 12., ACCENT));
        }
        let summary = column()
            .justify_center()
            .h_full()
            .flex_1()
            .min_w(px(0.))
            .gap(px(2.))
            .child(state)
            .child(
                text(details.clone(), 12., MUTED)
                    .w_full()
                    .truncate()
                    .id("connection-summary")
                    .tooltip(move |w, cx| Tooltip::new(details.clone()).build(w, cx)),
            );
        row()
            .w_full()
            .flex_none()
            .h(px(HEADER))
            .px(px(24.))
            .gap(px(12.))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(summary)
            .child(self.system_proxy_control(cx))
    }

    fn endpoint(
        &self,
        label: &'static str,
        scheme: &'static str,
        port: u16,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        quiet()
            .id(label)
            .px(px(7.))
            .h(px(24.))
            .child(text(label, 11., MUTED))
            .child(mono(format!("127.0.0.1:{port}"), 12., INK))
            .child(glyph(IconName::Copy, 12., MUTED))
            .tooltip(move |w, cx| {
                let address = format!("{scheme}://127.0.0.1:{port}");
                Tooltip::new(match current() {
                    Language::Chinese => format!("复制 {address}"),
                    Language::English => format!("Copy {address}"),
                    Language::Japanese => format!("{address} をコピー"),
                    Language::Korean => format!("{address} 복사"),
                })
                .build(w, cx)
            })
            .on_click(cx.listener(move |v, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(format!(
                    "{scheme}://127.0.0.1:{port}"
                )));
                v.notice(format!(
                    "{label}  {}",
                    tr(
                        "代理地址已复制。",
                        "address copied.",
                        "プロキシアドレスをコピーしました。",
                        "프록시 주소를 복사했습니다."
                    )
                ));
                cx.notify();
            }))
    }

    fn hide_to_tray(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tray.as_ref().is_some_and(Tray::available) {
            cx.set_quit_mode(QuitMode::Explicit);
            window.remove_window();
        }
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let color = if self.error { DANGER } else { MUTED };
        let message = self.message.clone();
        let footer = row()
            .w_full()
            .h(px(STATUS_BAR))
            .flex_none()
            .px(px(12.))
            .gap(px(7.))
            .child(glyph(
                if self.error {
                    IconName::CircleAlert
                } else {
                    IconName::Info
                },
                14.,
                color,
            ))
            .child(
                text(message.clone(), 12., color)
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .id("message")
                    .tooltip(move |w, cx| Tooltip::new(message.clone()).build(w, cx)),
            )
            .child(self.endpoint("SOCKS5", "socks5h", self.ports.socks, cx))
            .child(separator())
            .child(self.endpoint("HTTP", "http", self.ports.http, cx));
        if self.tray.as_ref().is_some_and(Tray::available) {
            footer.child(separator()).child(
                quiet()
                    .w(px(28.))
                    .id("hide")
                    .child(glyph(IconName::PanelBottom, 16., MUTED))
                    .tooltip(|w, cx| {
                        Tooltip::new(tr(
                            "收起到托盘",
                            "Hide to tray",
                            "タスクトレイに格納",
                            "시스템 트레이로 숨기기",
                        ))
                        .build(w, cx)
                    })
                    .on_click(cx.listener(|v, _, w, cx| v.hide_to_tray(w, cx))),
            )
        } else {
            footer
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &e.keystroke;
        if self.extra.updates.seconds_left(Instant::now()).is_some() {
            if key.key == "escape" {
                self.extra.updates.cancel_countdown();
                cx.notify();
            }
            return;
        }
        if self.extra.screen == Screen::Preferences {
            self.settings_key(e, window, cx);
            return;
        }
        if self
            .extra
            .fields
            .iter()
            .any(|f| f.read(cx).focus_handle(cx).is_focused(window))
        {
            if key.key == "escape" {
                window.focus(&self.focus, cx);
            }
            return;
        }
        if self.extra.screen == Screen::Home
            && !e.is_held
            && key.modifiers.control
            && (key.key == "v" || (key.key == "f" && !self.store.data.nodes.is_empty()))
        {
            self.toggle_tab(false);
            self.screen(Screen::Library, window, cx);
        }
        if self.extra.screen != Screen::Library {
            if key.key == "escape" {
                self.screen(Screen::Home, window, cx);
            }
            return;
        }
        if e.is_held {
            return;
        }
        match key.key.as_str() {
            "v" if key.modifiers.control => self.paste(cx),
            "f" if key.modifiers.control && !self.feeds && !self.store.data.nodes.is_empty() => {
                window.focus(&self.extra.fields[SEARCH].read(cx).focus_handle(cx), cx);
            }
            "pageup" | "pagedown" => {
                let scroll = &self.list_scroll.0.borrow().base_handle;
                let height = scroll.bounds().size.height;
                let dy = if key.key == "pageup" { height } else { -height };
                let y = (scroll.offset().y + dy).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(point(px(0.), y));
                self.pending_delete = None;
                cx.notify();
            }
            "escape" => {
                self.pending_delete = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn main_panel(&self, width: f32, panel: Rgba, cx: &mut Context<Self>) -> Div {
        let content_width = width - SIDEBAR - PANEL_GAP - 2. * PANEL_BORDER;
        let content = match self.extra.screen {
            Screen::Home => self.home(cx).into_any_element(),
            Screen::Library => self.library(content_width, cx),
            Screen::Preferences => self.preferences(content_width, cx).into_any_element(),
            _ => column()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .id(("screen", self.extra.screen as usize))
                .overflow_y_scroll()
                .child(self.page_view(cx))
                .into_any_element(),
        };
        // Let the backdrop show between settings cards.
        let surface = if self.extra.screen == Screen::Preferences {
            panel.opacity(0.18)
        } else {
            panel
        };
        row()
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .pr(px(PANEL_GAP))
            .child(self.sidebar(cx))
            .child(
                column()
                    .h_full()
                    .flex_1()
                    .min_w(px(0.))
                    .rounded(px(9.))
                    .border(px(PANEL_BORDER))
                    .border_color(rgb(LINE))
                    .bg(surface)
                    .overflow_hidden()
                    .child(content),
            )
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = Theme::global(cx).is_dark();
        DARK.set(dark);
        let frame = gpui_kit::component::window_paddings(window);
        let viewport = window.viewport_size();
        let mut panel = rgb(SURFACE);
        let mut shell = column().size_full();
        if self.extra.mica {
            panel.a = if dark { 0.65 } else { 0.55 };
        } else {
            shell = shell
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(rgb(SHELL_LEFT), 0.),
                    linear_color_stop(rgb(SHELL_RIGHT), 1.),
                ))
                .child(div().absolute().size_full().bg(linear_gradient(
                    180.,
                    linear_color_stop(rgb(SHELL_TOP), 0.1),
                    linear_color_stop(rgb(SHELL_TOP), 1.).opacity(0.),
                )));
        }
        let width = (viewport.width - frame.left - frame.right).as_f32();
        let countdown = self.extra.updates.seconds_left(Instant::now());
        if countdown.is_some() {
            self.start_countdown(cx);
            if !self.focus.is_focused(window) {
                window.focus(&self.focus, cx);
            }
        }
        shell
            .text_color(rgb(INK))
            .font_family(current().font())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .child(self.title_bar(window, cx))
            .child(self.main_panel(width, panel, cx))
            .child(self.footer(cx))
            .children(countdown.map(|seconds| self.update_dialog(seconds, cx)))
    }
}
