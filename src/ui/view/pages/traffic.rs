use super::*;

const ROWS_PER_PAGE: usize = 7;

#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Volume {
    up: u64,
    down: u64,
}

impl Volume {
    fn add(&mut self, up: u64, down: u64) {
        self.up = self.up.saturating_add(up);
        self.down = self.down.saturating_add(down);
    }

    fn total(self) -> u64 {
        self.up.saturating_add(self.down)
    }
}

#[derive(Default)]
struct Report<'a> {
    total: Volume,
    rows: Vec<(&'a str, Volume)>,
}

fn report<'a>(days: &'a [monitor::Day], tab: TrafficTab, date: Option<&str>) -> Report<'a> {
    let mut report = Report::default();
    let mut groups: HashMap<&str, Volume> = HashMap::new();
    for day in days {
        if date.is_some_and(|d| d != day.date) {
            continue;
        }
        report.total.add(day.up, day.down);
        let values = match tab {
            TrafficTab::Daily => {
                report.rows.push((
                    &day.date,
                    Volume {
                        up: day.up,
                        down: day.down,
                    },
                ));
                continue;
            }
            TrafficTab::Apps => &day.usage.apps,
            TrafficTab::Sites => &day.usage.sites,
            TrafficTab::Active => return Report::default(),
        };
        for (key, &(up, down)) in values {
            groups.entry(key).or_default().add(up, down);
        }
    }
    if !groups.is_empty() {
        report.rows = groups.into_iter().collect();
        report
            .rows
            .sort_unstable_by_key(|(name, value)| (std::cmp::Reverse(value.total()), *name));
    }
    report
}

fn summary(total: Volume, d: &monitor::Snapshot, active: bool) -> Div {
    let mut stats = row()
        .w_full()
        .h(px(74.))
        .border_b_1()
        .border_color(rgb(LINE));
    if active {
        for (label, value, upload) in [
            (
                tr("上传速度", "Upload", "送信速度", "업로드 속도"),
                format!("{}/s", bytes(d.tx)),
                true,
            ),
            (
                tr("下载速度", "Download", "受信速度", "다운로드 속도"),
                format!("{}/s", bytes(d.rx)),
                false,
            ),
            (
                tr("本次上传", "Sent", "今回の送信量", "세션 전송량"),
                bytes(d.up),
                true,
            ),
            (
                tr("本次下载", "Received", "今回の受信量", "세션 수신량"),
                bytes(d.down),
                false,
            ),
        ] {
            let (icon, tint) = if upload {
                (IconName::ArrowUp, ACCENT)
            } else {
                (IconName::ArrowDown, POSITIVE)
            };
            stats = stats.child(
                column()
                    .flex_1()
                    .gap(px(4.))
                    .child(
                        row()
                            .gap(px(4.))
                            .child(glyph(icon, 14., tint))
                            .child(hint(label)),
                    )
                    .child(mono(value, 15., INK).font_weight(FontWeight::SEMIBOLD)),
            );
        }
    } else {
        for (label, value, icon, tint) in [
            (
                tr(
                    "代理流量",
                    "Proxied traffic",
                    "プロキシ通信量",
                    "프록시 트래픽",
                ),
                total.total(),
                IconName::ChartPie,
                INK,
            ),
            (
                tr("上传", "Sent", "送信量", "전송량"),
                total.up,
                IconName::ArrowUp,
                ACCENT,
            ),
            (
                tr("下载", "Received", "受信量", "수신량"),
                total.down,
                IconName::ArrowDown,
                POSITIVE,
            ),
        ] {
            stats = stats.child(
                column()
                    .flex_1()
                    .gap(px(4.))
                    .child(
                        row()
                            .gap(px(5.))
                            .child(glyph(icon, 15., tint))
                            .child(hint(label)),
                    )
                    .child(mono(bytes(value), 19., tint).font_weight(FontWeight::SEMIBOLD)),
            );
        }
    }
    stats
}

