use super::*;

mod chart;

const COLUMN_GAP: f32 = 24.;

fn rate(value: u64) -> String {
    format!("{}/s", bytes(value))
}

fn speed_readout(icon: IconName, tint: Tone, label: &'static str, value: u64) -> Div {
    row()
        .flex_1()
        .gap(px(12.))
        .child(
            row()
                .size(px(36.))
                .rounded(px(9.))
                .justify_center()
                .bg(rgb(tint).opacity(0.10))
                .child(glyph(icon, 20., tint)),
        )
        .child(
            column()
                .child(text(label, 13., MUTED))
                .child(mono(rate(value), 23., tint).font_weight(FontWeight::SEMIBOLD)),
        )
}

impl Dashboard {
    pub(super) fn home(&self, cx: &mut Context<Self>) -> Div {
        let title = tr("实时速度", "Live speed", "リアルタイム速度", "실시간 속도");
        let upload = tr("上传速度", "Upload", "送信速度", "업로드 속도");
        let download = tr("下载速度", "Download", "受信速度", "다운로드 속도");
        let data = &self.extra.data;
        let body = column()
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .child(
                row()
                    .h(px(64.))
                    .justify_between()
                    .child(bold(title, 20., INK))
                    .child(text(
                        tr("最近 3 分钟", "Last 3 minutes", "直近 3 分間", "최근 3분"),
                        12.,
                        MUTED,
                    )),
            )
            .child(
                row()
                    .h(px(72.))
                    .child(speed_readout(IconName::ArrowUp, ACCENT, upload, data.tx))
                    .child(separator().h(px(36.)).mr(px(COLUMN_GAP)))
                    .child(speed_readout(
                        IconName::ArrowDown,
                        POSITIVE,
                        download,
                        data.rx,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .my(px(24.))
                    .child(chart::speed_chart(
                        &self.extra.speeds,
                        upload,
                        download,
                        title,
                    )),
            )
            .child(self.session_summary(cx));

        column().size_full().child(self.connection(cx)).child(body)
    }

    fn session_summary(&self, cx: &mut Context<Self>) -> Div {
        let mut summary = row()
            .h(px(86.))
            .flex_none()
            .border_t_1()
            .border_color(rgb(LINE));
        let label = tr("流量详情", "Traffic details", "通信量の詳細", "트래픽 상세");
        let details = quiet()
            .px(px(6.))
            .mr(px(-6.))
            .id("traffic-details")
            .role(Role::Button)
            .aria_label(label)
            .child(text(label, 13., ACCENT))
            .child(glyph(IconName::ChevronRight, 14., ACCENT))
            .on_click(cx.listener(|v, _, w, cx| v.screen(Screen::Traffic, w, cx)));
        if self.store.data.nodes.is_empty() && !self.can_run() {
            for (id, label, feeds) in [
                (
                    "add-nodes",
                    tr("添加节点", "Add nodes", "ノードを追加", "노드 추가"),
                    false,
                ),
                (
                    "add-feed",
                    tr("添加订阅", "Add feed", "購読を追加", "구독 추가"),
                    true,
                ),
            ] {
                summary = summary.child(button(label, !feeds).mr(px(10.)).id(id).on_click(
                    cx.listener(move |v, _, w, cx| {
                        v.toggle_tab(feeds);
                        v.screen(Screen::Library, w, cx);
                    }),
                ));
            }
            return summary.child(div().flex_1()).child(details);
        }

        let total = |label: &'static str, value| {
            column()
                .flex_1()
                .gap(px(4.))
                .child(text(label, 12., MUTED))
                .child(mono(bytes(value), 15., INK).font_weight(FontWeight::SEMIBOLD))
        };
        let sent = tr("本次上传", "Sent", "今回の送信量", "세션 전송량");
        let received = tr("本次下载", "Received", "今回の受信量", "세션 수신량");
        summary
            .gap(px(COLUMN_GAP))
            .child(total(sent, self.extra.data.up))
            .child(
                row()
                    .flex_1()
                    .child(total(received, self.extra.data.down))
                    .child(details),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Extra, SPEED_WINDOW, Screen, monitor};
    use std::time::{Duration, Instant};

    fn sample(tx: u64, rx: u64) -> monitor::Snapshot {
        monitor::Snapshot {
            tx,
            rx,
            ..Default::default()
        }
    }

    #[test]
    fn three_minute_window_keeps_idle_samples_and_neighbouring_points() {
        let mut extra = Extra::default();
        let start = Instant::now();
        assert!(extra.screen == Screen::Home);
        assert_eq!(SPEED_WINDOW, Duration::from_secs(180));
        assert_eq!(crate::service::SAMPLE_PERIOD, Duration::from_secs(1));
        assert!(extra.speeds.is_empty());

        for second in 0..=200 {
            extra.record_traffic(sample(0, second), start + Duration::from_secs(second));
        }
        assert_eq!(extra.speeds.front().unwrap().rx, 14);
        assert_eq!(extra.speeds.len(), 187);
        assert_eq!(extra.speeds.back().unwrap().rx, 200);
        extra.record_traffic(sample(0, 0), start + Duration::from_secs(600));
        assert_eq!(extra.speeds.len(), 1);
    }

    #[test]
    fn restarting_clears_session_values_and_preserves_daily_history() {
        let mut extra = Extra::default();
        let mut data = sample(10, 20);
        let key = Some(monitor::NodeKey::new(1, "first"));
        extra.data.node = key;
        data.node = key;
        data.up = 100;
        data.down = 200;
        data.history.push(monitor::Day::default());
        data.connections.push(monitor::Connection::default());
        extra.record_traffic(data, Instant::now());
        extra.reset_traffic();
        assert_eq!(extra.data.node, key);
        assert!(extra.speeds.is_empty());
        assert!(extra.data.connections.is_empty());
        assert_eq!((extra.data.tx, extra.data.rx), (0, 0));
        assert_eq!((extra.data.up, extra.data.down), (0, 0));
        assert_eq!(extra.data.history.len(), 1);
    }

    #[test]
    fn stale_samples_do_not_cross_node_or_selection_boundaries() {
        let first = Some(monitor::NodeKey::new(1, "same"));
        let second = Some(monitor::NodeKey::new(2, "same"));
        let mut extra = Extra {
            screen: Screen::Traffic,
            traffic_day: Some("2026-03-18".into()),
            offset: 7,
            ..Default::default()
        };
        extra.data.node = second;
        let mut data = sample(10, 20);
        data.node = first;
        data.history.push(monitor::Day::default());
        data.connections.push(monitor::Connection::default());
        extra.record_traffic(data.clone(), Instant::now());
        assert!(extra.data.history.is_empty());
        assert!(extra.data.connections.is_empty());
        assert!(extra.speeds.is_empty());
        data.node = second;
        extra.record_traffic(data.clone(), Instant::now());
        assert_eq!(extra.speeds.len(), 1);
        extra.select_node(None);
        extra.record_traffic(data, Instant::now());
        assert!(extra.traffic_day.is_none());
        assert_eq!(extra.offset, 0);
        assert!(extra.speeds.is_empty());
        assert!(extra.data.connections.is_empty());
        assert!(extra.data.history.is_empty());
    }
}
