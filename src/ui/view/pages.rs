use super::*;

fn action(
    id: &'static str,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &mut Context<Dashboard>,
    f: impl Fn(&mut Dashboard, &mut Window, &mut Context<Dashboard>) + 'static,
) -> impl IntoElement {
    pill(label, selected)
        .id(id)
        .on_click(cx.listener(move |v, _, window, cx| {
            f(v, window, cx);
            cx.notify();
        }))
}
fn line() -> Div {
    row().w_full().gap(px(12.)).justify_between()
}
fn block() -> Div {
    panel().p(px(20.)).gap(px(12.))
}
fn title(label: &'static str) -> Div {
    bold(label, 17., INK)
}
fn hint(label: impl Into<SharedString>) -> Div {
    text(label, 13., MUTED).truncate()
}
fn fraction(n: usize, total: usize, step: usize) -> String {
    format!("{} / {}", n / step + 1, total.saturating_sub(1) / step + 1)
}
impl Dashboard {
    pub(super) fn navigation(&self, cx: &mut Context<Self>) -> Div {
        let mut nav = row().gap(px(4.));
        for (id, label, screen) in [
            ("home", tr("首页", "Home"), Screen::Home),
            ("tools", tr("工具", "Tools"), Screen::Tools),
            ("routes", tr("分流", "Routes"), Screen::Routes),
            ("traffic", tr("流量", "Traffic"), Screen::Traffic),
            ("logs", tr("日志", "Logs"), Screen::Logs),
            ("prefs", tr("设置", "Settings"), Screen::Preferences),
        ] {
            nav = nav.child(action(
                id,
                label,
                screen == self.extra.screen,
                cx,
                move |v, w, cx| v.screen(screen, w, cx),
            ));
        }
        nav
    }
    pub(super) fn mode_label(&self, mode: Mode) -> &'static str {
        match mode {
            Mode::Proxy => tr("全局代理", "Proxy all"),
            Mode::Direct => tr("全局直连", "Direct"),
            Mode::Rules => tr("自定义规则", "Rules"),
            Mode::China => tr("国内直连", "China direct"),
        }
    }
    pub(super) fn page_view(&self, cx: &mut Context<Self>) -> Div {
        let page = match self.extra.screen {
            Screen::Tools => self.tools(cx),
            Screen::Routes => self.routes(cx),
            Screen::Traffic => self.traffic(cx),
            Screen::Logs => self.logs(cx),
            Screen::Preferences => self.preferences(cx),
            _ => unreachable!(),
        };
        column().w_full().h(px(530.)).child(page)
    }
    fn field(&self, i: usize) -> Div {
        div()
            .flex_1()
            .min_w(px(0.))
            .child(Input::new(&self.extra.fields[i]).cleanable(true))
    }
    fn tools(&self, cx: &mut Context<Self>) -> Div {
        let db = &self.store.data;
        let current = db
            .current()
            .map(|n| n.node().name)
            .unwrap_or_else(|| tr("未选择节点", "No selection").to_owned());
        let size = self.extra.visible.len();
        let (done, total) = self.extra.progress;
        let mut tests = row().gap(px(10.));
        if self.extra.cancel.is_some() {
            tests = tests
                .child(bold(format!("{done} / {total}"), 14., TEAL))
                .child(action(
                    "cancel-tests",
                    tr("取消测试", "Cancel"),
                    false,
                    cx,
                    |v, _, _| {
                        if let Some(cancel) = &v.extra.cancel {
                            cancel.store(true, Ordering::Relaxed);
                        }
                    },
                ));
        } else {
            for (id, label, kind) in [
                ("latency", tr("批量延迟", "Latency"), Kind::Latency),
                ("fastest", tr("自动优选", "Select fastest"), Kind::Fastest),
                ("speed", tr("选中节点测速", "Download test"), Kind::Download),
            ] {
                tests = tests.child(action(id, label, false, cx, move |v, _, cx| {
                    v.test(kind, cx)
                }));
            }
        }
        let mut files = block()
            .child(title(tr("文件与二维码", "Files and QR codes")))
            .child(hint(tr(
                "导入节点文本、二维码图片或加密备份。可在首页按 Ctrl + V 导入剪贴板图片。",
                "Open a link list, QR image or backup. Paste an image with Ctrl + V on Home.",
            )));
        if let Some(data) = &self.extra.pending {
            files = files.child(
                line()
                    .child(hint(format!(
                        "{} {}   ·   {} {}",
                        data.nodes.len(),
                        tr("个节点", "nodes"),
                        data.feeds.len(),
                        tr("个订阅", "feeds")
                    )))
                    .child(action(
                        "cancel-backup",
                        tr("取消", "Cancel"),
                        false,
                        cx,
                        |v, _, _| v.extra.pending = None,
                    ))
                    .child(action(
                        "restore",
                        tr("确认替换当前配置", "Replace profile"),
                        true,
                        cx,
                        |v, w, cx| v.restore(w, cx),
                    )),
            );
        } else {
            files = files.child(
                line()
                    .child(self.field(PASSWORD))
                    .child(action(
                        "load",
                        tr("导入文件", "Import file"),
                        false,
                        cx,
                        |v, w, cx| v.choose(false, w, cx),
                    ))
                    .child(action(
                        "backup",
                        tr("导出加密备份", "Export backup"),
                        true,
                        cx,
                        |v, w, cx| v.choose(true, w, cx),
                    )),
            );
        }
        column().gap(px(14.))
        .child(block().child(line().child(title(tr("选中节点","Selected node"))).child(hint(current)))
            .child(line().child(self.field(GROUP)).child(action("group",tr("保存分组","Save group"),true,cx,|v,_,cx|v.group(cx)))))
        .child(block().child(line().child(title(tr("连接测试","Connection tests"))).child(hint(format!("{}  {size}",tr("筛选范围","Filtered nodes")))))
            .child(hint(tr("首字节延迟使用 www.gstatic.com，优选会切换到最快的可用节点。","Latency uses www.gstatic.com. Select fastest switches to the lowest first-byte time.")))
            .child(hint(tr("测速通过选中节点从 speed.cloudflare.com 下载 3 MB，会消耗流量。","Download test uses 3 MB via the selected node at speed.cloudflare.com.")))
            .child(tests)).child(files)
    }
    fn routes(&self, cx: &mut Context<Self>) -> Div {
        let mut modes = row().gap(px(8.));
        for (id, m) in [
            ("all", Mode::Proxy),
            ("direct", Mode::Direct),
            ("rules", Mode::Rules),
            ("china", Mode::China),
        ] {
            modes = modes.child(action(
                id,
                self.mode_label(m),
                m == self.extra.mode,
                cx,
                move |v, _, _| v.extra.mode = m,
            ));
        }
        let mut form=block()
            .child(line().child(title(tr("分流模式","Routing mode"))).child(modes))
            .child(hint(tr("自定义和国内直连模式按拒绝、直连、代理、局域网、国内的顺序匹配，未命中走代理。","Rules and China direct check Block, Direct, Proxy, LAN, then China. Default is proxy.")))
            .child(hint(tr("域名匹配自身和子域名，支持 IPv4、IPv6 及 CIDR。多个值用逗号分隔。","Use domains (including subdomains), IPs or CIDRs, separated by commas.")));
        for (label, i) in [
            (tr("直连规则", "Direct"), DIRECT),
            (tr("强制代理", "Proxy"), PROXY),
            (tr("拒绝访问", "Block"), BLOCK),
            (tr("默认 DNS", "Default DNS"), DNS),
            (tr("直连 DNS", "Direct DNS"), INTERNAL),
        ] {
            form = form.child(
                line()
                    .child(bold(label, 14., INK).w(px(152.)))
                    .child(self.field(i)),
            );
        }
        form.child(hint(tr(
            "DNS 仅用于内核本地解析，填 IP 地址。全局模式不应用自定义分流规则。",
            "DNS IPs are used for local Xray lookups. Global modes ignore custom routes.",
        )))
        .child(
            line()
                .child(action(
                    "lan",
                    if self.extra.lan {
                        tr("✓ 局域网直连", "✓ Bypass LAN")
                    } else {
                        tr("局域网直连", "Bypass LAN")
                    },
                    self.extra.lan,
                    cx,
                    |v, _, _| v.extra.lan = !v.extra.lan,
                ))
                .child(action(
                    "apply",
                    tr("保存分流设置", "Save routes"),
                    true,
                    cx,
                    |v, _, cx| v.save_rules(cx),
                )),
        )
    }
    fn page_buttons(&self, len: usize, step: usize, cx: &mut Context<Self>) -> Div {
        let n = self.extra.offset.min(len.saturating_sub(1) / step * step);
        row()
            .gap(px(9.))
            .child(action(
                "less",
                tr("上一页", "Back"),
                false,
                cx,
                move |v, _, _| v.extra.offset = n.saturating_sub(step),
            ))
            .child(hint(fraction(n, len, step)))
            .child(action(
                "more",
                tr("下一页", "Next"),
                false,
                cx,
                move |v, _, _| v.extra.offset = if n + step < len { n + step } else { n },
            ))
    }
    fn traffic(&self, cx: &mut Context<Self>) -> Div {
        let d = &self.extra.data;
        let history = self.extra.history;
        let len = if history {
            d.history.len()
        } else {
            d.connections.len()
        };
        let mut stats = row().gap(px(12.));
        for (label, value) in [
            (tr("上传", "Upload"), format!("{}/s", bytes(d.tx))),
            (tr("下载", "Download"), format!("{}/s", bytes(d.rx))),
            (tr("本次上传", "Sent"), bytes(d.up)),
            (tr("本次下载", "Received"), bytes(d.down)),
        ] {
            stats = stats.child(
                panel()
                    .flex_1()
                    .p(px(14.))
                    .gap(px(5.))
                    .child(hint(label))
                    .child(bold(value, 18., INK)),
            );
        }
        let mut rows = block().child(
            line()
                .child(
                    row()
                        .gap(px(10.))
                        .child(action(
                            "active",
                            tr("活动连接", "Connections"),
                            !history,
                            cx,
                            |v, _, _| {
                                v.extra.history = false;
                                v.extra.offset = 0;
                            },
                        ))
                        .child(action(
                            "days",
                            tr("每日流量 · UTC", "Daily · UTC"),
                            history,
                            cx,
                            |v, _, _| {
                                v.extra.history = true;
                                v.extra.offset = 0;
                            },
                        )),
                )
                .child(self.page_buttons(len, 7, cx)),
        );
        if len == 0 {
            rows = rows.child(hint(if history {
                tr("暂无历史流量", "No history yet")
            } else if self.extra.tun {
                tr(
                    "TUN 仅统计网卡流量，停止代理可断开整场会话。",
                    "TUN shows adapter totals. Stop the proxy to end the session.",
                )
            } else {
                tr("当前没有活动连接", "No active connections")
            }));
        }
        let skip = self.extra.offset.min(len.saturating_sub(1) / 7 * 7);
        if history {
            for d in d.history.iter().skip(skip).take(7) {
                rows = rows.child(
                    line()
                        .h(px(27.))
                        .child(bold(d.date.clone(), 14., INK))
                        .child(hint(format!("↑ {}       ↓ {}", bytes(d.up), bytes(d.down)))),
                );
            }
        } else {
            for conn in d.connections.iter().skip(skip).take(7) {
                let id = conn.id;
                rows = rows.child(
                    line()
                        .h(px(28.))
                        .child(bold(
                            format!("{}   :{}", conn.protocol, conn.port),
                            14.,
                            INK,
                        ))
                        .child(hint(format!(
                            "{} s     ↑ {}     ↓ {}",
                            conn.seconds,
                            bytes(conn.up),
                            bytes(conn.down)
                        )))
                        .child(
                            pill(tr("断开", "Close"), false)
                                .id(("close", id as usize))
                                .on_click(cx.listener(move |v, _, _, _| {
                                    v.service.send(Command::Disconnect(id));
                                })),
                        ),
                );
            }
            if len > 0 {
                rows = rows.child(
                    line()
                        .child(hint(tr("仅列出本地来源端口", "Local source ports only")))
                        .child(action(
                            "drop-all",
                            tr("全部断开", "Close all"),
                            false,
                            cx,
                            |v, _, _| {
                                v.service.send(Command::Disconnect(0));
                            },
                        )),
                );
            }
        }
        let mut page = column().gap(px(12.)).child(stats).child(rows);
        if d.history_error {
            page = page.child(hint(tr(
                "历史流量文件读写失败",
                "Traffic history could not be read or saved.",
            )));
        }
        page
    }
    fn logs(&self, cx: &mut Context<Self>) -> Div {
        let mut page = block()
            .child(
                line()
                    .child(title(tr("会话日志 · UTC", "Session log · UTC")))
                    .child(self.page_buttons(self.extra.logs.len(), 12, cx))
                    .child(action(
                        "clear",
                        tr("清空", "Clear"),
                        false,
                        cx,
                        |v, _, _| {
                            v.extra.logs.clear();
                            v.extra.offset = 0;
                        },
                    )),
            )
            .child(hint(tr(
                "仅保留本次运行的最近 200 条事件，关闭客户端后清除。",
                "The last 200 events are kept in memory until you quit.",
            )));
        for (msg, err) in self.extra.logs.iter().skip(self.extra.offset).take(12) {
            page = page.child(text(msg.clone(), 13., if *err { 0xb63628 } else { INK }).truncate());
        }
        page
    }

    fn preferences(&self, cx: &mut Context<Self>) -> Div {
        let d = &self.store.data;
        let mut page = block().child(line().child(title(tr("设置", "Settings"))).child(hint(
            format!("RayKoi   {}   ·   Xray-core", env!("CARGO_PKG_VERSION")),
        )));
        for (id, label, on, desc) in [
            (
                "dark",
                tr("深色主题", "Dark theme"),
                d.dark,
                tr("切换浅色或深色外观", "Use light or dark colors"),
            ),
            (
                "lang",
                "English",
                d.english,
                tr("界面语言 · 简体中文", "Interface language · English"),
            ),
            (
                "launch",
                tr("登录时启动", "Start at login"),
                self.extra.autostart,
                tr(
                    "仅打开客户端，需手动启动代理",
                    "Opens RayKoi without starting a proxy",
                ),
            ),
            (
                "minimize",
                tr("最小化到托盘", "Minimize to tray"),
                d.minimize,
                tr(
                    "仅在托盘可用时生效，关闭窗口仍会退出",
                    "Requires an available tray. Closing the window still quits.",
                ),
            ),
            (
                "tun",
                tr("TUN 虚拟网卡", "TUN adapter"),
                self.extra.tun,
                if self.proxy_supported {
                    tr(
                        "仅本次运行，启动时请求管理员权限，需先关闭系统代理",
                        "This session only. Disable system proxy first. Requires elevation.",
                    )
                } else {
                    tr(
                        "仅本次运行，启动时请求管理员权限",
                        "This session only. Requires elevation.",
                    )
                },
            ),
        ] {
            #[cfg(target_os = "linux")]
            let desc = if id == "minimize" && self.extra.wayland {
                tr(
                    "用于 RayKoi 的最小化按钮，托盘可用时生效。",
                    "Applies to the RayKoi minimize button when a tray is available.",
                )
            } else {
                desc
            };
            page = page.child(
                line()
                    .h(px(60.))
                    .cursor_pointer()
                    .id(id)
                    .child(
                        column()
                            .gap(px(4.))
                            .child(bold(label, 15., INK))
                            .child(hint(desc)),
                    )
                    .child(switch(on))
                    .on_click(cx.listener(move |v, _, window, cx| {
                        let mut db = v.store.data.clone();
                        match id {
                            "launch" => match autostart::set(!on) {
                                Ok(()) => {
                                    v.extra.autostart = autostart::enabled();
                                    v.notice(tr("已更新登录启动项", "Login preference updated."));
                                }
                                Err(e) => v.fail(e.to_string()),
                            },
                            "tun" => {
                                if v.state != State::Idle {
                                    v.fail(tr("请先停止代理。", "Stop the proxy first."));
                                } else if v.system_proxy_enabled() {
                                    v.fail(tr(
                                        "请先关闭系统代理自动切换。",
                                        "Turn off system proxy first.",
                                    ));
                                } else {
                                    v.extra.tun = !on;
                                    v.notice(tr(
                                        "已更新本次会话的代理模式。",
                                        "Session mode updated.",
                                    ));
                                }
                            }
                            _ => {
                                match id {
                                    "lang" => db.english = !on,
                                    "dark" => db.dark = !on,
                                    _ => db.minimize = !on,
                                }
                                if v.commit(db) {
                                    v.bind(window, cx);
                                    v.notice(tr("偏好设置已保存。", "Preferences saved."));
                                }
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        page.child(hint(tr(
            "TUN 保留系统 DNS 和局域网路由。详细行为请查看 docs/tun.md。",
            "TUN retains system DNS and local routes. See docs/tun.md.",
        )))
    }
}
