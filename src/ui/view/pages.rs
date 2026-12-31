use super::*;

mod traffic;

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
            Screen::Routes => self.routes(cx),
            Screen::Traffic => self.traffic(cx),
            Screen::Logs => self.logs(cx),
            Screen::Home | Screen::Library | Screen::Preferences => unreachable!(),
        };
        page.w_full().flex_none().px(px(24.)).pb(px(24.))
    }

    fn field(&self, i: usize) -> Div {
        div()
            .flex_1()
            .min_w(px(0.))
            .child(Input::new(&self.extra.fields[i]).cleanable(true))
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
