use super::*;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};

const SCROLL_GUTTER: f32 = 14.;
const CARD_INSET: f32 = 12.;

impl SelectItem for ThemeChoice {
    type Value = Self;

    fn value(&self) -> &Self {
        self
    }

    fn title(&self) -> SharedString {
        match self {
            Self::System => tr(
                "跟随系统",
                "Use system theme",
                "システム設定に従う",
                "시스템 설정 따르기",
            ),
            Self::Light => tr("浅色", "Light", "ライト", "라이트"),
            Self::Dark => tr("深色", "Dark", "ダーク", "다크"),
        }
        .into()
    }
}

impl SelectItem for LanguageChoice {
    type Value = Self;

    fn value(&self) -> &Self {
        self
    }

    fn title(&self) -> SharedString {
        self.label().into()
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let language = match self {
            Self::Fixed(lang) => *lang,
            Self::System => current(),
        };
        text(self.label(), 13., INK).font_family(language.font())
    }
}

fn dropdown<T: SelectItem<Value = T> + Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    state: &Entity<SelectState<Vec<T>>>,
) -> Div {
    let width = match current() {
        Language::Chinese => 138.,
        Language::English => 182.,
        Language::Japanese | Language::Korean => 160.,
    };
    div().flex_none().w(px(width)).h(px(32.)).child(
        Select::new(state)
            .id(id)
            .accessibility_label(label)
            .w_full()
            .h(px(32.))
            .rounded(px(6.))
            .border_color(rgb(EDGE))
            .bg(rgb(SURFACE))
            .text_color(rgb(INK))
            .text_size(px(13.))
            .font_family(current().font()),
    )
}

enum Control {
    Theme,
    Language,
    Toggle(Toggle, bool),
    Keys(&'static [&'static str]),
    Config,
    Manual,
}

#[derive(Clone, Copy)]
enum Toggle {
    Login,
    Tray,
    SystemProxy,
    Tun,
}

struct Setting {
    icon: AnyElement,
    title: &'static str,
    description: &'static str,
    control: Control,
}

impl Setting {
    fn new(
        icon: impl IntoElement,
        title: &'static str,
        description: &'static str,
        control: Control,
    ) -> Self {
        Self {
            icon: icon.into_any_element(),
            title,
            description,
            control,
        }
    }

    fn matches(&self, query: &str) -> bool {
        self.title.to_lowercase().contains(query)
            || self.description.to_lowercase().contains(query)
            || match self.control {
                Control::Keys(keys) => keys
                    .join(" ")
                    .to_lowercase()
                    .contains(&query.replace('+', " ")),
                Control::Language => LanguageChoice::OPTIONS
                    .iter()
                    .any(|lang| lang.label().to_lowercase().contains(query)),
                _ => false,
            }
    }
}

struct Section {
    title: &'static str,
    icon: AnyElement,
    items: Vec<Setting>,
}

fn power(size: f32, color: Tone) -> Svg {
    svg()
        .data(include_bytes!("../power.svg"))
        .size(px(size))
        .text_color(rgb(color))
}

fn keyboard(size: f32, color: Tone) -> Svg {
    svg()
        .data(include_bytes!("../keyboard.svg"))
        .size(px(size))
        .text_color(rgb(color))
}

fn card_fill() -> Rgba {
    if DARK.get() {
        rgba(0x35373ce0)
    } else {
        rgba(0xffffff96)
    }
}

fn outline() -> Rgba {
    if DARK.get() {
        rgba(0xffffff13)
    } else {
        rgba(0x00000017)
    }
}

fn keycap(label: &'static str) -> Div {
    row()
        .flex_none()
        .justify_center()
        .min_w(px(26.))
        .h(px(24.))
        .px(px(7.))
        .rounded(px(4.))
        .border_1()
        .border_b(px(2.))
        .border_color(rgb(EDGE))
        .bg(rgb(SURFACE))
        .child(text(label, 12., INK))
}

fn toggle_switch(on: bool) -> Div {
    let track = row()
        .flex_none()
        .w(px(40.))
        .h(px(20.))
        .px(px(3.))
        .rounded_full()
        .border_1();
    let (label, track, knob) = if on {
        (
            tr("开", "On", "オン", "켜짐"),
            track
                .bg(rgb(ACCENT))
                .border_color(rgb(ACCENT))
                .justify_end(),
            SURFACE,
        )
    } else {
        (
            tr("关", "Off", "オフ", "꺼짐"),
            track.border_color(rgb(MUTED)),
            MUTED,
        )
    };
    row()
        .flex_none()
        .gap(px(9.))
        .child(text(label, 13., MUTED))
        .child(track.child(div().size(px(12.)).rounded_full().bg(rgb(knob))))
}

