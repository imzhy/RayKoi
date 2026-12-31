use super::*;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};

const TOOLBAR: f32 = 60.;
const COLUMNS: f32 = 32.;
const ROW: f32 = 46.;
const FOOTER: f32 = 48.;
const LATENCY: f32 = 70.;
const SPEED: f32 = 96.;
const TEST: f32 = 48.;

fn last_update(feed: &catalog::Feed) -> String {
    let min = catalog::now().saturating_sub(feed.updated) / 60;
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

    let label = tr("上次更新", "Updated", "最終更新", "마지막 업데이트");
    format!("{label} {age}")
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
        let mut page = column()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .child(self.toolbar());
        let rows = self.extra.nodes.rows.len();
        if rows == 0 {
            page = if self.extra.query.trim().is_empty() {
                page.child(self.first_run())
            } else {
                page.child(self.no_results(cx))
            };
            if self.extra.testing.is_some() {
                page = page.child(self.library_footer(cx));
            }
            return page.child(self.add_menu(cx)).into_any_element();
        }
        let protocol_width = if width < 660. {
            0.
        } else {
            (width * 0.13).min(180.)
        };
        let headings = self.headings(protocol_width, cx);
        let list = uniform_list(
            "library",
            rows,
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                range.map(|i| v.entry(i, protocol_width, cx)).collect()
            }),
        )
        .track_scroll(&self.list_scroll)
        .size_full();
        page.child(headings)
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
            .child(self.add_menu(cx))
            .into_any_element()
    }

    fn first_run(&self) -> Div {
        column()
            .flex_1()
            .justify_center()
            .items_center()
            .pb(px(64.))
            .gap(px(10.))
            .child(glyph(IconName::Globe, 32., FAINT))
            .child(bold(
                tr(
                    "还没有节点",
                    "No nodes yet",
                    "ノードがありません",
                    "노드가 없습니다",
                ),
                16.,
                INK,
            ))
            .child(text(
                tr(
                    "从右上角的 + 添加节点、导入文件或订阅。",
                    "Use + to add a node, import a file or subscribe.",
                    "右上の + からノードの追加、ファイルのインポート、購読ができます。",
                    "오른쪽 위 + 로 노드 추가, 파일 가져오기 또는 구독을 시작하세요.",
                ),
                13.,
                MUTED,
            ))
    }

    fn no_results(&self, cx: &mut Context<Self>) -> Div {
        let body = column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .pb(px(64.));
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

    fn toolbar(&self) -> Div {
        row()
            .h(px(TOOLBAR))
            .flex_none()
            .w_full()
            .gap(px(20.))
            .px(px(24.))
            .child(bold(tr("节点", "Nodes", "ノード", "노드"), 20., INK))
            .child(
                div().w(px(242.)).min_w(px(0.)).child(
                    Input::new(&self.extra.fields[SEARCH])
                        .prefix(glyph(IconName::Search, 14., MUTED))
                        .h(px(30.))
                        .cleanable(true),
                ),
            )
    }

    fn toggle_auto_refresh(&mut self, cx: &mut Context<Self>) {
        let mut next = self.store.data.clone();
        next.auto_refresh = !next.auto_refresh;
        if self.commit(next) {
            self.notice(if self.store.data.auto_refresh {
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
            self.refresh_due(cx);
        }
        cx.notify();
    }

    fn feed_menu(&self, id: Id, cx: &mut Context<Self>) -> impl IntoElement {
        let label = tr(
            "更多订阅操作",
            "More subscription actions",
            "その他の購読操作",
            "구독 작업 더보기",
        );
        let view = cx.weak_entity();
        let auto = self.store.data.auto_refresh;
        let busy = self.fetching;
        Button::new(("feed-more", id))
            .ghost()
            .icon(IconName::Ellipsis)
            .w(px(32.))
            .h(px(28.))
            .tooltip(label)
            .accessibility_label(label)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let refresh = view.clone();
                let toggle = view.clone();
                menu.item(
                    PopupMenuItem::new(tr(
                        "更新全部订阅",
                        "Refresh all subscriptions",
                        "すべての購読を更新",
                        "모든 구독 새로고침",
                    ))
                    .icon(IconName::RefreshCw)
                    .disabled(busy)
                    .on_click(move |_, _, cx| {
                        let _ = refresh.update(cx, |v, cx| {
                            let urls = v.store.data.feeds.iter().map(|f| f.url.clone()).collect();
                            v.download(urls, cx);
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(tr(
                        "每 6 小时自动更新全部订阅",
                        "Auto-refresh all subscriptions every 6h",
                        "全購読を6時間ごとに自動更新",
                        "6시간마다 모든 구독 자동 업데이트",
                    ))
                    .checked(auto)
                    .on_click(move |_, _, cx| {
                        let _ = toggle.update(cx, |v, cx| v.toggle_auto_refresh(cx));
                    }),
                )
            })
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

    fn headings(&self, protocol_width: f32, cx: &mut Context<Self>) -> Div {
        let mut head = row()
            .flex_none()
            .h(px(COLUMNS))
            .px(px(24.))
            .border_y_1()
            .border_color(rgb(LINE))
            .bg(rgb(SUBTLE));
        head = head.child(row().flex_1().child(self.sort_header(
            tr("名称", "Name", "名前", "이름"),
            1,
            cx,
        )));
        if protocol_width > 0. {
            head = head.child(
                text(tr("协议", "Protocol", "プロトコル", "프로토콜"), 12., MUTED)
                    .w(px(protocol_width)),
            );
        }
        head = head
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
        head.child(
            text(tr("操作", "Actions", "操作", "작업"), 12., MUTED)
                .w(px(120. + TEST))
                .text_center(),
        )
    }

    fn update_feed_button(&self, feed: &catalog::Feed, cx: &mut Context<Self>) -> impl IntoElement {
        let id = feed.id;
        let host = feed.name();
        let label = tr("更新订阅", "Refresh", "購読を更新", "구독 새로고침");
        let color = if self.fetching { FAINT } else { ACCENT };
        let action = quiet()
            .w(px(96.))
            .id(("refresh-group", id))
            .role(Role::Button)
            .aria_label(label)
            .child(glyph(IconName::RefreshCw, 14., color))
            .child(text(label, 12., color))
            .tooltip(move |w, cx| Tooltip::new(format!("{label} · {host}")).build(w, cx));
        if self.fetching {
            action.cursor_default()
        } else {
            action.on_click(cx.listener(move |v, _, _, cx| {
                if let Some(feed) = v.store.data.feed(id) {
                    v.download(vec![feed.url.clone()], cx);
                }
            }))
        }
    }

    fn group_header(
        &self,
        item: Div,
        id: Id,
        count: usize,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let db = &self.store.data;
        let feed = db.feed(id);
        let name = feed.map(catalog::Feed::name).unwrap_or_else(|| {
            tr("手动导入", "Manual import", "手動追加", "수동 추가").to_string()
        });
        let mut info = column().min_w(px(0.)).child(
            row()
                .gap(px(8.))
                .child(bold(name.clone(), 13., INK).min_w(px(0.)).truncate())
                .child(mono(format!("#{id}"), 12., MUTED).flex_none()),
        );
        if let Some(feed) = feed {
            info = info.child(text(last_update(feed), 12., MUTED).truncate());
        }
        let mut title = row()
            .h_full()
            .flex_1()
            .min_w(px(0.))
            .gap(px(8.))
            .pr(px(10.))
            .cursor_pointer()
            .id(("toggle-group", id))
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_expanded(!collapsed)
            .child(glyph(
                if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                },
                15.,
                MUTED,
            ))
            .child(glyph(
                if feed.is_some() {
                    IconName::Inbox
                } else {
                    IconName::FolderOpen
                },
                15.,
                ACCENT,
            ))
            .child(info)
            .child(
                mono(count.to_string(), 12., ACCENT)
                    .px(px(7.))
                    .rounded_full()
                    .bg(rgb(SELECTED))
                    .flex_none(),
            )
            .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.extra.nodes.toggle(id, !v.extra.query.trim().is_empty());
                v.pending_delete = None;
                v.reindex();
                cx.notify();
            }));
        if collapsed && db.current().is_some_and(|n| n.group() == id) && !self.active_changed() {
            title = title.child(glyph(IconName::Check, 14., ACCENT));
        }
        let mut header = item.bg(rgb(SUBTLE)).child(title);
        if let Some(feed) = feed {
            header = header.child(self.update_feed_button(feed, cx));
        }
        let label = tr("分组测速", "Test group", "一括測定", "그룹 테스트");
        header = if self.extra.testing.is_some() || count == 0 {
            header.child(text(label, 12., FAINT).w(px(80.)).text_center().flex_none())
        } else {
            let mb = count * probe::DOWNLOAD_BYTES / 1_000_000;
            header.child(
                quiet()
                    .w(px(80.))
                    .id(("test-group", id))
                    .child(text(label, 12., ACCENT))
                    .tooltip(move |w, cx| {
                        let hint = tr(
                            "测试组内匹配的节点",
                            "Test matching nodes in this group",
                            "グループ内の該当ノードを測定",
                            "그룹 내 검색된 노드 테스트",
                        );
                        Tooltip::new(format!("{hint} · ≈ {mb} MB")).build(w, cx)
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.test(checks::Target::Group(id), cx);
                        cx.notify();
                    })),
            )
        };
        if feed.is_some() {
            header = header
                .child(self.feed_menu(id, cx))
                .child(self.remove_button(id, cx));
        }
        header
    }

    fn entry(&self, index: usize, protocol_width: f32, cx: &mut Context<Self>) -> Div {
        let db = &self.store.data;
        let mut item = row()
            .flex_none()
            .w_full()
            .h(px(ROW))
            .px(px(24.))
            .border_b_1()
            .border_color(rgb(RULE));
        let (index, standalone) = match self.extra.nodes.rows[index] {
            groups::Row::Group {
                id,
                count,
                collapsed,
            } => {
                return self.group_header(item, id, count, collapsed, cx);
            }
            groups::Row::Node { index, standalone } => (index, standalone),
        };
        let entry = &db.nodes[index];
        let id = entry.id;
        let selected = db.selected == Some(id) && !self.active_changed();
        let n = entry.node();
        let protocol = n.label();
        let host = format!("{}:{}", n.address, n.port);
        let core = crate::engine::Core::for_node(&n).name();
        let details = format!("{}  ·  {host}  ·  {protocol}  ·  {core}", n.name);
        let address = if protocol_width == 0. {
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
            .pl(px(if standalone { 0. } else { 23. }))
            .pr(px(12.))
            .id(("node", id))
            .child(bold(n.name, 13., if selected { ACCENT } else { INK }).truncate())
            .child(text(address, 12., MUTED).truncate());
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
        item = item.child(name.tooltip(move |w, cx| Tooltip::new(details.clone()).build(w, cx)));
        if protocol_width > 0. {
            let (kind, transport) = protocol.split_once(" / ").unwrap_or((&protocol, ""));
            item = item.child(
                column()
                    .w(px(protocol_width))
                    .flex_none()
                    .pr(px(8.))
                    .child(text(kind.to_owned(), 13., INK).truncate())
                    .child(text(transport.to_owned(), 12., MUTED).truncate()),
            );
        }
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
                        v.test(checks::Target::Node(id), cx);
                        cx.notify();
                    })),
            )
        };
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
            let label = if self.running() {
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
                        v.select(id);
                        cx.notify();
                    })),
            );
        }
        item.child(self.remove_button(id, cx))
    }

    fn remove_button(&self, id: Id, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = self.pending_delete == Some(id);
        let label = if pending {
            tr("确认删除", "Confirm deletion", "削除を確認", "삭제 확인")
        } else if self.store.data.feed(id).is_some() {
            tr("删除订阅", "Delete subscription", "購読を削除", "구독 삭제")
        } else {
            tr("删除节点", "Delete node", "ノードを削除", "노드 삭제")
        };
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
        remove
            .id(("remove", id))
            .role(Role::Button)
            .aria_label(label)
            .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.remove(id);
                cx.notify();
            }))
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
        let total = self.extra.nodes.matches.len();
        let count = if self.extra.query.trim().is_empty() {
            total.to_string()
        } else {
            format!("{} / {}", total, db.nodes.len())
        };
        let count = match current() {
            Language::Chinese => format!("{count} 个节点"),
            Language::English if db.nodes.len() == 1 => format!("{count} node"),
            Language::English => format!("{count} nodes"),
            Language::Japanese => format!("ノード {count} 件"),
            Language::Korean => format!("노드 {count}개"),
        };
        footer = footer.child(text(count, 12., MUTED));
        footer = footer.child(div().flex_1());
        if let Some(progress) = self.test_progress(cx) {
            footer = footer.child(progress);
        } else if total > 0 {
            let mb = total * probe::DOWNLOAD_BYTES / 1_000_000;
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
                        v.test(checks::Target::All, cx);
                        cx.notify();
                    })),
                );
        }
        footer
    }
}
