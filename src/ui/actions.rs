use super::*;
impl Dashboard {
    pub(super) fn tray_ready(&self) -> bool {
        self.store.data.minimize && self.tray.as_ref().is_some_and(Tray::available)
    }
    pub(super) fn log(&mut self) {
        if tray::english()
            && self
                .message
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
        {
            let s = &self.message;
            self.message = if s.contains("密码") {
                "Check the backup password (10–256 characters) and file."
            } else if s.contains("订阅") {
                "Feed update failed. Check the URL, connection and node format."
            } else if s.contains("端口") {
                "Check port availability and core settings."
            } else if s.contains("二维码") {
                "No supported QR code found."
            } else if s.contains("TUN") {
                "TUN failed. Check privileges, adapter and bundled files."
            } else if s.contains("代理") {
                "Check system proxy settings and desktop permissions."
            } else if s.contains("Xray") {
                "Check the Xray executable and configuration."
            } else if s.contains("DNS") {
                "Check the DNS server IPs and domains in Direct."
            } else if s.contains("保存") {
                "Could not save changes. Check input and permissions."
            } else {
                "Operation failed. Check input, files and permissions."
            }
            .to_owned();
        }
        let t = catalog::now() % 86400;
        self.extra.logs.push_front((
            format!(
                "{:02}:{:02}:{:02}    {}",
                t / 3600,
                t / 60 % 60,
                t % 60,
                self.message
            ),
            self.error,
        ));
        self.extra.logs.truncate(200);
    }
    pub(super) fn bind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            self.extra.wayland = HasWindowHandle::window_handle(window)
                .is_ok_and(|handle| matches!(handle.as_raw(), RawWindowHandle::Wayland(_)));
        }
        let db = &self.store.data;
        tray::language(db.english);
        Theme::change(
            if db.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            Some(window),
            cx,
        );
        if let Some(t) = &self.tray {
            t.set_running(self.running());
        }
        let rules = &db.rules;
        let group = db
            .selected
            .and_then(|id| db.groups.get(&id))
            .cloned()
            .unwrap_or_default();
        let values = [
            self.extra.query.clone(),
            group,
            String::new(),
            rules.direct.clone(),
            rules.proxy.clone(),
            rules.blocked.clone(),
            rules.dns.clone(),
            rules.internal_dns.clone(),
        ];
        let hints = [
            tr("搜索名称、地址、分组", "Search or filter group"),
            tr("留空移出分组", "Blank to ungroup"),
            tr(
                "备份密码，至少 10 个字符",
                "Backup password, 10+ characters",
            ),
            "nas.example, 10.20.0.0/16",
            "example.org, 2001:db8::/32",
            "ads.example",
            tr("留空使用系统 DNS", "Blank for system DNS"),
            tr(
                "仅用于直连域名，例如 10.0.0.53",
                "For direct domains only, e.g. 10.0.0.53",
            ),
        ];
        self.extra.fields = values
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(hints[i])
                        .default_value(s)
                        .masked(i == PASSWORD)
                })
            })
            .collect();
        cx.subscribe(
            &self.extra.fields[SEARCH],
            |v, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    v.extra.query = input.read(cx).value().to_string();
                    v.reindex();
                    v.page = 0;
                    v.pending_delete = None;
                    cx.notify();
                }
            },
        )
        .detach();
        self.extra.mode = rules.mode;
        self.extra.lan = rules.lan;
    }
    pub(super) fn screen(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_delete = None;
        self.extra.offset = 0;
        if screen != Screen::Tools {
            self.extra.pending = None;
        }
        self.extra.screen = screen;
        window.focus(&self.focus, cx);
        if screen == Screen::Tools {
            let db = &self.store.data;
            let group = db
                .selected
                .and_then(|id| db.groups.get(&id))
                .cloned()
                .unwrap_or_default();
            self.extra.fields[GROUP].update(cx, |f, cx| f.set_value(group, window, cx));
        } else {
            self.extra.fields[PASSWORD].update(cx, |f, cx| f.set_value("", window, cx));
        }
        cx.notify();
    }
    pub(super) fn value(&self, i: usize, cx: &App) -> String {
        self.extra.fields[i].read(cx).value().to_string()
    }
    pub(super) fn reindex(&mut self) {
        let db = &self.store.data;
        let q = self.extra.query.trim().to_lowercase();
        let mut visible: Vec<_> = db
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                if !q.is_empty() {
                    let node = n.node();
                    let group = db.groups.get(&n.id).map_or("", String::as_str);
                    let feed = n
                        .feed
                        .and_then(|id| db.feed(id))
                        .map(|s| s.name())
                        .unwrap_or_default();
                    if !format!(
                        "{} {} {} {group} {feed}",
                        node.name,
                        node.address,
                        node.protocol()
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
            2 => visible.sort_by_key(|i| score(i).ms.unwrap_or(u64::MAX)),
            3 => visible.sort_by_key(|i| std::cmp::Reverse(score(i).speed.unwrap_or(0))),
            4 => visible.sort_by_key(|&i| db.groups.get(&db.nodes[i].id)),
            _ => {}
        }
        self.extra.visible = visible;
        self.page = self.page.min(self.last());
    }
    pub(super) fn add_links(&mut self, links: Vec<String>) -> Result<()> {
        let mut next = self.store.data.clone();
        let first = next.nodes.len();
        let count = next.manual(links);
        ensure!(
            count != 0,
            tr("这些节点已经在列表里了", "These nodes are already saved.")
        );
        if self.state == State::Idle {
            next.selected = Some(next.nodes[first].id);
        }
        if self.commit(next) {
            self.reveal();
            self.extra.screen = Screen::Home;
            self.notice(if tray::english() {
                format!("Saved {count} new nodes.")
            } else {
                format!("已保存 {count} 个新节点。")
            });
        }
        Ok(())
    }
    pub(super) fn group(&mut self, cx: &App) {
        let mut db = self.store.data.clone();
        let Some(id) = db.selected else {
            self.fail(tr("请先选择节点", "Select a node first."));
            return;
        };
        let name = self.value(GROUP, cx).trim().to_owned();
        if name.is_empty() {
            db.groups.remove(&id);
        } else {
            db.groups.insert(id, name);
        }
        if self.commit(db) {
            self.notice(tr(
                "已更新分组，可在首页搜索分组名。",
                "Group saved. Search by group on Home.",
            ));
        }
    }
    pub(super) fn save_rules(&mut self, cx: &App) {
        if self.state != State::Idle {
            self.fail(tr(
                "请先停止代理再应用分流设置",
                "Stop the proxy before applying routes.",
            ));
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
            self.fail(if tray::english() {
                "Check the domains, IPs, CIDRs and DNS settings.".into()
            } else {
                err.to_string()
            });
            return;
        }
        if self.commit(db) {
            self.notice(tr(
                "已保存分流设置，下次启动时生效。",
                "Routing saved for the next start.",
            ));
        }
    }
    pub(super) fn transfer(
        &mut self,
        job: impl FnOnce() -> Result<Import> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.extra.transferring {
            return;
        }
        self.extra.transferring = true;
        self.extra.pending = None;
        self.notice(tr("正在处理文件…", "Processing…"));
        let task = cx.background_executor().spawn(async move { job() });
        cx.spawn(async move |this, cx| {
            let output = task.await;
            let _ = this.update(cx, |v, cx| {
                v.extra.transferring = false;
                match output {
                    Ok(Import::Saved) => {
                        v.notice(tr("已导出加密备份。", "Encrypted backup saved."))
                    }
                    Ok(Import::Links(links)) => {
                        if let Err(e) = v.add_links(links) {
                            v.fail(e.to_string());
                        }
                    }
                    Ok(Import::Backup(data)) => {
                        v.extra.screen = Screen::Tools;
                        v.extra.pending = Some(*data);
                        v.notice(tr(
                            "恢复会替换现有节点、订阅与设置，请确认。",
                            "Restore will replace nodes, feeds and settings. Confirm to proceed.",
                        ));
                    }
                    Err(e) => v.fail(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn choose(&mut self, export: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.extra.transferring {
            return;
        }
        let pw = self.value(PASSWORD, cx);
        if export && !(10..=256).contains(&pw.chars().count()) {
            self.fail(tr(
                "请设置 10 到 256 个字符的备份密码",
                "Use a backup password of 10–256 characters.",
            ));
            return;
        }
        self.extra.fields[PASSWORD].update(cx, |f, cx| f.set_value("", window, cx));
        let load = (!export).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            })
        });
        let save = export.then(|| {
            cx.prompt_for_new_path(
                &std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                    .map(std::path::PathBuf::from)
                    .unwrap_or_default(),
                Some("RayKoi.raykoi"),
            )
        });
        cx.spawn(async move |this, cx| {
            let path = if let Some(dialog) = load {
                dialog
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .map(|p| p.and_then(|mut files| files.pop()))
            } else {
                save.unwrap().await.ok().and_then(Result::ok)
            };
            let _ = this.update(cx, |v, cx| {
                if let Some(Some(path)) = path {
                    if export {
                        let data = v.store.data.clone();
                        v.transfer(move || transfer::save(&path, &pw, &data), cx);
                    } else {
                        v.transfer(move || transfer::read(&path, &pw), cx);
                    }
                } else if path.is_none() {
                    v.fail(tr(
                        "无法打开文件选择器，请检查桌面门户",
                        "File dialog unavailable. Check your desktop portal.",
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state != State::Idle || self.fetching || self.extra.cancel.is_some() {
            self.fail(tr(
                "请先停止代理、订阅更新和测速",
                "Stop the proxy and finish feed updates and tests.",
            ));
            return;
        }
        if let Some(db) = self.extra.pending.take()
            && self.commit(db)
        {
            self.extra.tun = false;
            self.extra.query.clear();
            self.extra.scores.clear();
            self.retry_after.clear();
            self.reindex();
            self.reveal();
            self.bind(window, cx);
            self.extra.screen = Screen::Home;
            self.notice(tr(
                "已恢复。系统代理、自动更新和 TUN 均已关闭。",
                "Restored. System proxy, auto-refresh and TUN are off.",
            ));
        }
    }

    pub(super) fn test(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.extra.cancel.is_some() {
            return;
        }
        if self.extra.tun && self.state != State::Idle {
            self.fail(tr("请先停止 TUN", "Stop TUN first."));
            return;
        }
        let db = &self.store.data;
        let jobs: Vec<_> = self
            .extra
            .visible
            .iter()
            .map(|&i| &db.nodes[i])
            .filter(|n| kind != Kind::Download || Some(n.id) == db.selected)
            .map(|n| (n.id, n.link.clone()))
            .collect();
        if jobs.is_empty() {
            self.fail(tr(
                "筛选结果中没有待测节点",
                "No matching nodes. Check the current filter.",
            ));
            return;
        }
        self.extra.progress = (0, jobs.len());
        let cancel = Arc::new(AtomicBool::new(false));
        self.extra.cancel = Some(cancel.clone());
        let (tx, rx) = async_channel::bounded(4);
        let worker_cancel = cancel.clone();
        let worker = thread::Builder::new()
            .name("node-check".into())
            .spawn(move || {
                for (id, link) in jobs {
                    if worker_cancel.load(Ordering::Relaxed) || tx.is_closed() {
                        break;
                    }
                    let result = probe::check(&link, kind).ok();
                    if tx.send_blocking((id, link, result)).is_err() {
                        break;
                    }
                }
            });
        if worker.is_err() {
            self.extra.cancel = None;
            self.fail(tr("无法启动测速", "Could not start checks."));
            return;
        }
        let selected = db.selected;
        self.notice(tr("正在测试连接…", "Testing connections…"));
        cx.spawn(async move |this, cx| {
            let mut passed = Vec::new();
            while let Ok((id, link, result)) = rx.recv().await {
                if this
                    .update(cx, |v, cx| {
                        v.extra.progress.0 += 1;
                        if v.store
                            .data
                            .nodes
                            .iter()
                            .any(|n| n.id == id && n.link == link)
                        {
                            let score = v.extra.scores.entry(id).or_default();
                            if kind == Kind::Download {
                                score.speed = result;
                            } else {
                                score.ms = result;
                            }
                            score.failed = result.is_none();
                            if let Some(value) = result {
                                passed.push((value, id, link));
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |v, cx| {
                v.extra.cancel = None;
                v.reindex();
                let best = passed
                    .into_iter()
                    .filter(|(_, id, link)| {
                        v.store
                            .data
                            .nodes
                            .iter()
                            .any(|n| n.id == *id && &n.link == link)
                    })
                    .min_by_key(|x| x.0);
                if cancel.load(Ordering::Relaxed) {
                    v.notice(tr("已取消测速", "Checks canceled."));
                } else if let Some((_, id, _)) = best {
                    if kind == Kind::Fastest && v.store.data.selected == selected && !v.busy() {
                        v.select(id);
                        v.reveal();
                        v.extra.screen = Screen::Home;
                    } else {
                        v.notice(tr(
                            "测试完成，请在节点列表查看结果。",
                            "Checks finished. See results on Home.",
                        ));
                    }
                } else {
                    v.fail(tr(
                        "无可用测试结果，请检查节点或测试服务",
                        "No successful checks. Verify nodes or test service.",
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }
}
