mod actions;
mod view;
use crate::{
    autostart, monitor,
    probe::{self, Kind, Score},
    routing::{Mode, Rules},
    transfer::{self, Import},
    tray::tr,
};
use gpui_kit::component::{
    Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default, Clone, Copy, PartialEq)]
enum Screen {
    #[default]
    Home,
    Tools,
    Routes,
    Traffic,
    Logs,
    Preferences,
}
#[derive(Default)]
struct Extra {
    screen: Screen,
    fields: Vec<Entity<InputState>>,
    visible: Vec<usize>,
    query: String,
    sort: usize,
    mode: Mode,
    lan: bool,
    tun: bool,
    #[cfg(target_os = "linux")]
    wayland: bool,
    autostart: bool,
    history: bool,
    offset: usize,
    logs: VecDeque<(String, bool)>,
    data: monitor::Snapshot,
    scores: HashMap<Id, Score>,
    progress: (usize, usize),
    cancel: Option<Arc<AtomicBool>>,
    transferring: bool,
    pending: Option<Catalog>,
}
const SEARCH: usize = 0;
const GROUP: usize = 1;
const PASSWORD: usize = 2;
const DIRECT: usize = 3;
const PROXY: usize = 4;
const BLOCK: usize = 5;
const DNS: usize = 6;
const INTERNAL: usize = 7;
use crate::{
    Ports,
    catalog::{self, Catalog, Id},
    node,
    service::{Command, Event, Service},
    store::{self, Store},
    subscription,
    tray::{self, Tray},
    watcher,
};
use anyhow::{Context as _, Result, ensure};
use gpui_kit::*;
use std::{thread, time::Duration};

const ROWS: usize = 4;
#[derive(PartialEq)]
enum State {
    Idle,
    Starting,
    Running(u32),
    Stopping,
}

struct Dashboard {
    extra: Extra,
    ports: Ports,
    store: Store,
    proxy_supported: bool,
    service: Service,
    tray: Option<Tray>,
    state: State,
    focus: FocusHandle,
    feeds: bool,
    page: usize,
    pending_delete: Option<Id>,
    fetching: bool,
    retry_after: std::collections::HashMap<Id, u64>,
    message: String,
    error: bool,
    active: Option<String>,
}

