use super::*;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};

const TOOLBAR: f32 = 60.;
const COLUMNS: f32 = 32.;
const ROW: f32 = 46.;
const FOOTER: f32 = 48.;
const LATENCY: f32 = 70.;
const SPEED: f32 = 96.;
const TEST: f32 = 48.;

struct Columns {
    protocol: f32,
    source: f32,
    updated: f32,
}

impl Columns {
    fn new(width: f32) -> Self {
        Self {
            protocol: if width < 660. {
                0.
            } else {
                (width * 0.13).min(180.)
            },
            source: (width * 0.13).clamp(76., 210.),
            updated: if current() == Language::English {
                120.
            } else {
                100.
            },
        }
    }
}

fn shortcut(key: &'static str) -> Div {
    mono(key, 12., MUTED)
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(rgb(SUBTLE))
        .border_1()
        .border_color(rgb(LINE))
}

fn import_action(icon: IconName, name: &'static str) -> Div {
    row()
        .h(px(44.))
        .w_full()
        .border_b_1()
        .border_color(rgb(RULE))
        .px(px(10.))
        .gap(px(12.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SUBTLE)))
        .child(glyph(icon, 17., ACCENT))
        .child(text(name, 14., INK))
        .child(div().flex_1())
}

fn measurement(reading: probe::Reading, kind: Kind, testing: bool) -> Div {
    if testing {
        return text(
            tr("测试中…", "Testing…", "測定中…", "측정 중…"),
            12.,
            ACCENT,
        );
    }
    match reading {
        probe::Reading::Untested => text("—", 12., FAINT),
        probe::Reading::Failed => text(tr("失败", "Failed", "失敗", "실패"), 12., DANGER),
        probe::Reading::Value(value) => match kind {
            Kind::Latency => mono(format!("{value} ms"), 12., INK),
            Kind::Download => mono(format!("{}/s", bytes(value)), 12., INK),
        },
    }
}

