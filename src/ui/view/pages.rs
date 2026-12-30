use super::*;

pub(super) fn action(
    id: &'static str,
    label: impl Into<SharedString>,
    primary: bool,
    cx: &mut Context<Dashboard>,
    f: impl Fn(&mut Dashboard, &mut Window, &mut Context<Dashboard>) + 'static,
) -> impl IntoElement {
    button(label, primary)
        .id(id)
        .on_click(cx.listener(move |v, _, window, cx| {
            f(v, window, cx);
            cx.notify();
        }))
}

fn line() -> Div {
    row().w_full().gap(px(10.)).justify_between()
}

fn heading(label: &'static str) -> Div {
    line().h(px(64.)).child(bold(label, 20., INK))
}

fn section(label: &'static str) -> Div {
    line().h(px(36.)).child(bold(label, 15., INK))
}

fn hint(label: impl Into<SharedString>) -> Div {
    text(label, 12., MUTED)
        .whitespace_normal()
        .line_height(px(19.))
}

fn divider() -> Div {
    div().w_full().h(px(1.)).my(px(14.)).bg(rgb(LINE))
}

fn choices() -> Div {
    row()
        .h(px(34.))
        .p(px(2.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(LINE))
}

fn option(
    id: &'static str,
    label: &'static str,
    selected: bool,
    cx: &mut Context<Dashboard>,
    change: impl Fn(&mut Dashboard, &mut Window, &mut Context<Dashboard>) + 'static,
) -> impl IntoElement {
    let item = row()
        .flex_1()
        .h_full()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer();
    let item = if selected {
        item.bg(rgb(SELECTED)).child(bold(label, 13., ACCENT))
    } else {
        item.hover(|s| s.bg(rgb(HOVER)))
            .child(text(label, 13., INK))
    };
    item.id(id).on_click(cx.listener(move |v, _, w, cx| {
        if !selected {
            change(v, w, cx);
            cx.notify();
        }
    }))
}

impl Dashboard {
    pub(super) fn mode_label(&self, mode: Mode) -> &'static str {
        match mode {
            Mode::Proxy => tr(
                "全局代理",
                "Proxy all",
                "すべてプロキシ経由",
                "모두 프록시 경유",
            ),
            Mode::Direct => tr("全局直连", "Direct", "すべて直接接続", "모두 직접 연결"),
            Mode::Rules => tr("自定义规则", "Rules", "カスタムルール", "사용자 지정 규칙"),
            Mode::China => tr(
                "国内直连",
                "China direct",
                "中国本土は直接接続",
                "중국 본토 직접 연결",
            ),
        }
    }

    pub(super) fn page_view(&self, cx: &mut Context<Self>) -> Div {
        let page = match self.extra.screen {
            Screen::Tools => self.tools(cx),
            Screen::Routes => self.routes(cx),
            Screen::Traffic => self.traffic(cx),
            Screen::Logs => self.logs(cx),
            Screen::Home | Screen::Preferences => unreachable!(),
        };
        page.w_full().flex_none().px(px(24.)).pb(px(24.))
    }

    fn field(&self, i: usize) -> Div {
        div()
            .flex_1()
            .min_w(px(0.))
            .child(Input::new(&self.extra.fields[i]).cleanable(true))
    }

    pub(super) fn test_progress(&self, cx: &mut Context<Self>) -> Option<Div> {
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
                .child(action("cancel-tests", label, false, cx, |v, _, _| {
                    if let Some(run) = &v.extra.testing {
                        run.cancel.send_replace(true);
                    }
                })),
        )
    }

    fn tools(&self, cx: &mut Context<Self>) -> Div {
        let current = self
            .store
            .data
            .current()
            .map(|n| n.node().name)
            .unwrap_or_else(|| {
                tr(
                    "未选择节点",
                    "No node selected",
                    "ノード未選択",
                    "선택한 노드 없음",
                )
                .to_owned()
            });
        let size = self.extra.visible.len();
        let mut tests = row().gap(px(8.)).mt(px(12.));
        if let Some(progress) = self.test_progress(cx) {
            tests = tests.child(progress);
        } else {
            for (id, label, kind) in [
                (
                    "latency",
                    tr(
                        "批量延迟",
                        "Test latency",
                        "遅延を一括測定",
                        "지연 시간 일괄 측정",
                    ),
                    Test::Latency,
                ),
                (
                    "fastest",
                    tr(
                        "自动优选",
                        "Select fastest",
                        "最速ノードを選択",
                        "가장 빠른 노드 선택",
                    ),
                    Test::Fastest,
                ),
                (
                    "speed",
                    tr(
                        "选中节点测速",
                        "Download test",
                        "ダウンロード速度を測定",
                        "다운로드 속도 측정",
                    ),
                    Test::Download,
                ),
            ] {
                tests = tests.child(action(id, label, false, cx, move |v, _, cx| {
                    v.test(kind, cx)
                }));
            }
        }

        let mut page = column()
            .child(heading(tr("工具", "Tools", "ツール", "도구")))
            .child(
                section(tr("选中节点", "Selected node", "選択中のノード", "선택한 노드"))
                    .h(px(30.))
                    .child(text(current, 13., MUTED).min_w(px(0.)).truncate()),
            )
            .child(line().h(px(44.))
                .child(text(tr("分组", "Group", "グループ", "그룹"), 13., INK).w(px(82.)))
                .child(self.field(GROUP))
                .child(action("group", tr("保存分组", "Save group", "グループを保存", "그룹 저장"), false, cx, |v, _, cx| v.group(cx))))
            .child(divider())
            .child(
                section(tr("连接测试", "Connection tests", "接続テスト", "연결 테스트")).child(hint(format!(
                    "{}  {size}", tr("筛选结果", "Matching nodes", "該当ノード数", "일치하는 노드 수")
                ))),
            )
            .child(hint(tr(
                "通过 www.gstatic.com 测试首字节延迟。自动优选会切换到延迟最低的可用节点。",
                "Tests time to first byte at www.gstatic.com. Select fastest switches to the lowest latency node.",
                "www.gstatic.com から最初の 1 バイトを受信するまでの時間を測定します。自動選択では遅延が最も小さいノードに切り替えます。",
                "www.gstatic.com에서 첫 바이트를 받기까지 걸리는 시간을 측정합니다. 자동 선택 시 지연 시간이 가장 짧은 노드로 전환합니다.",
            )))
            .child(hint(tr(
                "测速会通过选中节点从 speed.cloudflare.com 下载 3 MB 数据。",
                "The download test transfers 3 MB from speed.cloudflare.com through the selected node.",
                "速度測定では、選択中のノード経由で speed.cloudflare.com から 3 MB をダウンロードします。",
                "선택한 노드를 통해 speed.cloudflare.com에서 3 MB를 다운로드해 속도를 측정합니다.",
            )))
            .child(tests)
            .child(divider())
            .child(section(tr("文件与备份", "Files and backups", "ファイルとバックアップ", "파일 및 백업")));
        if let Some(data) = &self.extra.pending {
            page = page
                .child(text(
                    tr(
                        "恢复备份将替换现有节点、订阅和设置。",
                        "Restoring this backup will replace your nodes, feeds and settings.",
                        "復元すると、現在のノード、サブスクリプション、設定が上書きされます。",
                        "복원하면 현재 노드, 구독, 설정을 덮어씁니다.",
                    ),
                    13.,
                    DANGER,
                ))
                .child(
                    line()
                        .mt(px(12.))
                        .child(hint(
                            tr(
                                "{nodes} 个节点   ·   {feeds} 个订阅",
                                "{nodes} nodes   ·   {feeds} feeds",
                                "ノード {nodes} 件   ·   サブスクリプション {feeds} 件",
                                "노드 {nodes}개   ·   구독 {feeds}개",
                            )
                            .replace("{nodes}", &data.nodes.len().to_string())
                            .replace("{feeds}", &data.feeds.len().to_string()),
                        ))
                        .child(
                            row()
                                .gap(px(8.))
                                .child(action(
                                    "cancel-backup",
                                    tr("取消", "Cancel", "キャンセル", "취소"),
                                    false,
                                    cx,
                                    |v, _, _| v.extra.pending = None,
                                ))
                                .child(action(
                                    "restore",
                                    tr(
                                        "确认替换当前配置",
                                        "Replace profile",
                                        "上書きして復元",
                                        "현재 설정 덮어쓰기",
                                    ),
                                    true,
                                    cx,
                                    |v, w, cx| v.restore(w, cx),
                                )),
                        ),
                );
        } else {
            page = page
                .child(hint(tr(
                    "支持节点文本、二维码图片和加密备份。仅导入或导出备份时需要密码。",
                    "Import links, QR images or backups. Only backups need a password.",
                    "ノードのテキスト、QR コード画像、暗号化バックアップを読み込めます。パスワードはバックアップの読み書きにのみ必要です。",
                    "노드 텍스트, QR 코드 이미지, 암호화된 백업을 가져올 수 있습니다. 비밀번호는 백업을 가져오거나 내보낼 때만 필요합니다.",
                )))
                .child(
                    line()
                        .mt(px(12.))
                        .child(self.field(PASSWORD))
                        .child(action(
                            "load",
                            tr("导入文件", "Import file", "ファイルを読み込む", "파일 가져오기"),
                            false,
                            cx,
                            |v, w, cx| v.choose(false, w, cx),
                        ))
                        .child(action(
                            "backup",
                            tr("导出加密备份", "Export backup", "暗号化してバックアップ", "암호화 백업 내보내기"),
                            false,
                            cx,
                            |v, w, cx| v.choose(true, w, cx),
                        )),
                );
        }
        page
    }

    fn routes(&self, cx: &mut Context<Self>) -> Div {
        let mut modes = choices().w_full();
        for (id, m) in [
            ("all", Mode::Proxy),
            ("direct", Mode::Direct),
            ("rules", Mode::Rules),
            ("china", Mode::China),
        ] {
            modes = modes.child(option(
                id,
                self.mode_label(m),
                m == self.extra.mode,
                cx,
                move |v, _, _| v.extra.mode = m,
            ));
        }
        let summary = match self.extra.mode {
            Mode::Proxy => tr(
                "所有流量通过选中节点转发，忽略自定义规则。",
                "All traffic uses the selected node. Custom rules are ignored.",
                "すべての通信が選択中のノードを経由します。カスタムルールは適用されません。",
                "모든 트래픽이 선택한 노드를 거칩니다. 사용자 지정 규칙은 적용되지 않습니다.",
            ),
            Mode::Direct => tr(
                "所有流量直接访问目标，无需选择节点，忽略自定义规则。",
                "All traffic connects directly. No node or custom rules are used.",
                "すべての通信で直接接続します。ノードの選択は不要で、カスタムルールも適用されません。",
                "모든 트래픽이 목적지에 직접 연결됩니다. 노드 선택이 필요 없으며 사용자 지정 규칙은 적용되지 않습니다.",
            ),
            Mode::Rules => tr(
                "依次匹配拒绝、直连、代理和局域网规则。未匹配的流量走代理。",
                "Checks Block, Direct, Proxy, then LAN. Other traffic uses the proxy.",
                "ブロック、直接接続、プロキシ、LAN の順に判定し、該当しない通信はプロキシを経由します。",
                "차단, 직접 연결, 프록시, LAN 순으로 확인합니다. 일치하지 않는 트래픽은 프록시를 거칩니다.",
            ),
            Mode::China => tr(
                "依次匹配拒绝、直连、代理、局域网和中国大陆直连规则。未匹配的流量走代理。",
                "Checks Block, Direct, Proxy, LAN, then mainland China. Other traffic uses the proxy.",
                "ブロック、直接接続、プロキシ、LAN、中国本土への直接接続の順に判定し、該当しない通信はプロキシを経由します。",
                "차단, 직접 연결, 프록시, LAN, 중국 본토 직접 연결 순으로 확인합니다. 일치하지 않는 트래픽은 프록시를 거칩니다.",
            ),
        };
        let field = |label, index| {
            line()
                .h(px(44.))
                .child(text(label, 13., INK).w(px(104.)))
                .child(self.field(index))
        };
        column()
            .child(heading(tr("分流", "Routes", "ルーティング", "라우팅")).child(action(
                "apply",
                tr("保存分流设置", "Save routes", "ルーティング設定を保存", "라우팅 설정 저장"),
                true,
                cx,
                |v, _, cx| v.save_rules(cx),
            )))
            .child(modes)
            .child(row().min_h(px(40.)).child(hint(summary)))
            .child(
                section(tr("匹配规则", "Routing rules", "ルーティングルール", "라우팅 규칙"))
                    .h(px(44.))
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(
                        row()
                            .id("lan")
                            .cursor_pointer()
                            .gap(px(8.))
                            .child(text(tr("局域网直连", "Bypass LAN", "LAN に直接接続", "LAN 직접 연결"), 13., INK))
                            .child(switch(self.extra.lan))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.extra.lan = !v.extra.lan;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                hint(tr(
                    "域名同时匹配子域名。可输入域名、IPv4、IPv6 或 CIDR，多个值用逗号分隔。",
                    "Enter comma-separated domains, IPs or CIDRs. Domains include subdomains.",
                    "ドメイン、IPv4、IPv6、CIDR をカンマで区切って入力します。サブドメインも対象です。",
                    "도메인, IPv4, IPv6 또는 CIDR을 쉼표로 구분해 입력하세요. 도메인에는 하위 도메인도 포함됩니다.",
                ))
                .mb(px(3.)),
            )
            .child(field(tr("直连规则", "Direct", "直接接続", "직접 연결"), DIRECT))
            .child(field(tr("强制代理", "Proxy", "プロキシ経由", "프록시 강제 사용"), PROXY))
            .child(field(tr("拒绝访问", "Block", "ブロック", "차단"), BLOCK))
            .child(
                section("DNS")
                    .h(px(44.))
                    .mt(px(6.))
                    .border_t_1()
                    .border_color(rgb(LINE)),
            )
            .child(
                hint(tr(
                    "填写内核本地解析使用的 DNS 服务器 IP。直连 DNS 需配合直连域名使用。",
                    "Enter DNS server IPs for local lookups. Direct DNS requires a domain in Direct.",
                    "ローカルで使う DNS サーバーの IP を入力します。直接接続用 DNS には直接接続のドメイン指定が必要です。",
                    "로컬에서 사용할 DNS 서버 IP를 입력하세요. 직접 연결용 DNS를 사용하려면 직접 연결 도메인을 지정하세요.",
                ))
                .mb(px(3.)),
            )
            .child(field(tr("默认 DNS", "Default DNS", "既定の DNS", "기본 DNS"), DNS))
            .child(field(tr("直连 DNS", "Direct DNS", "直接接続用 DNS", "직접 연결용 DNS"), INTERNAL))
    }

    fn page_buttons(&self, len: usize, step: usize, cx: &mut Context<Self>) -> Div {
        let last = len.saturating_sub(1) / step;
        page_controls(
            (self.extra.offset / step).min(last),
            last,
            cx,
            move |v, page| {
                v.extra.offset = page * step;
            },
        )
    }

    fn traffic(&self, cx: &mut Context<Self>) -> Div {
        const ROWS_PER_PAGE: usize = 7;
        let d = &self.extra.data;
        let history = self.extra.history;
        let len = if history {
            d.history.len()
        } else {
            d.connections.len()
        };
        let mut stats = row()
            .w_full()
            .h(px(74.))
            .border_b_1()
            .border_color(rgb(LINE));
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

        let mut tabs = choices().w(px(240.));
        for (id, label, daily) in [
            (
                "active",
                tr("活动连接", "Connections", "接続中", "활성 연결"),
                false,
            ),
            (
                "days",
                tr("每日流量 · UTC", "Daily · UTC", "日別 · UTC", "일별 · UTC"),
                true,
            ),
        ] {
            tabs = tabs.child(option(id, label, history == daily, cx, move |v, _, _| {
                v.extra.history = daily;
                v.extra.offset = 0;
            }));
        }

        let mut page = column()
            .child(heading(tr("流量", "Traffic", "通信量", "트래픽")))
            .child(stats)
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

        let mut header = line().h(px(32.)).px(px(8.)).bg(rgb(SUBTLE));
        if history {
            header = header.child(hint(tr("日期", "Date", "日付", "날짜")).flex_1());
        } else {
            header = header
                .child(hint(tr("本地端口", "Local port", "ローカルポート", "로컬 포트")).flex_1())
                .child(
                    hint(tr("时长", "Duration", "接続時間", "연결 시간"))
                        .w(px(74.))
                        .text_right(),
                );
        }
        header = header
            .child(
                hint(tr("上传", "Sent", "送信量", "전송량"))
                    .w(px(94.))
                    .text_right(),
            )
            .child(
                hint(tr("下载", "Received", "受信量", "수신량"))
                    .w(px(94.))
                    .text_right(),
            );
        if !history {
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
            let message = if history {
                tr(
                    "暂无流量记录",
                    "No traffic history yet",
                    "通信履歴はまだありません",
                    "아직 트래픽 기록이 없습니다",
                )
            } else if self.extra.tun {
                tr(
                    "TUN 仅统计网卡流量。可在设置中关闭 TUN，切回本地代理。",
                    "TUN shows adapter totals. Turn it off in Settings to return to the local proxy.",
                    "TUN ではアダプターの合計通信量を表示します。設定で TUN をオフにすると通常モードに戻ります。",
                    "TUN은 어댑터의 총 트래픽만 표시합니다. 설정에서 TUN을 끄면 로컬 프록시로 돌아갑니다.",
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
            for day in d.history.iter().skip(skip).take(ROWS_PER_PAGE) {
                page = page.child(
                    entry()
                        .child(mono(day.date.clone(), 13., INK).flex_1())
                        .child(volume(day.up))
                        .child(volume(day.down)),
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

    fn logs(&self, cx: &mut Context<Self>) -> Div {
        const EVENTS_PER_PAGE: usize = 12;
        let logs = &self.extra.logs;
        let mut page = column()
            .child(heading(tr("日志", "Logs", "ログ", "로그")).child(action(
                "clear",
                tr("清空", "Clear", "クリア", "지우기"),
                false,
                cx,
                |v, _, _| {
                    v.extra.logs.clear();
                    v.extra.offset = 0;
                },
            )))
            .child(
                line()
                    .min_h(px(36.))
                    .mb(px(8.))
                    .child(hint(tr(
                        "仅保留最近 200 条事件，退出后清空。",
                        "The last 200 events are kept until you quit.",
                        "直近 200 件のイベントを保持し、終了時に消去します。",
                        "최근 이벤트 200개만 보관하며 앱을 종료하면 삭제됩니다.",
                    )))
                    .child(self.page_buttons(logs.len(), EVENTS_PER_PAGE, cx)),
            )
            .child(
                row()
                    .h(px(32.))
                    .px(px(8.))
                    .bg(rgb(SUBTLE))
                    .child(
                        hint(tr("时间 · UTC", "Time · UTC", "時刻 · UTC", "시간 · UTC")).w(px(92.)),
                    )
                    .child(hint(tr("事件", "Event", "イベント", "이벤트"))),
            );

        if logs.is_empty() {
            return page.child(row().h(px(116.)).justify_center().child(hint(tr(
                "本次运行暂无日志",
                "No events this session",
                "今回のセッションにログはありません",
                "이번 세션에 로그가 없습니다",
            ))));
        }
        for (msg, err) in logs.iter().skip(self.extra.offset).take(EVENTS_PER_PAGE) {
            let (time, message) = msg.split_once("    ").unwrap_or(("", msg));
            page = page.child(
                row()
                    .items_start()
                    .px(px(8.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(rgb(RULE))
                    .child(
                        mono(time.to_owned(), 12., MUTED)
                            .line_height(px(20.))
                            .w(px(92.))
                            .flex_none(),
                    )
                    .child(
                        text(message.to_owned(), 13., if *err { DANGER } else { INK })
                            .min_w(px(0.))
                            .flex_1()
                            .whitespace_normal(),
                    ),
            );
        }
        page
    }
}