impl Dashboard {
    fn new(
        ports: Ports,
        store: Store,
        service: Service,
        events: async_channel::Receiver<Event>,
        tray: Option<Tray>,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        cx.on_app_quit(|this, _| {
            this.service.shutdown();
            this.tray.take();
            async {}
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |view, cx| {
                        match event {
                            Event::Traffic(data) => {
                                view.extra.data = data;
                                if matches!(view.extra.screen, Screen::Traffic | Screen::Home) {
                                    cx.notify();
                                }
                                return;
                            }
                            Event::Running(pid) => {
                                view.state = State::Running(pid);
                                view.notice(if view.system_proxy_enabled() {
                                    tr(
                                        "本地端口已就绪，系统代理已切换。",
                                        "Ready. System proxy enabled.",
                                    )
                                } else {
                                    tr(
                                        "本地端口已就绪，点击下方地址即可复制。",
                                        "Ready. Click a local address to copy it.",
                                    )
                                });
                            }
                            Event::Stopped => {
                                view.state = State::Idle;
                                view.extra.data = monitor::Snapshot::load();
                                view.active = None;
                                view.notice(tr(
                                    "已停止代理，本地端口已释放。",
                                    "Proxy stopped. Local ports released.",
                                ));
                            }
                            Event::Failed(err) => {
                                view.state = State::Idle;
                                view.extra.data = monitor::Snapshot::load();
                                view.active = None;
                                view.fail(err);
                                if cx.windows().is_empty() {
                                    let dashboard = cx.entity();
                                    cx.defer(move |cx| show(dashboard, cx, false));
                                }
                            }
                        }
                        if let Some(t) = &view.tray {
                            t.set_running(view.running());
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if this.update(cx, |v, cx| v.refresh_due(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut view = Self {
            extra: Extra {
                data: monitor::Snapshot::load(),
                autostart: autostart::enabled(),
                mode: store.data.rules.mode,
                lan: store.data.rules.lan,
                ..Default::default()
            },
            ports,
            store,
            #[cfg(target_os = "linux")]
            proxy_supported: crate::system_proxy::supports_auto_proxy(),
            #[cfg(windows)]
            proxy_supported: true,
            service,
            tray,
            state: State::Idle,
            focus,
            feeds: false,
            page: 0,
            pending_delete: None,
            fetching: false,
            retry_after: Default::default(),
            error: false,
            active: None,
            message: tr(
                "节点和订阅会保存在当前用户的本机配置中。",
                "Nodes and subscriptions are stored in your local profile.",
            )
            .into(),
        };
        view.reindex();
        view.reveal();
        if let Err(e) = watcher::recover() {
            view.fail(e.to_string());
        }
        view
    }

    fn running(&self) -> bool {
        matches!(self.state, State::Running(_))
    }
    fn busy(&self) -> bool {
        matches!(self.state, State::Starting | State::Stopping)
    }
    fn notice(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.error = false;
        self.log();
    }
    fn fail(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.error = true;
        self.log();
    }
    fn commit(&mut self, next: Catalog) -> bool {
        match self.store.commit(next) {
            Ok(()) => {
                self.reindex();
                true
            }
            Err(e) => {
                self.fail(format!("更改未保存。{e}"));
                false
            }
        }
    }
    fn total(&self) -> usize {
        if self.feeds {
            self.store.data.feeds.len()
        } else {
            self.extra.visible.len()
        }
    }
    fn last(&self) -> usize {
        self.total().saturating_sub(1) / ROWS
    }
    fn reveal(&mut self) {
        self.feeds = false;
        self.page = self
            .extra
            .visible
            .iter()
            .position(|&i| Some(self.store.data.nodes[i].id) == self.store.data.selected)
            .unwrap_or(0)
            / ROWS;
        self.pending_delete = None;
    }
    fn toggle_tab(&mut self, feeds: bool) {
        self.pending_delete = None;
        if feeds {
            self.feeds = true;
            self.page = 0;
        } else {
            self.reveal();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        self.pending_delete = None;
        let result = (|| -> Result<()> {
            let item = cx.read_from_clipboard().context("剪贴板为空")?;
            if !self.feeds
                && let Some(bytes) = item.entries().iter().find_map(|e| {
                    if let ClipboardEntry::Image(img) = e {
                        Some(img.bytes.clone())
                    } else {
                        None
                    }
                })
            {
                self.transfer(move || transfer::qr(&bytes), cx);
                return Ok(());
            }
            let text = item
                .text()
                .context(tr("剪贴板里没有文本", "No text in clipboard"))?;
            let text = text.trim();
            if self.feeds {
                ensure!(
                    !self.fetching,
                    tr("正在更新，请稍后再试", "Wait for the current refresh.")
                );
                subscription::validate(text)?;
                self.download(vec![text.to_owned()], cx);
            } else {
                let links = if !text.contains('\n') && text.contains("://") {
                    node::parse(text)?;
                    vec![text.to_owned()]
                } else {
                    subscription::parse_body(text.as_bytes())
                        .context("请复制支持的节点链接，订阅地址请在订阅页粘贴")?
                };
                self.add_links(links)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.fail(e.to_string());
        }
        cx.notify();
    }

    fn refresh_due(&mut self, cx: &mut Context<Self>) {
        if self.fetching || !self.store.data.auto_refresh {
            return;
        }
        let now = catalog::now();
        self.retry_after.retain(|_, until| *until > now);
        let due = self
            .store
            .data
            .feeds
            .iter()
            .filter(|f| {
                now.saturating_sub(f.updated) >= catalog::PERIOD
                    && !self.retry_after.contains_key(&f.id)
            })
            .map(|f| f.url.clone())
            .collect();
        self.download(due, cx);
    }

    fn download(&mut self, urls: Vec<String>, cx: &mut Context<Self>) {
        if self.fetching || urls.is_empty() {
            return;
        }
        let (tx, rx) = async_channel::bounded(1);
        self.pending_delete = None;
        self.fetching = true;
        self.notice(tr(
            "正在下载并校验订阅…",
            "Downloading and verifying subscriptions…",
        ));
        cx.notify();
        let task = thread::Builder::new()
            .name("subscription".into())
            .spawn(move || {
                for url in urls {
                    if tx.is_closed() {
                        return;
                    }
                    let result = subscription::fetch(&url);
                    if tx.send_blocking((url, result)).is_err() {
                        return;
                    }
                }
            });
        if task.is_err() {
            self.fetching = false;
            self.fail(tr(
                "无法启动订阅下载",
                "Cannot start subscription download.",
            ));
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut success = 0;
            let mut count = 0;
            let mut failed = 0;
            let mut last_error = String::new();
            while let Ok((url, result)) = rx.recv().await {
                if this
                    .update(cx, |view, cx| {
                        let previous = view
                            .store
                            .data
                            .feeds
                            .iter()
                            .find(|f| f.url == url)
                            .map(|f| f.id);
                        let updated = result.and_then(|links| {
                            let n = links.len();
                            let mut next = view.store.data.clone();
                            next.replace_feed(url, links)?;
                            view.store.commit(next)?;
                            view.reindex();
                            Ok(n)
                        });
                        match updated {
                            Ok(n) => {
                                if let Some(id) = previous {
                                    view.retry_after.remove(&id);
                                }
                                success += 1;
                                count += n;
                            }
                            Err(e) => {
                                if let Some(id) = previous {
                                    view.retry_after
                                        .insert(id, catalog::now() + catalog::PERIOD);
                                }
                                failed += 1;
                                last_error = e.to_string();
                            }
                        }
                        view.page = view.page.min(view.last());
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |view, cx| {
                view.fetching = false;
                if failed > 0 {
                    view.fail(format!(
                        "{failed} 个订阅更新失败，原节点已保留。{last_error}"
                    ));
                } else if view.active_changed() {
                    view.notice(tr(
                        "订阅已更新。当前连接保持原节点，重新启动代理后使用新配置。",
                        "Subscription updated. Restart to use the updated node.",
                    ));
                } else {
                    view.notice(if tray::english() {
                        format!("Updated {success} feeds, {count} nodes.")
                    } else {
                        format!("已更新 {success} 个订阅，共 {count} 个可用节点。")
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn active_changed(&self) -> bool {
        self.store.data.rules.mode != Mode::Direct
            && self.active.is_some()
            && self.store.data.current().map(|n| &n.link) != self.active.as_ref()
    }
    fn command(&mut self, cmd: Command, next: State) {
        self.pending_delete = None;
        if self.service.send(cmd) {
            self.state = next;
        } else {
            self.fail(tr(
                "代理服务不可用，请重新打开客户端。",
                "Service unavailable. Restart RayKoi.",
            ));
        }
    }
    fn start(&mut self) {
        if self.store.data.rules.mode != Mode::Direct && self.store.data.current().is_none() {
            self.fail(tr("请先导入一个节点。", "Import a node first."));
            return;
        }
        if self.extra.tun && self.extra.cancel.is_some() {
            self.fail(tr("请先结束测速", "Finish testing first"));
            return;
        }
        self.active = self.store.data.current().map(|n| n.link.clone());
        self.command(
            Command::Start {
                link: self.active.clone().unwrap_or_default(),
                auto: self.system_proxy_enabled(),
                tun: self.extra.tun,
                rules: self.store.data.rules.clone(),
            },
            State::Starting,
        );
    }
    fn toggle(&mut self, cx: &mut Context<Self>) {
        match self.state {
            State::Idle
                if self.store.data.nodes.is_empty()
                    && self.store.data.rules.mode != Mode::Direct =>
            {
                self.reveal();
                self.paste(cx);
            }
            State::Idle => self.start(),
            State::Running(_) => self.command(Command::Stop, State::Stopping),
            _ => {}
        }
        cx.notify();
    }
    // Keep the saved preference when this session cannot switch desktop proxies.
    fn system_proxy_enabled(&self) -> bool {
        self.proxy_supported && self.store.data.auto_proxy
    }
    fn auto_proxy(&mut self) {
        if self.extra.tun {
            self.fail(tr("请先关闭 TUN 模式", "Turn off TUN first"));
            return;
        }
        if self.busy() {
            return;
        }
        let mut next = self.store.data.clone();
        let auto = !next.auto_proxy;
        next.auto_proxy = auto;
        if !self.commit(next) {
            return;
        }
        if self.running() {
            self.command(Command::AutoProxy(auto), State::Starting);
        } else {
            self.notice(if auto {
                tr(
                    "下次启动代理时将自动切换系统设置，停止时恢复。",
                    "System proxy will switch on start and restore on stop.",
                )
            } else {
                tr(
                    "系统代理自动切换已关闭。",
                    "Automatic system proxy switching disabled.",
                )
            });
        }
    }

    fn replace_selected(&mut self, cx: &mut Context<Self>) {
        self.pending_delete = None;
        let Some(selected) = self.store.data.current() else {
            return;
        };
        if self.state != State::Idle || selected.feed.is_some() {
            return;
        }
        let Some(link) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.fail(tr("剪贴板里没有文本", "No text in clipboard"));
            return;
        };
        let link = link.trim();
        if let Err(err) = node::parse(link) {
            self.fail(err.to_string());
            return;
        }
        let mut next = self.store.data.clone();
        if let Some(entry) = next.nodes.iter_mut().find(|n| n.id == selected.id) {
            entry.link = link.to_owned();
            self.extra.scores.remove(&selected.id);
            if self.commit(next) {
                self.notice(tr("已替换选中的手动节点。", "Replaced selected node."));
            }
        }
    }

    fn select(&mut self, id: Id) {
        if self.extra.tun && self.running() {
            self.fail(tr(
                "切换节点前请先停止 TUN",
                "Stop TUN before switching nodes",
            ));
            return;
        }
        if self.busy() {
            return;
        }
        self.pending_delete = None;
        let mut next = self.store.data.clone();
        next.selected = Some(id);
        if !self.commit(next) {
            return;
        }
        if self.running() && self.active_changed() {
            self.start();
        } else {
            self.notice(tr("已选中并记住该节点。", "Node selection saved."));
        }
    }
    fn remove(&mut self, id: Id) {
        if self.busy() || self.fetching {
            self.fail(tr(
                "正在处理其他操作，请稍后再试。",
                "Busy. Try again shortly.",
            ));
            return;
        }
        if self.running()
            && self
                .store
                .data
                .current()
                .is_some_and(|n| n.id == id || n.feed == Some(id))
        {
            self.fail(tr(
                "请先停止代理或切换到其他节点，再删除当前记录。",
                "Stop the proxy or switch nodes before deleting.",
            ));
            return;
        }
        if self.pending_delete != Some(id) {
            self.pending_delete = Some(id);
            self.notice(if self.feeds {
                tr(
                    "删除订阅也会移除它的所有节点。再次点击确认删除。",
                    "Click again to delete this feed and its nodes.",
                )
            } else {
                tr(
                    "再次点击确认删除。订阅节点可能在下次更新时重新出现。",
                    "Click again to delete. Feed nodes may return on refresh.",
                )
            });
            return;
        }
        self.pending_delete = None;
        let mut next = self.store.data.clone();
        next.remove(id);
        if self.commit(next) {
            self.page = self.page.min(self.last());
            self.notice(tr("已删除。", "Deleted."));
        }
    }
}

// On non-composited X11 a fully covered window also reports Hidden.
// Only remove a genuinely iconified window, never one behind another app.
#[cfg(target_os = "linux")]
fn minimized(window: &Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::protocol::xproto::ConnectionExt;
    let check = || -> Option<bool> {
        let handle = HasWindowHandle::window_handle(window).ok()?.as_raw();
        let xid = match handle {
            RawWindowHandle::Xcb(w) => w.window.get(),
            RawWindowHandle::Xlib(w) => w.window as u32,
            // Wayland may suspend a surface on another workspace. That alone
            // does not indicate a user request to minimize it to the tray.
            _ => return None,
        };
        let (conn, _) = x11rb::connect(None).ok()?;
        let atom = conn.intern_atom(true, b"WM_STATE").ok()?.reply().ok()?.atom;
        if atom == 0 {
            return None;
        }
        let reply = conn
            .get_property(false, xid, atom, atom, 0, 2)
            .ok()?
            .reply()
            .ok()?;
        Some(reply.value32()?.next()? == 3)
    };
    check().unwrap_or(false)
}
#[cfg(windows)]
fn minimized(_: &Window) -> bool {
    true
}

fn show(view: Entity<Dashboard>, cx: &mut App, initial: bool) {
    cx.activate(true);
    if let Some(handle) = cx.windows().first() {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    cx.set_quit_mode(QuitMode::LastWindowClosed);
    let options = WindowOptions {
        // Match the installed raykoi.desktop on Wayland.
        #[cfg(target_os = "linux")]
        app_id: Some("raykoi".to_owned()),
        // The Linux build also selects an opaque visual when running under X11.
        window_background: WindowBackgroundAppearance::Opaque,
        titlebar: Some(TitlebarOptions {
            title: Some("RayKoi".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(860.), px(704.)),
            cx,
        ))),
        window_min_size: Some(size(px(740.), px(666.))),
        ..Default::default()
    };
    let task = open_window(options, cx, move |window, cx| {
        view.update(cx, |v, cx| {
            v.bind(window, cx);
            // Don't start a subscription request twice on a renderer retry.
            if initial && !v.error {
                v.refresh_due(cx);
            }
        });
        let watch = view.downgrade();
        window
            .observe_window_visibility(move |visible, window, cx| {
                if !visible.is_visible()
                    && let Some(view) = watch.upgrade()
                    && view.read(cx).tray_ready()
                {
                    let handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        cx.update(|cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                if !window.is_visible()
                                    && view.read(cx).tray_ready()
                                    && minimized(window)
                                {
                                    cx.set_quit_mode(QuitMode::Explicit);
                                    window.remove_window();
                                }
                            });
                        });
                    })
                    .detach();
                }
            })
            .detach();
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        view
    });
    cx.spawn(async move |_| {
        if let Err(e) = task.await {
            #[cfg(target_os = "linux")]
            if initial
                && format!("{e:#}").contains("RAYKOI_GPU_INIT")
                && let Err(err) = crate::linux_renderer::retry()
            {
                crate::fatal(&format!("无法启用软件渲染\n{err:#}"));
            }
            crate::fatal(&format!("无法创建 RayKoi 窗口\n{e:#}"));
        }
    })
    .detach();
}

pub fn run(ports: Ports) -> Result<()> {
    let store = Store::open(&store::directory()?)?;
    let (service, events) = Service::new(ports)?;
    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        tray::language(store.data.english);
        let (tx, rx) = async_channel::unbounded();
        let tray = Tray::new(tx).ok();
        let view = cx.new(|cx| Dashboard::new(ports, store, service, events, tray, cx));
        show(view.clone(), cx, true);
        // Keep this entity alive when the explicit tray action closes the last window.
        cx.spawn(async move |cx| {
            while let Ok(action) = rx.recv().await {
                cx.update(|cx| match action {
                    tray::Action::Show => show(view.clone(), cx, false),
                    tray::Action::Quit => cx.quit(),
                    tray::Action::Start | tray::Action::Stop => {
                        let mut open = false;
                        view.update(cx, |v, cx| {
                            if matches!(action, tray::Action::Start) && v.state == State::Idle {
                                v.start();
                                open = v.error;
                            } else if matches!(action, tray::Action::Stop) && v.running() {
                                v.toggle(cx);
                            }
                            cx.notify();
                        });
                        if open {
                            show(view.clone(), cx, false);
                        }
                    }
                });
            }
        })
        .detach();
    });
    Ok(())
}