impl Dashboard {
    pub(super) fn library(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let mut page = column().flex_1().min_h(px(0.)).w_full();
        if self.total() == 0 {
            page = if !self.feeds && self.extra.query.is_empty() {
                page.child(self.first_run(cx))
            } else {
                page.child(self.toolbar(cx)).child(self.no_results(cx))
            };
            if !self.feeds && self.extra.testing.is_some() {
                page = page.child(self.library_footer(cx));
            }
            return page.into_any_element();
        }
        let columns = Columns::new(width);
        let headings = self.headings(&columns, cx);
        let list = uniform_list(
            "library",
            self.total(),
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                range.map(|i| v.entry(i, &columns, cx)).collect()
            }),
        )
        .track_scroll(&self.list_scroll)
        .size_full();
        page.child(self.toolbar(cx))
            .child(headings)
            .child(
                column()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(list)
                    .child(Scrollbar::vertical(&self.list_scroll).mode(ScrollbarMode::Always)),
            )
            .child(self.library_footer(cx))
            .into_any_element()
    }

    fn first_run(&self, cx: &mut Context<Self>) -> Div {
        column()
            .flex_1()
            .justify_center()
            .items_center()
            .pb(px(44.))
            .child(
                column()
                    .w(px(360.))
                    .child(
                        bold(
                            tr("添加节点", "Add nodes", "ノードを追加", "노드 추가"),
                            22.,
                            INK,
                        )
                        .pl(px(10.)),
                    )
                    .child(
                        text(
                            tr(
                                "VLESS、VMess、Trojan、Shadowsocks、TUIC、Hysteria2",
                                "VLESS, VMess, Trojan, Shadowsocks, TUIC, Hysteria2",
                                "VLESS、VMess、Trojan、Shadowsocks、TUIC、Hysteria2",
                                "VLESS, VMess, Trojan, Shadowsocks, TUIC, Hysteria2",
                            ),
                            13.,
                            MUTED,
                        )
                        .pl(px(10.))
                        .whitespace_normal()
                        .mt(px(6.))
                        .mb(px(22.)),
                    )
                    .child(
                        import_action(
                            IconName::Copy,
                            tr(
                                "粘贴链接或二维码",
                                "Paste links or a QR image",
                                "リンクか QR コードを貼り付け",
                                "링크 또는 QR 코드 붙여넣기",
                            ),
                        )
                        .id("paste")
                        .child(shortcut("Ctrl + V"))
                        .on_click(cx.listener(|v, _, _, cx| v.paste(cx))),
                    )
                    .child(
                        import_action(
                            IconName::Inbox,
                            tr(
                                "添加订阅",
                                "Add a subscription",
                                "サブスクリプションを追加",
                                "구독 추가",
                            ),
                        )
                        .id("new-feed")
                        .child(glyph(IconName::ChevronRight, 15., MUTED))
                        .on_click(cx.listener(|v, _, w, cx| {
                            v.toggle_tab(true);
                            v.screen(Screen::Library, w, cx);
                        })),
                    )
                    .child(
                        import_action(
                            IconName::FolderOpen,
                            tr(
                                "从文件导入…",
                                "Import from file…",
                                "ファイルからインポート…",
                                "파일에서 가져오기…",
                            ),
                        )
                        .id("open")
                        .child(glyph(IconName::ChevronRight, 15., MUTED))
                        .on_click(cx.listener(|v, _, _, cx| v.import_file(cx))),
                    ),
            )
    }

    fn no_results(&self, cx: &mut Context<Self>) -> Div {
        let body = column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .pb(px(64.));
        if self.feeds {
            body.child(glyph(IconName::Inbox, 32., FAINT))
                .child(bold(
                    tr(
                        "还没有订阅",
                        "No subscriptions",
                        "サブスクリプションがありません",
                        "구독이 없습니다",
                    ),
                    16.,
                    INK,
                ))
                .child(text(
                    tr(
                        "复制 HTTPS 订阅地址后按 Ctrl + V 粘贴。",
                        "Copy an HTTPS feed URL and press Ctrl + V.",
                        "購読先の HTTPS URL をコピーし、Ctrl + V で貼り付けてください。",
                        "HTTPS 구독 주소를 복사한 후 Ctrl + V로 붙여넣으세요.",
                    ),
                    13.,
                    MUTED,
                ))
        } else {
            body.child(glyph(IconName::Search, 30., FAINT))
                .child(bold(
                    tr(
                        "没有匹配的节点",
                        "No matching nodes",
                        "一致するノードがありません",
                        "일치하는 노드가 없습니다",
                    ),
                    16.,
                    INK,
                ))
                .child(
                    button(
                        tr("清空搜索", "Clear search", "検索をクリア", "검색어 지우기"),
                        false,
                    )
                    .id("reset-filter")
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.extra.fields[SEARCH].update(cx, |field, cx| field.set_value("", w, cx));
                        w.focus(&v.focus, cx);
                    })),
                )
        }
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let mut toolbar = row()
            .h(px(TOOLBAR))
            .flex_none()
            .w_full()
            .gap(px(10.))
            .px(px(24.))
            .child(bold(
                if self.feeds {
                    tr("订阅", "Feeds", "購読", "구독")
                } else {
                    tr("节点", "Nodes", "ノード", "노드")
                },
                20.,
                INK,
            ));
        if self.feeds {
            let auto = self.store.data.auto_refresh;
            toolbar = toolbar.child(div().flex_1()).child(
                quiet()
                    .px(px(6.))
                    .id("auto-refresh")
                    .child(switch(auto))
                    .child(text(
                        tr("每 6 小时", "Every 6h", "6時間ごと", "6시간마다"),
                        12.,
                        MUTED,
                    ))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let mut next = v.store.data.clone();
                        next.auto_refresh = !next.auto_refresh;
                        if v.commit(next) {
                            v.notice(if v.store.data.auto_refresh {
                                tr(
                                    "客户端运行期间每 6 小时检查订阅。",
                                    "Refresh every six hours while RayKoi is open.",
                                    "RayKoi の起動中は6時間ごとに購読先の更新を確認します。",
                                    "RayKoi 실행 중에는 6시간마다 구독 업데이트를 확인합니다.",
                                )
                            } else {
                                tr(
                                    "已关闭自动更新。",
                                    "Auto-refresh disabled.",
                                    "自動更新をオフにしました。",
                                    "자동 업데이트를 껐습니다.",
                                )
                            });
                            v.refresh_due(cx);
                        }
                        cx.notify();
                    })),
            );
            if !self.store.data.feeds.is_empty() {
                toolbar = toolbar.child(
                    button_base(false)
                        .id("refresh-all")
                        .child(glyph(IconName::RefreshCw, 14., MUTED))
                        .child(text(
                            if self.fetching {
                                tr("更新中…", "Updating…", "更新中…", "업데이트 중…")
                            } else {
                                tr("全部更新", "Refresh all", "すべて更新", "전체 업데이트")
                            },
                            13.,
                            INK,
                        ))
                        .on_click(cx.listener(|v, _, _, cx| {
                            let urls = v.store.data.feeds.iter().map(|f| f.url.clone()).collect();
                            v.download(urls, cx);
                        })),
                );
            }
        } else {
            toolbar = toolbar
                .child(
                    div().w(px(242.)).min_w(px(0.)).ml(px(10.)).child(
                        Input::new(&self.extra.fields[SEARCH])
                            .prefix(glyph(IconName::Search, 14., MUTED))
                            .h(px(30.))
                            .cleanable(true),
                    ),
                )
                .child(div().flex_1())
                .child(
                    button_base(false)
                        .id("open")
                        .child(glyph(IconName::FolderOpen, 15., MUTED))
                        .child(text(
                            tr("导入文件", "Import file", "ファイルを開く", "파일 가져오기"),
                            13.,
                            INK,
                        ))
                        .on_click(cx.listener(|v, _, _, cx| v.import_file(cx))),
                );
        }
        toolbar.child(
            button_base(false)
                .id("paste")
                .child(glyph(IconName::Plus, 15., INK))
                .child(text(
                    if self.feeds {
                        tr(
                            "粘贴订阅",
                            "Paste feed",
                            "購読先を貼り付け",
                            "구독 주소 붙여넣기",
                        )
                    } else {
                        tr(
                            "粘贴节点",
                            "Paste nodes",
                            "ノードを貼り付け",
                            "노드 붙여넣기",
                        )
                    },
                    13.,
                    INK,
                ))
                .tooltip(|w, cx| Tooltip::new("Ctrl + V").build(w, cx))
                .on_click(cx.listener(|v, _, _, cx| v.paste(cx))),
        )
    }

    fn sort_header(
        &self,
        label: &'static str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.extra.sort == index;
        let mut control = row().h(px(26.)).gap(px(2.)).cursor_pointer().child(text(
            label,
            12.,
            if active { ACCENT } else { MUTED },
        ));
        if active {
            control = control.child(glyph(
                if index == 3 {
                    IconName::ArrowDown
                } else {
                    IconName::ArrowUp
                },
                12.,
                ACCENT,
            ));
        } else if index == 1 {
            control = control.child(glyph(IconName::ChevronsUpDown, 12., FAINT));
        }
        control
            .id(("sort", index))
            .tooltip(move |w, cx| {
                Tooltip::new(if active {
                    tr(
                        "恢复默认顺序",
                        "Restore default order",
                        "既定の順序に戻す",
                        "기본 순서로 되돌리기",
                    )
                } else {
                    tr(
                        "点击排序",
                        "Click to sort",
                        "クリックして並べ替え",
                        "클릭하여 정렬",
                    )
                })
                .build(w, cx)
            })
            .on_click(cx.listener(move |v, _, _, cx| {
                v.extra.sort = if active { 0 } else { index };
                v.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
                v.pending_delete = None;
                v.reindex();
                cx.notify();
            }))
    }

    fn headings(&self, cols: &Columns, cx: &mut Context<Self>) -> Div {
        let mut head = row()
            .flex_none()
            .h(px(COLUMNS))
            .px(px(24.))
            .border_y_1()
            .border_color(rgb(LINE))
            .bg(rgb(SUBTLE));
        if self.feeds {
            head = head
                .child(text(tr("订阅来源", "Source", "購読先", "구독 출처"), 12., MUTED).flex_1())
                .child(
                    text(tr("节点数", "Nodes", "ノード数", "노드 수"), 12., MUTED)
                        .w(px(cols.source)),
                )
                .child(
                    text(
                        tr("上次更新", "Updated", "最終更新", "마지막 업데이트"),
                        12.,
                        MUTED,
                    )
                    .w(px(cols.updated)),
                );
        } else {
            head = head.child(row().flex_1().child(self.sort_header(
                tr("名称", "Name", "名前", "이름"),
                1,
                cx,
            )));
            if cols.protocol > 0. {
                head = head.child(
                    text(tr("协议", "Protocol", "プロトコル", "프로토콜"), 12., MUTED)
                        .w(px(cols.protocol)),
                );
            }
            head = head
                .child(text(tr("来源", "Source", "追加元", "출처"), 12., MUTED).w(px(cols.source)))
                .child(row().w(px(LATENCY)).child(self.sort_header(
                    tr("延迟", "Latency", "遅延", "지연"),
                    2,
                    cx,
                )))
                .child(row().w(px(SPEED)).child(self.sort_header(
                    tr("速度", "Speed", "速度", "속도"),
                    3,
                    cx,
                )));
        }
        head.child(
            text(tr("操作", "Actions", "操作", "작업"), 12., MUTED)
                .w(px(if self.feeds { 120. } else { 120. + TEST }))
                .text_center(),
        )
    }

    fn entry(&self, index: usize, cols: &Columns, cx: &mut Context<Self>) -> Div {
        let db = &self.store.data;
        let mut item = row()
            .flex_none()
            .w_full()
            .h(px(ROW))
            .px(px(24.))
            .border_b_1()
            .border_color(rgb(RULE));
        let id;
        let mut selected = false;
        if self.feeds {
            let f = &db.feeds[index];
            id = f.id;
            let count = db.nodes.iter().filter(|n| n.feed == Some(id)).count();
            let min = catalog::now().saturating_sub(f.updated) / 60;
            let age = match min {
                0 => tr("刚刚", "Now", "たった今", "방금").into(),
                1..60 => format!("{min}{}", tr(" 分钟前", " min ago", "分前", "분 전")),
                60..1440 => format!(
                    "{}{}",
                    min / 60,
                    tr(" 小时前", " h ago", "時間前", "시간 전")
                ),
                _ => format!("{}{}", min / 1440, tr(" 天前", " d ago", "日前", "일 전")),
            };
            let host = f.name();
            item = item
                .child(
                    column()
                        .flex_1()
                        .min_w(px(0.))
                        .pr(px(10.))
                        .id(("host", id))
                        .child(bold(host.clone(), 13., INK).truncate())
                        .child(mono(format!("#{id}"), 12., MUTED))
                        .tooltip(move |w, cx| Tooltip::new(host.clone()).build(w, cx)),
                )
                .child(mono(count.to_string(), 13., INK).w(px(cols.source)))
                .child(text(age, 13., MUTED).w(px(cols.updated)));
        } else {
            let entry = &db.nodes[self.extra.visible[index]];
            id = entry.id;
            selected = db.selected == Some(id) && !self.active_changed();
            let n = entry.node();
            let source = entry
                .feed
                .and_then(|id| db.feed(id))
                .map(|f| f.name())
                .unwrap_or_else(|| tr("手动导入", "Manual", "手動追加", "수동 추가").to_owned());
            let protocol = n.label();
            let host = format!("{}:{}", n.address, n.port);
            let core = crate::engine::Core::for_node(&n).name();
            let details = format!("{}  ·  {host}  ·  {protocol}  ·  {core}", n.name);
            let address = if cols.protocol == 0. {
                format!(
                    "{}  ·  {host}",
                    protocol.split(" / ").next().unwrap_or_default()
                )
            } else {
                host
            };
            let mut name = column()
                .flex_1()
                .min_w(px(0.))
                .pr(px(12.))
                .id(("node", id))
                .child(bold(n.name, 13., if selected { ACCENT } else { INK }).truncate())
                .child(text(address, 12., MUTED).truncate())
                .tooltip(move |w, cx| Tooltip::new(details.clone()).build(w, cx));
            // A live switch restarts the core. Require the explicit Switch
            // action while running, even when the user clicks a node name.
            if self.state == State::Idle {
                name = name
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if v.state == State::Idle {
                            v.select(id);
                            cx.notify();
                        }
                    }));
            }
            item = item.child(name);
            if cols.protocol > 0. {
                let (kind, transport) = protocol.split_once(" / ").unwrap_or((&protocol, ""));
                item = item.child(
                    column()
                        .w(px(cols.protocol))
                        .flex_none()
                        .pr(px(8.))
                        .child(text(kind.to_owned(), 13., INK).truncate())
                        .child(text(transport.to_owned(), 12., MUTED).truncate()),
                );
            }
            item = item.child(
                text(source.clone(), 12., MUTED)
                    .truncate()
                    .w(px(cols.source))
                    .pr(px(8.))
                    .flex_none()
                    .id(("source", id))
                    .tooltip(move |w, cx| Tooltip::new(source.clone()).build(w, cx)),
            );
            let score = self.extra.scores.get(&id).copied().unwrap_or_default();
            for (kind, reading, width) in [
                (Kind::Latency, score.latency, LATENCY),
                (Kind::Download, score.speed, SPEED),
            ] {
                let testing = self
                    .extra
                    .testing
                    .as_ref()
                    .is_some_and(|run| run.measuring(id, kind));
                item = item.child(measurement(reading, kind, testing).w(px(width)).flex_none());
            }
            let label = tr("测试", "Test", "テスト", "테스트");
            item = if self.extra.testing.is_some() {
                item.child(
                    text(label, 13., FAINT)
                        .w(px(TEST))
                        .flex_none()
                        .text_center(),
                )
            } else {
                item.child(
                    quiet()
                        .w(px(TEST))
                        .id(("test-node", id))
                        .child(text(label, 13., ACCENT))
                        .tooltip(|w, cx| {
                            Tooltip::new(tr(
                                "测试此节点的延迟和下载速度，约消耗 3 MB 流量",
                                "Test this node’s latency and download speed (about 3 MB)",
                                "このノードの遅延とダウンロード速度を測定（約 3 MB）",
                                "이 노드의 지연 시간 및 다운로드 속도 측정 (약 3 MB)",
                            ))
                            .build(w, cx)
                        })
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.test(Some(id), cx);
                            cx.notify();
                        })),
                )
            };
        }
        if selected {
            item = item.bg(rgb(ROW_SELECTED));
        }
        if selected && self.state != State::Idle {
            item = item.child(
                row()
                    .w(px(64.))
                    .flex_none()
                    .justify_center()
                    .gap(px(3.))
                    .child(glyph(IconName::Check, 14., ACCENT))
                    .child(text(
                        tr("已选", "Selected", "選択中", "선택됨"),
                        12.,
                        ACCENT,
                    )),
            );
        } else {
            let label = if self.feeds {
                tr("更新", "Update", "更新", "업데이트")
            } else if self.running() {
                tr("切换", "Switch", "切り替え", "전환")
            } else {
                tr("选择", "Select", "選択", "선택")
            };
            item = item.hover(|s| s.bg(rgb(SUBTLE))).child(
                quiet()
                    .w(px(64.))
                    .id(("select", id))
                    .child(text(label, 13., ACCENT))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if v.feeds {
                            if let Some(f) = v.store.data.feed(id) {
                                v.download(vec![f.url.clone()], cx);
                            }
                        } else {
                            v.select(id);
                        }
                        cx.notify();
                    })),
            );
        }
        let pending = self.pending_delete == Some(id);
        let remove = if pending {
            quiet_with_hover(WARNING_BG)
                .w(px(56.))
                .bg(rgb(WARNING_BG))
                .child(text(
                    tr("确认删除", "Confirm", "削除する", "삭제 확인"),
                    12.,
                    DANGER,
                ))
        } else {
            quiet_with_hover(WARNING_BG).mx(px(11.)).w(px(34.)).child(
                svg()
                    .data(include_bytes!("../trash.svg"))
                    .size(px(15.))
                    .text_color(rgb(MUTED)),
            )
        };
        item.child(
            remove
                .id(("remove", id))
                .tooltip(|w, cx| Tooltip::new(tr("删除", "Delete", "削除", "삭제")).build(w, cx))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.remove(id);
                    cx.notify();
                })),
        )
    }

    fn test_progress(&self, cx: &mut Context<Self>) -> Option<Div> {
        let run = self.extra.testing.as_ref()?;
        let label = if *run.cancel.borrow() {
            tr("正在取消…", "Canceling…", "キャンセル中…", "취소 중…")
        } else {
            tr("取消测试", "Cancel", "テストを中止", "테스트 취소")
        };
        Some(
            row()
                .gap(px(8.))
                .child(mono(
                    format!("{} / {}", run.done(), run.total()),
                    13.,
                    ACCENT,
                ))
                .child(pages::action(
                    "cancel-tests",
                    label,
                    false,
                    cx,
                    |v, _, _| {
                        if let Some(run) = &v.extra.testing {
                            run.cancel.send_replace(true);
                        }
                    },
                )),
        )
    }

    fn library_footer(&self, cx: &mut Context<Self>) -> Div {
        let db = &self.store.data;
        let mut footer = row()
            .flex_none()
            .h(px(FOOTER))
            .px(px(24.))
            .gap(px(12.))
            .border_t_1()
            .border_color(rgb(LINE));
        if self.feeds {
            footer = footer.child(
                text(
                    tr(
                        "更新只会替换该订阅的节点。",
                        "Refreshing replaces only this feed’s nodes.",
                        "この購読先のノードだけを入れ替えます。",
                        "업데이트하면 해당 구독의 노드만 교체됩니다.",
                    ),
                    12.,
                    MUTED,
                )
                .truncate(),
            );
        } else {
            let count = if self.extra.query.trim().is_empty() {
                self.total().to_string()
            } else {
                format!("{} / {}", self.total(), db.nodes.len())
            };
            let count = match current() {
                Language::Chinese => format!("{count} 个节点"),
                Language::English if db.nodes.len() == 1 => format!("{count} node"),
                Language::English => format!("{count} nodes"),
                Language::Japanese => format!("ノード {count} 件"),
                Language::Korean => format!("노드 {count}개"),
            };
            footer = footer.child(text(count, 12., MUTED));
            if !self.busy() && !self.tun_enabled() && db.current().is_some_and(|e| e.feed.is_none())
            {
                footer = footer.child(separator()).child(
                    quiet()
                        .px(px(5.))
                        .id("replace")
                        .child(glyph(IconName::Replace, 14., MUTED))
                        .child(text(
                            tr(
                                "粘贴替换选中项",
                                "Replace from clipboard",
                                "貼り付けて置換",
                                "붙여넣어 교체",
                            ),
                            12.,
                            MUTED,
                        ))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.replace_selected(cx);
                            cx.notify();
                        })),
                );
            }
            footer = footer.child(div().flex_1());
            if let Some(progress) = self.test_progress(cx) {
                footer = footer.child(progress);
            } else {
                let mb = self.total() * probe::DOWNLOAD_BYTES / 1_000_000;
                footer = footer.child(mono(format!("≈ {mb} MB"), 12., MUTED)).child(
                    button(
                        tr("一键测试", "Test all", "一括テスト", "전체 테스트"),
                        false,
                    )
                    .id("test-all")
                    .tooltip(|w, cx| {
                        Tooltip::new(tr(
                            "测试所有匹配节点的延迟和下载速度。最多 4 个节点同时测试，共享本机带宽。",
                            "Test latency and download speed for all matches. Up to 4 nodes share your bandwidth.",
                            "該当ノードの遅延とダウンロード速度を測定します。最大 4 件が同時に帯域を共有します。",
                            "검색된 노드의 지연 시간과 다운로드 속도를 측정합니다. 최대 4개 노드가 대역폭을 공유합니다.",
                        ))
                        .build(w, cx)
                    })
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.test(None, cx);
                        cx.notify();
                    })),
                );
            }
        }
        footer
    }
}