impl Dashboard {
    fn settings_sections(&self) -> [Section; 5] {
        let tray_hint = tr(
            "仅在托盘可用时生效，关闭窗口仍会退出。",
            "Requires a system tray. Closing the window still quits RayKoi.",
            "トレイが使える場合のみ有効です。ウィンドウを閉じると RayKoi は終了します。",
            "시스템 트레이가 있을 때만 작동합니다. 창을 닫으면 RayKoi가 종료됩니다.",
        );
        #[cfg(target_os = "linux")]
        let tray_hint = if self.extra.wayland {
            tr(
                "用于 RayKoi 的最小化按钮，托盘可用时生效。",
                "Applies to RayKoi’s minimize button when a tray is available.",
                "トレイが使える場合、RayKoi の最小化ボタンを押すとトレイに格納されます。",
                "트레이를 사용할 수 있을 때 RayKoi의 최소화 버튼에 적용됩니다.",
            )
        } else {
            tray_hint
        };

        [
            Section {
                title: tr("语言与外观", "Language & UI", "言語と外観", "언어 및 모양"),
                icon: glyph(IconName::Globe, 16., MUTED).into_any_element(),
                items: vec![
                    Setting::new(
                        glyph(IconName::Palette, 19., INK),
                        tr("主题", "Theme", "テーマ", "테마"),
                        tr(
                            "使用浅色、深色或跟随系统自动切换。",
                            "Light, dark, or system default.",
                            "ライト、ダーク、または自動切替。",
                            "라이트, 다크 또는 시스템 설정을 선택합니다.",
                        ),
                        Control::Theme,
                    ),
                    Setting::new(
                        glyph(IconName::Globe, 19., INK),
                        tr("显示语言", "Language", "表示言語", "표시 언어"),
                        tr(
                            "用于 RayKoi 界面和托盘菜单。",
                            "Used in RayKoi and its tray menu.",
                            "画面とトレイメニューに適用します。",
                            "화면과 트레이 메뉴에 적용됩니다.",
                        ),
                        Control::Language,
                    ),
                ],
            },
            Section {
                title: tr(
                    "启动与托盘",
                    "Startup & tray",
                    "起動とトレイ",
                    "시작 및 트레이",
                ),
                icon: power(16., MUTED).into_any_element(),
                items: vec![
                    Setting::new(
                        power(19., INK),
                        tr(
                            "登录时启动",
                            "Start at login",
                            "ログイン時に起動",
                            "로그인 시 시작",
                        ),
                        tr(
                            "登录后打开 RayKoi，自动连接上次选中的节点。",
                            "Open RayKoi and connect to the last selected node.",
                            "ログイン時に RayKoi を開き、前回のノードに接続します。",
                            "로그인 시 RayKoi를 열고 마지막으로 선택한 노드에 연결합니다.",
                        ),
                        Control::Toggle(Toggle::Login, self.extra.autostart),
                    ),
                    Setting::new(
                        glyph(IconName::PanelBottom, 19., INK),
                        tr(
                            "最小化到托盘",
                            "Minimize to tray",
                            "トレイに最小化",
                            "트레이로 최소화",
                        ),
                        tray_hint,
                        Control::Toggle(Toggle::Tray, self.store.data.minimize),
                    ),
                ],
            },
            Section {
                title: tr("网络", "Network", "ネットワーク", "네트워크"),
                icon: glyph(IconName::Network, 16., MUTED).into_any_element(),
                items: vec![
                    Setting::new(
                        glyph(IconName::Network, 19., INK),
                        tr(
                            "系统代理",
                            "System proxy",
                            "システムプロキシ",
                            "시스템 프록시",
                        ),
                        if self.proxy_supported {
                            tr(
                                "手动开启后，切换节点时保持开启。关闭后本地代理继续运行。",
                                "Stays on across node changes. Turning it off keeps the local proxy running.",
                                "ノードを変更しても有効です。オフにしてもローカルプロキシは稼働します。",
                                "노드를 바꿔도 유지됩니다. 꺼도 로컬 프록시는 계속 실행됩니다.",
                            )
                        } else {
                            tr(
                                "当前桌面不支持自动切换，请在应用中手动设置代理。",
                                "Set the proxy in each app on this desktop.",
                                "この環境では各アプリでプロキシを設定してください。",
                                "이 환경에서는 앱별로 프록시를 직접 설정하세요.",
                            )
                        },
                        if self.proxy_supported {
                            Control::Toggle(Toggle::SystemProxy, self.system_proxy_enabled())
                        } else {
                            Control::Manual
                        },
                    ),
                    Setting::new(
                        glyph(IconName::Cpu, 19., INK),
                        tr(
                            "TUN 虚拟网卡",
                            "TUN adapter",
                            "TUN 仮想アダプター",
                            "TUN 가상 어댑터",
                        ),
                        tr(
                            "需先关闭系统代理。开启时请求管理员权限，仅本次运行有效。",
                            "Turn off system proxy first. Requires elevation and applies to this session only.",
                            "先にシステムプロキシをオフにしてください。今回のみ有効で、管理者権限が必要です。",
                            "먼저 시스템 프록시를 끄세요. 관리자 권한이 필요하며 이번 세션에만 적용됩니다.",
                        ),
                        Control::Toggle(Toggle::Tun, self.extra.tun),
                    ),
                ],
            },
            Section {
                title: tr("快捷键", "Shortcuts", "ショートカット", "단축키"),
                icon: keyboard(16., MUTED).into_any_element(),
                items: vec![
                    Setting::new(
                        glyph(IconName::Search, 19., INK),
                        tr(
                            "搜索节点或设置",
                            "Search nodes or settings",
                            "ノードや設定を検索",
                            "노드 또는 설정 검색",
                        ),
                        "",
                        Control::Keys(&["Ctrl", "F"]),
                    ),
                    Setting::new(
                        glyph(IconName::Copy, 19., INK),
                        tr(
                            "粘贴节点或订阅",
                            "Paste nodes or subscriptions",
                            "ノードや購読を貼り付け",
                            "노드 또는 구독 붙여넣기",
                        ),
                        "",
                        Control::Keys(&["Ctrl", "V"]),
                    ),
                    Setting::new(
                        glyph(IconName::BookOpen, 19., INK),
                        tr(
                            "滚动节点或订阅列表",
                            "Scroll nodes or feeds",
                            "ノード・購読一覧をスクロール",
                            "노드 또는 구독 목록 스크롤",
                        ),
                        "",
                        Control::Keys(&["Page Up", "Page Down"]),
                    ),
                ],
            },
            Section {
                title: tr("配置文件", "Configuration", "設定ファイル", "설정 파일"),
                icon: glyph(IconName::FileText, 16., MUTED).into_any_element(),
                items: vec![Setting::new(
                    glyph(IconName::FileText, 19., INK),
                    "settings.json",
                    tr(
                        "直接编辑配置文件，保存后重新加载。",
                        "Edit the file, save it, then reload.",
                        "ファイルを編集して保存し、再読み込みします。",
                        "파일을 편집하고 저장한 다음 다시 불러오세요.",
                    ),
                    Control::Config,
                )],
            },
        ]
    }