fn label_bar(name: &str, volume: Volume, peak: u64, daily: bool) -> Div {
    let label = if name.is_empty() {
        tr("未识别", "Unidentified", "不明", "미확인")
    } else {
        name
    };
    let mut title = row().min_w(px(0.)).gap(px(4.)).child(
        text(
            label.to_owned(),
            13.,
            if name.is_empty() { MUTED } else { INK },
        )
        .truncate(),
    );
    if daily {
        title = title.child(glyph(IconName::ChevronRight, 13., FAINT));
    }
    let bar = row()
        .w_full()
        .h(px(3.))
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(RULE));
    let segment = |n, color| {
        div()
            .h_full()
            .w(relative(n as f32 / peak as f32))
            .bg(rgb(color).opacity(0.80))
    };
    column()
        .flex_1()
        .min_w(px(0.))
        .pr(px(12.))
        .gap(px(3.))
        .child(title)
        .child(
            bar.child(segment(volume.up, ACCENT))
                .child(segment(volume.down, POSITIVE)),
        )
}

impl Dashboard {
    pub(super) fn traffic(&self, cx: &mut Context<Self>) -> Div {
        let d = &self.extra.data;
        let tab = self.extra.traffic;
        let history = tab != TrafficTab::Active;
        let date = self
            .extra
            .traffic_day
            .as_deref()
            .filter(|day| d.history.iter().any(|d| d.date == *day));
        let report = report(&d.history, tab, date);
        let len = if history {
            report.rows.len()
        } else {
            d.connections.len()
        };
        let mut title = heading(tr("流量", "Traffic", "通信量", "트래픽"));
        if let Some(entry) = self.store.data.current() {
            let node = entry.node();
            let source = entry
                .feed
                .and_then(|id| self.store.data.feed(id))
                .map(|feed| feed.name())
                .unwrap_or_else(|| tr("手动导入", "Manual", "手動追加", "수동 추가").to_owned());
            let details = format!(
                "{}  ·  {}:{}  ·  {source}",
                node.name, node.address, node.port
            );
            title = title.child(
                row()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(6.))
                    .child(
                        hint(tr(
                            "当前节点",
                            "Selected node",
                            "選択中のノード",
                            "선택한 노드",
                        ))
                        .flex_none(),
                    )
                    .child(
                        bold(node.name, 13., ACCENT)
                            .min_w(px(0.))
                            .truncate()
                            .id("traffic-node")
                            .tooltip(move |w, cx| Tooltip::new(details.clone()).build(w, cx)),
                    ),
            );
        } else {
            title = title.child(
                hint(tr(
                    "未选择节点",
                    "No node selected",
                    "ノード未選択",
                    "선택한 노드 없음",
                ))
                .flex_1(),
            );
        }
        if let Some(day) = date {
            title = title.child(
                row()
                    .gap(px(10.))
                    .child(mono(day.to_owned(), 13., MUTED))
                    .child(action(
                        "reset-day",
                        tr("查看整月", "View month", "1か月を表示", "한 달 보기"),
                        false,
                        cx,
                        |v, _, _| {
                            v.extra.traffic_day = None;
                            v.extra.offset = 0;
                        },
                    )),
            );
        } else if history {
            let today = monitor::local_now().date();
            title = title.child(
                row()
                    .gap(px(10.))
                    .child(hint(tr(
                        "近一个月",
                        "Last month",
                        "直近1か月",
                        "최근 한 달",
                    )))
                    .child(mono(
                        format!("{} – {today}", monitor::month_start(today)),
                        12.,
                        MUTED,
                    )),
            );
        }
        let mut tabs = choices().w(px(338.));
        for (id, label, choice) in [
            (
                "days",
                tr("每日流量", "Daily", "日別", "일별"),
                TrafficTab::Daily,
            ),
            ("apps", tr("应用", "Apps", "アプリ", "앱"), TrafficTab::Apps),
            (
                "sites",
                tr("目标站点", "Sites", "接続先", "대상 사이트"),
                TrafficTab::Sites,
            ),
            (
                "active",
                tr("活动连接", "Active", "接続中", "활성 연결"),
                TrafficTab::Active,
            ),
        ] {
            tabs = tabs.child(option(id, label, tab == choice, cx, move |v, _, _| {
                v.extra.traffic = choice;
                if matches!(choice, TrafficTab::Daily | TrafficTab::Active) {
                    v.extra.traffic_day = None;
                }
                v.extra.offset = 0;
            }));
        }
        let mut page = column()
            .child(title)
            .child(summary(report.total, d, !history))
            .child(
                line()
                    .h(px(64.))
                    .child(tabs)
                    .child(self.page_buttons(len, ROWS_PER_PAGE, cx)),
            );
        if d.history_error {
            page = page.child(
                text(
                    tr(
                        "无法读写流量记录。",
                        "Could not read or save traffic history.",
                        "通信履歴の読み書きができません。",
                        "트래픽 기록을 읽거나 저장할 수 없습니다.",
                    ),
                    13.,
                    DANGER,
                )
                .mb(px(10.)),
            );
        }

