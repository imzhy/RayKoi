use super::*;

impl ThemeChoice {
    fn resolve(self, system: WindowAppearance) -> ThemeMode {
        match self {
            Self::System => system.into(),
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
        }
    }
}

impl Dashboard {
    pub(super) fn reload_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blocked = self.busy() || self.tun_enabled();
        let channel = self.store.data.update_channel.effective();
        let rules = self.store.data.rules.clone();
        let result = self.store.reload_settings(|next| {
            ensure!(
                !blocked || next.rules == rules,
                tr(
                    "连接切换期间或 TUN 开启时无法重新加载分流设置。",
                    "Cannot reload routes while switching connections or using TUN.",
                    "接続の切り替え中や TUN 使用中はルーティングを再読み込みできません。",
                    "연결 전환 중이거나 TUN을 사용 중이면 라우팅을 다시 불러올 수 없습니다.",
                )
            );
            Ok(())
        });
        match result {
            Ok(()) => {
                if channel != self.store.data.update_channel.effective() {
                    self.extra.updates.channel_changed();
                }
                self.bind(window, cx);
                self.notice(tr(
                    "配置已重新加载。",
                    "Settings reloaded.",
                    "設定を再読み込みしました。",
                    "설정을 다시 불러왔습니다.",
                ));
                if self.store.data.rules != rules {
                    self.apply_connection(self.state.proxy_mode());
                }
            }
            Err(e) => self.fail(e.to_string()),
        }
    }

    pub(super) fn tray_ready(&self) -> bool {
        self.store.data.minimize && self.tray.as_ref().is_some_and(Tray::available)
    }
    pub(super) fn log(&mut self, detail: Option<&str>) {
        let t = catalog::now() % 86400;
        let mut line = format!(
            "{:02}:{:02}:{:02}    {}",
            t / 3600,
            t / 60 % 60,
            t % 60,
            self.message
        );
        // Keep the original diagnostic without guessing its language from CJK characters.
        if let Some(detail) = detail
            && detail != self.message
        {
            line.push_str(" — ");
            line.push_str(detail);
        }
        self.extra.logs.push_front((line, self.error));
        self.extra.logs.truncate(200);
    }
    // Appearance notifications must not rebind inputs, move focus or save the
    // resolved color scheme over the user's preference.
    pub(super) fn refresh_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Windows tray broadcasts can arrive before the window updates its cache.
        #[cfg(windows)]
        let system = cx.window_appearance();
        #[cfg(not(windows))]
        let system = window.appearance();
        let mode = self.store.data.theme.resolve(system);
        if Theme::global(cx).is_dark() != mode.is_dark() {
            Theme::change(mode, Some(window), cx);
            cx.notify();
        }
        #[cfg(windows)]
        {
            // GPUI resets the native backdrop on a system theme change even
            // when the user explicitly selected a fixed application theme.
            let mica = mica::apply(window, mode.is_dark());
            if self.extra.mica != mica {
                self.extra.mica = mica;
                cx.notify();
            }
        }
    }

    fn preference_select<T: SelectItem<Value = T> + Copy + PartialEq + 'static>(
        &self,
        options: &[T],
        get: fn(&Catalog) -> T,
        set: fn(&mut Catalog, T),
        apply: fn(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SelectState<Vec<T>>> {
        let selected = options
            .iter()
            .position(|&item| item == get(&self.store.data));
        let select = cx
            .new(|cx| SelectState::new(options.to_vec(), selected.map(IndexPath::new), window, cx));
        cx.subscribe_in(
            &select,
            window,
            move |v, select, event: &SelectEvent<Vec<T>>, window, cx| {
                let SelectEvent::Confirm(Some(choice)) = event else {
                    return;
                };
                if *choice == get(&v.store.data) {
                    return;
                }
                let mut db = v.store.data.clone();
                set(&mut db, *choice);
                if v.commit(db) {
                    apply(v, window, cx);
                    v.notice(tr(
                        "偏好设置已保存。",
                        "Preferences saved.",
                        "設定を保存しました。",
                        "설정을 저장했습니다.",
                    ));
                } else {
                    select.update(cx, |s, cx| {
                        s.set_selected_value(&get(&v.store.data), window, cx)
                    });
                }
                window.focus(&v.focus, cx);
                cx.notify();
            },
        )
        .detach();
        select
    }

    pub(super) fn bind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            self.extra.wayland = HasWindowHandle::window_handle(window)
                .is_ok_and(|handle| matches!(handle.as_raw(), RawWindowHandle::Wayland(_)));
        }
        i18n::apply(self.store.data.language);
        self.refresh_theme(window, cx);
        self.extra.theme = Some(self.preference_select(
            &[ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark],
            |db| db.theme,
            |db, theme| db.theme = theme,
            Self::refresh_theme,
            window,
            cx,
        ));
        self.extra.language = Some(self.preference_select(
            &LanguageChoice::OPTIONS,
            |db| db.language,
            |db, language| db.language = language,
            Self::bind,
            window,
            cx,
        ));
        if crate::update::preview_label().is_none() {
            self.extra.update_channel = Some(self.preference_select(
                &[UpdateChannel::Stable, UpdateChannel::Preview],
                |db| db.update_channel,
                |db, channel| db.update_channel = channel,
                |v, _, _| v.extra.updates.channel_changed(),
                window,
                cx,
            ));
        }
        let db = &self.store.data;
        if let Some(t) = &self.tray {
            t.set_running(self.running());
        }
        let rules = &db.rules;
        let values = [
            self.extra.query.clone(),
            rules.direct.clone(),
            rules.proxy.clone(),
            rules.blocked.clone(),
            rules.dns.clone(),
            rules.internal_dns.clone(),
            self.extra.settings.query.clone(),
        ];
        let hints = [
            tr("搜索节点", "Search nodes", "ノードを検索", "노드 검색"),
            "nas.example, 10.20.0.0/16",
            "example.org, 2001:db8::/32",
            "ads.example",
            tr(
                "留空使用系统 DNS",
                "Blank for system DNS",
                "空欄でシステム DNS を使用",
                "비워 두면 시스템 DNS 사용",
            ),
            tr(
                "仅用于直连域名，例如 10.0.0.53",
                "For direct domains only, e.g. 10.0.0.53",
                "直接接続するドメインのみ（例 10.0.0.53）",
                "직접 연결 도메인 전용(예 10.0.0.53)",
            ),
            tr("搜索设置", "Search settings", "設定を検索", "설정 검색"),
        ];
        self.extra.fields = values
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(hints[i])
                        .default_value(s)
                })
            })
            .collect();
        cx.subscribe(
            &self.extra.fields[SEARCH],
            |v, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    v.extra.query = input.read(cx).value().to_string();
                    v.reindex();
                    v.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    v.pending_delete = None;
                    cx.notify();
                }
            },
        )
        .detach();
        cx.subscribe(
            &self.extra.fields[SETTINGS_SEARCH],
            |v, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let query = input.read(cx).value().to_string();
                    let settings = &mut v.extra.settings;
                    if settings.query != query {
                        settings.query = query;
                        settings.anchor = None;
                        settings.scroll.set_offset(Point::default());
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        self.extra.mode = rules.mode;
        self.extra.lan = rules.lan;
    }
    pub(super) fn reset_settings_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extra.settings.anchor = None;
        self.extra.settings.scroll.set_offset(Point::default());
        if !self.extra.settings.query.is_empty() {
            self.extra.settings.query.clear();
            self.extra.fields[SETTINGS_SEARCH]
                .update(cx, |field, cx| field.set_value("", window, cx));
        }
    }
    pub(super) fn screen(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_delete = None;
        self.extra.offset = 0;
        if screen == Screen::Preferences {
            self.reset_settings_search(window, cx);
        }
        self.extra.screen = screen;
        window.focus(&self.focus, cx);
        cx.notify();
    }
    fn value(&self, i: usize, cx: &App) -> String {
        self.extra.fields[i].read(cx).value().to_string()
    }
    pub(super) fn reindex(&mut self) {
        let db = &self.store.data;
        if let Some(run) = &self.extra.testing {
            run.cancel_if_stale(db);
        }
        let q = self.extra.query.trim().to_lowercase();
        let mut visible: Vec<_> = db
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                if !q.is_empty() {
                    let node = n.node();
                    let feed = n
                        .feed
                        .and_then(|id| db.feed(id))
                        .map(|s| s.name())
                        .unwrap_or_default();
                    if !format!(
                        "{} {} {} {} {feed}",
                        node.name,
                        node.address,
                        node.protocol(),
                        crate::engine::Core::for_node(&node).name()
                    )
                    .to_lowercase()
                    .contains(&q)
                    {
                        return None;
                    }
                }
                Some(i)
            })
            .collect();
        let score = |i: &usize| {
            self.extra
                .scores
                .get(&db.nodes[*i].id)
                .copied()
                .unwrap_or_default()
        };
        match self.extra.sort {
            1 => visible.sort_by_cached_key(|&i| db.nodes[i].node().name.to_lowercase()),
            2 => visible.sort_by_key(|i| score(i).latency.value().unwrap_or(u64::MAX)),
            3 => visible.sort_by_key(|i| std::cmp::Reverse(score(i).speed.value())),
            _ => {}
        }
        self.extra.visible = visible;
    }
    pub(super) fn add_links(&mut self, links: Vec<String>) -> Result<()> {
        let mut next = self.store.data.clone();
        let first = next.nodes.len();
        let count = next.manual(links);
        ensure!(
            count != 0,
            tr(
                "这些节点已经在列表里了",
                "These nodes are already saved.",
                "これらのノードは登録済みです。",
                "이미 목록에 있는 노드입니다.",
            )
        );
        if self.state == State::Idle {
            next.selected = Some(next.nodes[first].id);
        }
        if self.commit(next) {
            self.reveal();
            self.extra.screen = Screen::Library;
            use crate::i18n::{Language, current};
            self.notice(match current() {
                Language::Chinese => format!("已保存 {count} 个新节点。"),
                Language::English => format!("Saved {count} new nodes."),
                Language::Japanese => format!("新しいノードを {count} 件保存しました。"),
                Language::Korean => format!("새 노드 {count}개를 저장했습니다."),
            });
            self.start_selected();
        }
        Ok(())
    }
    pub(super) fn save_rules(&mut self, cx: &App) {
        if !self.can_edit_connection() {
            return;
        }
        let mut db = self.store.data.clone();
        db.rules = Rules {
            mode: self.extra.mode,
            lan: self.extra.lan,
            direct: self.value(DIRECT, cx),
            proxy: self.value(PROXY, cx),
            blocked: self.value(BLOCK, cx),
            dns: self.value(DNS, cx),
            internal_dns: self.value(INTERNAL, cx),
        };
        if let Err(err) = db.rules.verify() {
            self.fail_with(
                tr(
                    "请检查域名、IP、CIDR 和 DNS 设置。",
                    "Check the domains, IPs, CIDRs and DNS settings.",
                    "ドメイン、IP アドレス、CIDR、DNS 設定を確認してください。",
                    "도메인, IP 주소, CIDR 및 DNS 설정을 확인하세요.",
                ),
                err,
            );
            return;
        }
        let changed = self.store.data.rules != db.rules;
        if self.commit(db) {
            self.notice(tr(
                "分流设置已保存。",
                "Routing saved.",
                "ルーティング設定を保存しました。",
                "라우팅 설정을 저장했습니다.",
            ));
            if changed || self.state == State::Idle {
                self.apply_connection(self.state.proxy_mode());
            }
        }
    }
    pub(super) fn import_links(
        &mut self,
        job: impl FnOnce() -> Result<Vec<String>> + Send + 'static,
        failure: fn() -> &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.extra.importing {
            return;
        }
        self.extra.importing = true;
        self.notice(tr(
            "正在导入节点…",
            "Importing nodes…",
            "ノードをインポート中…",
            "노드 가져오는 중…",
        ));
        let task = cx.background_executor().spawn(async move { job() });
        cx.spawn(async move |this, cx| {
            let output = task.await;
            let _ = this.update(cx, |v, cx| {
                v.extra.importing = false;
                match output {
                    Ok(links) => {
                        if let Err(e) = v.add_links(links) {
                            v.fail(e.to_string());
                        }
                    }
                    Err(e) => v.fail_with(failure(), e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn import_file(&mut self, cx: &mut Context<Self>) {
        if self.extra.importing {
            return;
        }
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let selection = dialog.await;
            let _ = this.update(cx, |v, cx| {
                match selection {
                    Ok(Ok(Some(mut files))) => {
                        if let Some(path) = files.pop() {
                            v.import_links(
                                move || transfer::read(&path),
                                || {
                                    tr(
                                        "导入失败，请选择节点列表或二维码图片。",
                                        "Import failed. Choose a node list or QR image.",
                                        "インポートできません。ノード一覧か QR コード画像を選択してください。",
                                        "가져오지 못했습니다. 노드 목록 또는 QR 코드 이미지를 선택하세요.",
                                    )
                                },
                                cx,
                            );
                        }
                    }
                    Ok(Ok(None)) => return,
                    _ => v.fail(tr(
                        "无法打开文件选择器，请检查桌面门户",
                        "File dialog unavailable. Check your desktop portal.",
                        "ファイルを選択できません。デスクトップポータルを確認してください。",
                        "파일 선택 창을 열 수 없습니다. 데스크톱 포털을 확인하세요.",
                    )),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