    fn change_setting(&mut self, toggle: Toggle, on: bool) {
        match toggle {
            Toggle::SystemProxy => self.toggle_system_proxy(),
            Toggle::Login => match autostart::set(!on) {
                Ok(()) => {
                    self.extra.autostart = autostart::enabled();
                    self.notice(tr(
                        "已更新登录启动项",
                        "Login preference updated.",
                        "ログイン時の起動設定を更新しました。",
                        "로그인 시 시작 설정을 변경했습니다.",
                    ));
                }
                Err(e) => self.fail_with(
                    tr(
                        "无法更新登录启动项。",
                        "Could not update the login preference.",
                        "ログイン時の起動設定を更新できませんでした。",
                        "로그인 시 시작 설정을 변경할 수 없습니다.",
                    ),
                    e,
                ),
            },
            Toggle::Tun => self.toggle_tun(),
            Toggle::Tray => {
                let mut db = self.store.data.clone();
                db.minimize = !on;
                if self.commit(db) {
                    self.notice(tr(
                        "偏好设置已保存。",
                        "Preferences saved.",
                        "設定を保存しました。",
                        "설정을 저장했습니다.",
                    ));
                }
            }
        }
    }

    fn setting_card(&self, item: Setting, card_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let mut info = column()
            .flex_1()
            .min_w(px(0.))
            .gap(px(1.))
            .child(text(item.title, 14., INK).whitespace_normal());
        if !item.description.is_empty() {
            info = info.child(text(item.description, 12., MUTED).whitespace_normal());
        }
        let labels = row()
            .min_w(px(0.))
            .gap(px(10.))
            .child(div().flex_none().size(px(19.)).child(item.icon))
            .child(info);
        let stacked = card_width < 430. && matches!(item.control, Control::Config);
        let card = if stacked {
            column().items_end().child(labels.w_full())
        } else {
            row().child(labels.flex_1())
        };
        let card = card
            .w_full()
            .flex_none()
            .min_h(px(64.))
            .px(px(14.))
            .py(px(8.))
            .gap(px(10.))
            .bg(card_fill())
            .border_1()
            .border_color(outline())
            .rounded(px(7.));
        let card = match item.control {
            Control::Theme => card.children(
                self.extra
                    .theme
                    .as_ref()
                    .map(|state| dropdown("theme", item.title, state)),
            ),
            Control::Language => card.children(
                self.extra
                    .language
                    .as_ref()
                    .map(|state| dropdown("language", item.title, state)),
            ),
            Control::Toggle(toggle, on) => {
                let mut card = card
                    .id(("switch", toggle as usize))
                    .role(Role::Switch)
                    .aria_label(item.title)
                    .aria_description(item.description)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(if DARK.get() {
                            rgba(0x404248e0)
                        } else {
                            rgba(0xffffffda)
                        })
                    })
                    .child(toggle_switch(on))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.change_setting(toggle, on);
                        cx.notify();
                    }));
                if matches!(toggle, Toggle::Tun) {
                    let tip = tr(
                        "TUN 保留系统 DNS 和局域网路由。详情见 docs/tun.md。",
                        "TUN retains system DNS and local routes. See docs/tun.md.",
                        "TUN はシステム DNS と LAN の経路を維持します。詳しくは docs/tun.md を参照してください。",
                        "TUN은 시스템 DNS와 로컬 네트워크 경로를 유지합니다. 자세한 내용은 docs/tun.md를 참고하세요.",
                    );
                    card = card.tooltip(move |w, cx| Tooltip::new(tip).build(w, cx));
                }
                return card.into_any_element();
            }
            Control::Manual => card.child(text(tr("手动", "Manual", "手動", "수동"), 13., MUTED)),
            Control::Keys(keys) => card.child(
                row()
                    .flex_none()
                    .gap(px(5.))
                    .children(keys.iter().copied().map(keycap)),
            ),
            Control::Config => card.child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(pages::action(
                        "edit-config",
                        tr(
                            "打开配置文件",
                            "Open config",
                            "ファイルを開く",
                            "설정 파일 열기",
                        ),
                        false,
                        cx,
                        |v, _, cx| cx.open_with_system(&v.store.settings_path()),
                    ))
                    .child(pages::action(
                        "reload-config",
                        tr("重新加载", "Reload", "再読み込み", "새로고침"),
                        false,
                        cx,
                        Self::reload_settings,
                    )),
            ),
        };
        card.into_any_element()
    }

    fn clear_settings_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.extra.settings.query.is_empty() {
            self.reset_settings_search(window, cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn settings_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if e.is_held {
            return;
        }
        match e.keystroke.key.as_str() {
            "f" if e.keystroke.modifiers.control => {
                window.focus(
                    &self.extra.fields[SETTINGS_SEARCH].read(cx).focus_handle(cx),
                    cx,
                );
            }
            "escape" => self.clear_settings_search(window, cx),
            _ => {}
        }
    }

    fn settings_nav_item(
        &self,
        index: usize,
        title: &'static str,
        icon: AnyElement,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        navigation_row(("category", index), title, selected)
            .px(px(10.))
            .gap(px(8.))
            .child(icon)
            .child(text(title, 13., INK))
            .on_click(cx.listener(move |v, _, w, cx| {
                v.clear_settings_search(w, cx);
                v.extra.settings.anchor = Some(index);
                v.extra.settings.scroll.scroll_to_top_of_item(index);
            }))
    }

    pub(super) fn preferences(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let menu_width = (width * 0.26).clamp(164., 202.);
        let card_width = width - menu_width - CARD_INSET - SCROLL_GUTTER;
        let settings = &self.extra.settings;
        let query = settings.query.trim().to_lowercase();
        let sections = self.settings_sections();
        let scroll = &settings.scroll;
        let active = settings.anchor.unwrap_or_else(|| {
            if scroll.max_offset().y > px(0.)
                && -scroll.offset().y >= scroll.max_offset().y - px(1.)
            {
                sections.len() - 1
            } else {
                scroll.top_item()
            }
        });
        let mut menu = column()
            .w(px(menu_width))
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(outline())
            .px(px(10.))
            .py(px(14.))
            .gap(px(2.))
            .child(
                div().h(px(32.)).mb(px(6.)).child(
                    Input::new(&self.extra.fields[SETTINGS_SEARCH])
                        .prefix(glyph(IconName::Search, 14., MUTED))
                        .h(px(32.))
                        .text_size(px(13.))
                        .cleanable(true),
                ),
            );
        let mut content = column()
            .size_full()
            .pl(px(CARD_INSET))
            .pr(px(SCROLL_GUTTER))
            .id("settings-scroll")
            .overflow_y_scroll()
            .track_scroll(scroll)
            .on_scroll(cx.listener(|v, _, _, cx| {
                v.extra.settings.anchor = None;
                cx.notify();
            }));

        let mut found = false;
        for (index, mut section) in sections.into_iter().enumerate() {
            menu = menu.child(self.settings_nav_item(
                index,
                section.title,
                section.icon,
                query.is_empty() && active == index,
                cx,
            ));
            if !query.is_empty() && !section.title.to_lowercase().contains(&query) {
                section.items.retain(|item| item.matches(&query));
            }
            if section.items.is_empty() {
                continue;
            }
            found = true;
            content = content.child(
                column()
                    .w_full()
                    .flex_none()
                    .pb(px(14.))
                    .child(row().h(px(38.)).child(bold(section.title, 14., INK)))
                    .child(
                        column().w_full().gap(px(6.)).children(
                            section
                                .items
                                .into_iter()
                                .map(|item| self.setting_card(item, card_width, cx)),
                        ),
                    ),
            );
        }
        if !found {
            content = content.child(
                column()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(glyph(IconName::Search, 28., MUTED))
                    .child(text(
                        tr(
                            "没有找到匹配的设置",
                            "No matching settings",
                            "一致する設定はありません",
                            "일치하는 설정이 없습니다",
                        ),
                        14.,
                        INK,
                    ))
                    .child(pages::action(
                        "clear-settings",
                        tr("清除搜索", "Clear search", "検索をクリア", "검색 지우기"),
                        false,
                        cx,
                        Self::clear_settings_search,
                    )),
            );
        }
        use crate::engine::Core;
        let missing: Vec<_> = [Core::Xray, Core::SingBox]
            .into_iter()
            .filter(|core| core.resolve().is_err())
            .map(Core::name)
            .collect();
        menu = menu
            .child(div().flex_1())
            .child(text(concat!("RayKoi ", env!("CARGO_PKG_VERSION")), 11., MUTED).ml(px(5.)));
        let core = if missing.is_empty() {
            text("Xray · sing-box", 11., MUTED)
        } else {
            let label = tr(
                "找不到内核",
                "Missing core",
                "見つからないコア",
                "누락된 코어",
            );
            text(format!("{label} · {}", missing.join(", ")), 11., DANGER)
        };
        menu = menu.child(core.ml(px(5.)).whitespace_normal());
        row().w_full().flex_1().min_h(px(0.)).child(menu).child(
            column()
                .relative()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .pt(px(8.))
                .child(content)
                // The scrollbar consumes mouse presses before they bubble.
                .capture_any_mouse_down(cx.listener(|v, event: &MouseDownEvent, _, _| {
                    let settings = &mut v.extra.settings;
                    if event.position.x >= settings.scroll.bounds().right() - px(SCROLL_GUTTER) {
                        settings.anchor = None;
                    }
                }))
                .child(
                    Scrollbar::vertical(scroll)
                        .mode(ScrollbarMode::Always)
                        .styles(|s| {
                            s.track(|t| t.bg(transparent_black()))
                                .thumb(|t| t.width(px(3.)).bg(rgb(FAINT).opacity(0.6)))
                                .thumb_hover(|t| t.width(px(6.)).bg(rgb(MUTED)))
                        }),
                ),
        )
    }
}