        let name = match tab {
            TrafficTab::Daily => tr("日期", "Date", "日付", "날짜"),
            TrafficTab::Apps => tr("应用", "Application", "アプリ", "앱"),
            TrafficTab::Sites => tr("目标站点", "Destination", "接続先", "대상 사이트"),
            TrafficTab::Active => tr("本地端口", "Local port", "ローカルポート", "로컬 포트"),
        };
        let mut header = line()
            .h(px(32.))
            .px(px(8.))
            .bg(rgb(SUBTLE))
            .child(hint(name).flex_1());
        if !history {
            header = header.child(
                hint(tr("时长", "Duration", "接続時間", "연결 시간"))
                    .w(px(74.))
                    .text_right(),
            );
        }
        let number = |label| hint(label).w(px(94.)).text_right();
        header = header
            .child(number(tr("上传", "Sent", "送信量", "전송량")))
            .child(number(tr("下载", "Received", "受信量", "수신량")));
        if history {
            header = header.child(number(tr("合计", "Total", "合計", "합계")));
        } else {
            header = header.child(div().w(px(62.)));
        }
        page = page.child(header);

        let skip = self
            .extra
            .offset
            .min(len.saturating_sub(1) / ROWS_PER_PAGE * ROWS_PER_PAGE);
        let entry = || {
            line()
                .h(px(42.))
                .px(px(8.))
                .border_b_1()
                .border_color(rgb(RULE))
        };
        let volume = |n| mono(bytes(n), 13., INK).w(px(94.)).text_right();
        if len == 0 {
            let message = if d.node.is_none() {
                Self::import_first()
            } else if history {
                tr(
                    "暂无流量记录",
                    "No traffic history yet",
                    "通信履歴はまだありません",
                    "아직 트래픽 기록이 없습니다",
                )
            } else if self.tun_enabled() {
                tr(
                    "TUN 流量可在应用和目标站点中查看，暂不支持逐条断开连接。",
                    "See Apps and Sites for TUN traffic. Individual TUN connections cannot be closed here.",
                    "TUN 通信はアプリと接続先で確認できます。接続ごとの切断には対応していません。",
                    "TUN 트래픽은 앱과 대상 사이트에서 볼 수 있습니다. 개별 연결은 끊을 수 없습니다.",
                )
            } else {
                tr(
                    "当前没有活动连接",
                    "No active connections",
                    "現在、接続はありません",
                    "현재 활성 연결이 없습니다",
                )
            };
            page = page.child(row().h(px(116.)).justify_center().child(hint(message)));
        } else if history {
            let peak = report
                .rows
                .iter()
                .map(|(_, v)| v.total())
                .max()
                .unwrap_or(1)
                .max(1);
            let daily = tab == TrafficTab::Daily;
            for (i, &(name, value)) in report
                .rows
                .iter()
                .enumerate()
                .skip(skip)
                .take(ROWS_PER_PAGE)
            {
                let item = entry()
                    .child(label_bar(name, value, peak, daily))
                    .child(volume(value.up))
                    .child(volume(value.down))
                    .child(volume(value.total()).font_weight(FontWeight::SEMIBOLD))
                    .id(("usage-row", i));
                let key = name.to_owned();
                page = if daily {
                    page.child(item.cursor_pointer().hover(|s| s.bg(rgb(HOVER))).on_click(
                        cx.listener(move |v, _, _, cx| {
                            v.extra.traffic_day = Some(key.clone());
                            v.extra.traffic = TrafficTab::Apps;
                            v.extra.offset = 0;
                            cx.notify();
                        }),
                    ))
                } else if !key.is_empty() {
                    page.child(item.tooltip(move |w, cx| Tooltip::new(key.clone()).build(w, cx)))
                } else {
                    page.child(item)
                };
            }
            if daily {
                page = page.child(
                    hint(tr(
                        "点击日期查看当天的应用和目标站点。",
                        "Select a date to see its apps and sites.",
                        "日付を選ぶと、その日のアプリと接続先を表示します。",
                        "날짜를 선택하여 해당 날짜의 앱과 사이트를 확인하세요.",
                    ))
                    .mt(px(12.)),
                );
            } else if report.rows.iter().any(|(key, _)| key.is_empty()) {
                page = page.child(
                    hint(tr(
                        "无法归类的流量计入“未识别”，已包含在总流量中。",
                        "Unidentified traffic is included in the total.",
                        "分類できない通信は「不明」として合計に含まれます。",
                        "분류할 수 없는 트래픽은 미확인으로 합계에 포함됩니다.",
                    ))
                    .mt(px(12.)),
                );
            }
        } else {
            for conn in d.connections.iter().skip(skip).take(ROWS_PER_PAGE) {
                let id = conn.id;
                page = page.child(
                    entry()
                        .child(mono(format!("{} :{}", conn.protocol, conn.port), 13., INK).flex_1())
                        .child(
                            mono(format!("{} s", conn.seconds), 13., MUTED)
                                .w(px(74.))
                                .text_right(),
                        )
                        .child(volume(conn.up))
                        .child(volume(conn.down))
                        .child(
                            quiet()
                                .w(px(62.))
                                .id(("close", id as usize))
                                .child(text(tr("断开", "Close", "切断", "연결 끊기"), 13., DANGER))
                                .on_click(cx.listener(move |v, _, _, _| {
                                    v.service.send(Command::Disconnect(id));
                                })),
                        ),
                );
            }
            page = page.child(
                line()
                    .mt(px(10.))
                    .child(hint(tr(
                        "仅列出本地来源端口",
                        "Local source ports only",
                        "ローカルの送信元ポートのみ表示",
                        "로컬 출발지 포트만 표시",
                    )))
                    .child(action(
                        "drop-all",
                        tr("全部断开", "Close all", "すべて切断", "모두 끊기"),
                        false,
                        cx,
                        |v, _, _| {
                            v.service.send(Command::Disconnect(0));
                        },
                    )),
            );
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::{TrafficTab, Volume, monitor, report};

    #[test]
    fn daily_drilldown_and_month_rankings_share_totals() {
        let day = |date: &str, other| {
            let mut usage = monitor::Usage::default();
            usage.apps.insert("browser".into(), (5, 10));
            usage.apps.insert("editor".into(), (1, other));
            usage.sites.insert("shared.test".into(), (6, 10));
            usage.sites.insert("".into(), (0, other));
            monitor::Day {
                date: date.into(),
                up: 6,
                down: 10 + other,
                usage: usage.into(),
            }
        };
        let days = [day("2026-03-02", 100), day("2026-03-01", 3)];
        let daily = report(&days, TrafficTab::Daily, None);
        assert_eq!(daily.rows[0].0, "2026-03-02");
        assert_eq!(daily.total, Volume { up: 12, down: 123 });
        let apps = report(&days, TrafficTab::Apps, None);
        assert_eq!(apps.total, daily.total);
        assert_eq!(apps.rows[0], ("editor", Volume { up: 2, down: 103 }));
        let sites = report(&days, TrafficTab::Sites, None);
        assert_eq!(sites.total, daily.total);
        assert_eq!(sites.rows[1], ("shared.test", Volume { up: 12, down: 20 }));
        for tab in [TrafficTab::Apps, TrafficTab::Sites] {
            let detail = report(&days, tab, Some("2026-03-01"));
            assert_eq!(detail.total, daily.rows[1].1);
            assert_eq!(detail.rows.len(), 2);
        }
    }
}
