mod actions;
mod checks;
#[cfg(windows)]
mod mica;
mod view;
use crate::{
    autostart,
    i18n::{self, LanguageChoice, tr},
    monitor,
    probe::{self, Kind, Score},
    routing::{Mode, Rules},
    transfer::{self, Import},
};
use gpui_kit::component::{
    IndexPath, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
    select::{Select, SelectEvent, SelectItem, SelectState},
};
use std::collections::{HashMap, VecDeque};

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
struct SettingsView {
    scroll: ScrollHandle,
    anchor: Option<usize>,
    query: String,
}
#[derive(Default)]
struct Extra {
    screen: Screen,
    settings: SettingsView,
    mica: bool,
    theme: Option<Entity<SelectState<Vec<ThemeChoice>>>>,
    language: Option<Entity<SelectState<Vec<LanguageChoice>>>>,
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
    testing: Option<checks::RunningTest>,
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
const SETTINGS_SEARCH: usize = 8;
use crate::{
    Ports,
    catalog::{self, Catalog, Id, ThemeChoice},
    node,
    service::{Command, Event, Service},
    store::{self, Store},
    subscription,
    tray::{self, Tray},
    watcher,
};
use anyhow::{Context as _, Result, ensure};
use gpui_kit::*;
use std::{
    thread,
    time::{Duration, Instant},
};

#[derive(PartialEq)]
enum State {
    Idle,
    Starting { system_proxy: bool },
    Running { pid: u32, system_proxy: bool },
    UpdatingSystemProxy(bool),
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
    list_scroll: UniformListScrollHandle,
    pending_delete: Option<Id>,
    fetching: bool,
    retry_after: std::collections::HashMap<Id, u64>,
    message: String,
    error: bool,
    active: Option<String>,
    last_restart: Option<Instant>,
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
                                cx.notify();
                                return;
                            }
                            Event::Running { pid, system_proxy } => {
                                view.state = State::Running { pid, system_proxy };
                                view.notice(if system_proxy {
                                    tr(
                                        "本地端口已就绪，系统代理已切换。",
                                        "Ready. System proxy enabled.",
                                        "接続準備完了。システムプロキシを有効にしました。",
                                        "로컬 포트가 준비되어 시스템 프록시를 켰습니다.",
                                    )
                                } else {
                                    tr(
                                        "本地端口已就绪，点击底栏地址即可复制。",
                                        "Ready. Click a local address to copy it.",
                                        "接続準備完了。下部のアドレスをクリックするとコピーできます。",
                                        "로컬 포트가 준비되었습니다. 하단 주소를 클릭하면 복사됩니다.",
                                    )
                                });
                            }
                            Event::SystemProxyFailed { pid, error } => {
                                view.state = State::Running { pid, system_proxy: false };
                                view.fail_with(
                                    tr(
                                        "系统代理切换失败，请检查系统设置。本地代理仍在运行。",
                                        "Check system proxy settings. The local proxy is still running.",
                                        "システムプロキシの設定を確認してください。ローカルプロキシは稼働中です。",
                                        "시스템 프록시 설정을 확인하세요. 로컬 프록시는 계속 실행 중입니다.",
                                    ),
                                    error,
                                );
                            }
                            Event::Stopped => {
                                view.state = State::Idle;
                                view.extra.data = monitor::Snapshot::load();
                                view.active = None;
                                view.notice(tr(
                                    "暂无节点，导入节点后将自动连接。",
                                    "Import a node to connect automatically.",
                                    "ノードをインポートすると自動的に接続します。",
                                    "노드를 가져오면 자동으로 연결됩니다.",
                                ));
                                // An import can finish while the last listener is closing.
                                view.start_selected();
                            }
                            Event::Failed(err) => {
                                let was_running = view.running();
                                view.state = State::Idle;
                                view.extra.data = monitor::Snapshot::load();
                                view.active = None;
                                let was_tun = std::mem::take(&mut view.extra.tun);
                                let message = if was_tun {
                                    tr(
                                        "TUN 运行失败，请检查权限和虚拟网卡。",
                                        "TUN failed. Check permissions and the virtual adapter.",
                                        "TUN エラーです。権限と仮想アダプターを確認してください。",
                                        "TUN 오류입니다. 권한과 가상 어댑터를 확인하세요.",
                                    )
                                } else {
                                    tr(
                                        "代理服务出错，请查看日志。",
                                        "Proxy service error. See Logs for details.",
                                        "プロキシエラーです。ログで詳細を確認してください。",
                                        "프록시 서비스 오류입니다. 로그에서 자세한 내용을 확인하세요.",
                                    )
                                };
                                view.fail_with(message, err);
                                // Recover from a lost core or cancelled TUN prompt without
                                // re-requesting elevation or looping on a broken configuration.
                                let retry = was_running && view.last_restart.is_none_or(|t| {
                                    t.elapsed() >= Duration::from_secs(30)
                                });
                                if was_tun || retry {
                                    view.last_restart = Some(Instant::now());
                                    view.start_selected();
                                }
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
            list_scroll: UniformListScrollHandle::new(),
            pending_delete: None,
            fetching: false,
            retry_after: Default::default(),
            error: false,
            active: None,
            last_restart: None,
            message: tr("就绪", "Ready", "準備完了", "준비 완료").into(),
        };
        view.reindex();
        view.reveal();
        if let Err(e) = watcher::recover() {
            view.fail_with(
                tr(
                    "无法恢复系统代理设置，请检查系统设置和权限。",
                    "Could not restore the system proxy. Check settings and permissions.",
                    "システムプロキシを復元できません。設定と権限を確認してください。",
                    "시스템 프록시를 복원하지 못했습니다. 설정과 권한을 확인하세요.",
                ),
                e,
            );
        } else {
            view.start_selected();
        }
        view
    }

    fn running(&self) -> bool {
        matches!(
            self.state,
            State::Running { .. } | State::UpdatingSystemProxy(_)
        )
    }
    fn busy(&self) -> bool {
        matches!(
            self.state,
            State::Starting { .. } | State::UpdatingSystemProxy(_) | State::Stopping
        )
    }
    fn notice(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.error = false;
        self.log(None);
    }
    fn fail(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.error = true;
        self.log(None);
    }
    fn fail_with(&mut self, summary: impl Into<String>, detail: impl std::fmt::Display) {
        self.message = summary.into();
        self.error = true;
        self.log(Some(&detail.to_string()));
    }
    fn commit(&mut self, next: Catalog) -> bool {
        match self.store.commit(next) {
            Ok(()) => {
                self.reindex();
                true
            }
            Err(e) if e.is::<store::SettingsConflict>() => {
                self.fail(e.to_string());
                false
            }
            Err(e) => {
                self.fail_with(
                    tr(
                        "更改未保存，请检查输入和写入权限。",
                        "Changes not saved. Check input and write permissions.",
                        "変更を保存できません。入力内容と書き込み権限を確認してください。",
                        "변경 사항을 저장하지 못했습니다. 입력 내용과 쓰기 권한을 확인하세요.",
                    ),
                    e,
                );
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
    fn selected_index(&self) -> Option<usize> {
        self.extra
            .visible
            .iter()
            .position(|&i| Some(self.store.data.nodes[i].id) == self.store.data.selected)
    }
    fn reveal(&mut self) {
        self.feeds = false;
        self.list_scroll
            .scroll_to_item(self.selected_index().unwrap_or(0), ScrollStrategy::Nearest);
        self.pending_delete = None;
    }
    fn toggle_tab(&mut self, feeds: bool) {
        self.pending_delete = None;
        if feeds {
            self.feeds = true;
            self.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
        } else {
            self.reveal();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        self.pending_delete = None;
        let result = (|| -> Result<()> {
            let item = cx.read_from_clipboard().context(tr(
                "剪贴板为空",
                "The clipboard is empty.",
                "クリップボードは空です。",
                "클립보드가 비어 있습니다.",
            ))?;
            if !self.feeds
                && let Some(bytes) = item.entries().iter().find_map(|e| {
                    if let ClipboardEntry::Image(img) = e {
                        Some(img.bytes.clone())
                    } else {
                        None
                    }
                })
            {
                self.transfer(
                    move || transfer::qr(&bytes),
                    || {
                        tr(
                            "未找到支持的二维码。",
                            "No supported QR code found.",
                            "対応する QR コードが見つかりません。",
                            "지원되는 QR 코드를 찾을 수 없습니다.",
                        )
                    },
                    cx,
                );
                return Ok(());
            }
            let text = item.text().context(tr(
                "剪贴板里没有文本",
                "No text in clipboard",
                "クリップボードにテキストがありません。",
                "클립보드에 텍스트가 없습니다.",
            ))?;
            let text = text.trim();
            if self.feeds {
                ensure!(
                    !self.fetching,
                    tr(
                        "正在更新，请稍后再试",
                        "Wait for the current refresh.",
                        "更新完了後にもう一度お試しください。",
                        "업데이트가 끝나면 다시 시도하세요.",
                    )
                );
                subscription::validate(text).context(tr(
                    "请检查订阅地址，远程订阅需使用 HTTPS。",
                    "Check the subscription URL. Remote subscriptions require HTTPS.",
                    "サブスクリプション URL を確認してください。リモート接続には HTTPS が必要です。",
                    "구독 주소를 확인하세요. 원격 구독에는 HTTPS가 필요합니다.",
                ))?;
                self.download(vec![text.to_owned()], cx);
            } else {
                let links = if !text.contains('\n') && text.contains("://") {
                    node::parse(text).context(Self::invalid_node())?;
                    vec![text.to_owned()]
                } else {
                    subscription::parse_body(text.as_bytes())
                        .context(tr(
                            "请复制支持的节点链接，订阅地址请在订阅页粘贴",
                            "Copy a supported node link. Paste subscription URLs in Feeds.",
                            "対応するノードリンクをコピーしてください。購読 URL は購読画面に貼り付けてください。",
                            "지원되는 노드 링크를 복사하세요. 구독 주소는 구독 화면에 붙여 넣으세요.",
                        ))?
                };
                self.add_links(links)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            if let Some(cause) = e.chain().nth(1) {
                self.fail_with(e.to_string(), cause);
            } else {
                self.fail(e.to_string());
            }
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
            "サブスクリプションをダウンロードして検証中…",
            "구독을 다운로드하고 확인하는 중…",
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
                "サブスクリプションのダウンロードを開始できません。",
                "구독 다운로드를 시작할 수 없습니다.",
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
                            let first_selection = next.selected.is_none();
                            next.replace_feed(url, links)?;
                            view.store.commit(next)?;
                            view.reindex();
                            if first_selection {
                                view.start_selected();
                            }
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
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |view, cx| {
                use crate::i18n::{current, Language};
                view.fetching = false;
                if failed > 0 {
                    let message = match current() {
                        Language::Chinese => format!("{failed} 个订阅更新失败，原节点已保留。"),
                        Language::English => format!("Failed to update {failed} feeds. Existing nodes kept."),
                        Language::Japanese => format!("サブスクリプション {failed} 件の更新に失敗しました。既存のノードは保持されます。"),
                        Language::Korean => format!("구독 {failed}개를 업데이트하지 못했습니다. 기존 노드는 유지됩니다."),
                    };
                    view.fail_with(message, last_error);
                } else if view.active_changed() {
                    view.notice(tr(
                        "订阅已更新。当前连接保持不变，重新选择节点后使用新配置。",
                        "Subscription updated. Select a node again to use its new settings.",
                        "購読を更新しました。ノードを選び直すと新しい設定が反映されます。",
                        "구독을 업데이트했습니다. 노드를 다시 선택하면 새 설정이 적용됩니다.",
                    ));
                } else {
                    view.notice(match current() {
                        Language::Chinese => format!("已更新 {success} 个订阅，共 {count} 个可用节点。"),
                        Language::English => format!("Updated {success} feeds, {count} nodes."),
                        Language::Japanese => format!("サブスクリプション {success} 件を更新しました。利用可能なノードは {count} 件です。"),
                        Language::Korean => format!("구독 {success}개를 업데이트했습니다. 사용 가능한 노드는 {count}개입니다."),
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
                "プロキシサービスを利用できません。RayKoi を再起動してください。",
                "프록시 서비스를 사용할 수 없습니다. RayKoi를 다시 시작하세요.",
            ));
        }
    }
    fn can_run(&self) -> bool {
        self.store.data.selected.is_some() || self.store.data.rules.mode == Mode::Direct
    }
    fn can_edit_connection(&mut self) -> bool {
        if self.busy() {
            self.fail(tr(
                "正在切换连接，请稍后再试。",
                "Connection change in progress. Try again shortly.",
                "接続の切り替え中です。しばらくしてからお試しください。",
                "연결 전환 중입니다. 잠시 후 다시 시도하세요.",
            ));
            return false;
        }
        if self.extra.tun {
            self.fail(tr(
                "请先在设置中关闭 TUN 模式。",
                "Turn off TUN in Settings first.",
                "先に設定で TUN をオフにしてください。",
                "먼저 설정에서 TUN을 끄세요.",
            ));
            return false;
        }
        true
    }
    fn start_selected(&mut self) {
        if self.state == State::Idle && self.can_run() {
            self.apply_connection(false);
        }
    }
    // The catalog and routing mode determine the local proxy lifetime.
    // The desktop switch only controls whether apps use those listeners.
    fn apply_connection(&mut self, system_proxy: bool) {
        if !self.can_run() {
            if self.running() {
                self.command(Command::Stop, State::Stopping);
            }
            return;
        }
        self.active = self.store.data.current().map(|n| n.link.clone());
        self.command(
            Command::Start {
                link: self.active.clone().unwrap_or_default(),
                system_proxy,
                tun: self.extra.tun,
                rules: self.store.data.rules.clone(),
            },
            State::Starting { system_proxy },
        );
    }
    fn system_proxy_enabled(&self) -> bool {
        match self.state {
            State::Starting { system_proxy } | State::Running { system_proxy, .. } => system_proxy,
            State::UpdatingSystemProxy(enabled) => enabled,
            State::Idle | State::Stopping => false,
        }
    }
    fn toggle_system_proxy(&mut self) {
        if !self.proxy_supported || !self.can_edit_connection() {
            return;
        }
        if self.running() {
            let system_proxy = !self.system_proxy_enabled();
            self.command(
                Command::SystemProxy(system_proxy),
                State::UpdatingSystemProxy(system_proxy),
            );
        } else if self.can_run() {
            self.apply_connection(true);
        } else {
            self.fail(Self::import_first());
        }
    }

    fn import_first() -> &'static str {
        tr(
            "请先导入一个节点。",
            "Import a node first.",
            "先にノードをインポートしてください。",
            "먼저 노드를 가져오세요.",
        )
    }

    fn toggle_tun(&mut self) {
        if self.busy() {
            return;
        }
        if self.system_proxy_enabled() {
            self.fail(tr(
                "请先关闭系统代理。",
                "Turn off the system proxy first.",
                "先にシステムプロキシをオフにしてください。",
                "먼저 시스템 프록시를 끄세요.",
            ));
        } else if !self.can_run() {
            self.fail(Self::import_first());
        } else if self.extra.testing.is_some() {
            self.fail(tr(
                "请先结束测速。",
                "Finish testing first.",
                "先に速度テストを終了してください。",
                "먼저 속도 테스트를 종료하세요.",
            ));
        } else {
            self.extra.tun = !self.extra.tun;
            self.apply_connection(false);
        }
    }

    fn invalid_node() -> &'static str {
        tr(
            "请检查节点链接是否完整以及协议是否受支持。",
            "Check that the node link is complete and its protocol is supported.",
            "ノードリンクに欠けている部分がなく、対応するプロトコルであることを確認してください。",
            "노드 링크가 완전하고 지원되는 프로토콜인지 확인하세요.",
        )
    }

    fn replace_selected(&mut self, cx: &mut Context<Self>) {
        self.pending_delete = None;
        if !self.can_edit_connection() {
            return;
        }
        let Some(selected) = self.store.data.current() else {
            return;
        };
        if selected.feed.is_some() {
            return;
        }
        let Some(link) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.fail(tr(
                "剪贴板里没有文本",
                "No text in clipboard",
                "クリップボードにテキストがありません。",
                "클립보드에 텍스트가 없습니다.",
            ));
            return;
        };
        let link = link.trim();
        if let Err(err) = node::parse(link) {
            self.fail_with(Self::invalid_node(), err);
            return;
        }
        let mut next = self.store.data.clone();
        if let Some(entry) = next.nodes.iter_mut().find(|n| n.id == selected.id) {
            entry.link = link.to_owned();
            self.extra.scores.remove(&selected.id);
            if self.commit(next) {
                self.notice(tr(
                    "已替换选中的手动节点。",
                    "Replaced selected node.",
                    "選択した手動追加ノードを置き換えました。",
                    "선택한 수동 노드를 교체했습니다.",
                ));
                self.apply_connection(self.system_proxy_enabled());
            }
        }
    }

    fn select(&mut self, id: Id) {
        if !self.can_edit_connection() {
            return;
        }
        self.pending_delete = None;
        if self.store.data.selected != Some(id) {
            let mut next = self.store.data.clone();
            next.selected = Some(id);
            if !self.commit(next) {
                return;
            }
        }
        if self.state == State::Idle || self.active_changed() {
            self.apply_connection(self.system_proxy_enabled());
        } else {
            self.notice(tr(
                "已选中并记住该节点。",
                "Node selection saved.",
                "選択したノードを記憶しました。",
                "선택한 노드를 저장했습니다.",
            ));
        }
    }
    fn remove(&mut self, id: Id) {
        if self.busy() || self.fetching {
            self.fail(tr(
                "正在处理其他操作，请稍后再试。",
                "Busy. Try again shortly.",
                "処理中です。しばらくしてからもう一度お試しください。",
                "다른 작업을 처리 중입니다. 잠시 후 다시 시도하세요.",
            ));
            return;
        }
        let removing_selected = self
            .store
            .data
            .current()
            .is_some_and(|n| n.id == id || n.feed == Some(id));
        if removing_selected && !self.can_edit_connection() {
            return;
        }
        if self.pending_delete != Some(id) {
            self.pending_delete = Some(id);
            self.notice(if self.feeds {
                tr(
                    "删除订阅也会移除它的所有节点。再次点击确认删除。",
                    "Click again to delete this feed and its nodes.",
                    "もう一度クリックすると、サブスクリプションとすべての関連ノードを削除します。",
                    "다시 클릭하면 구독과 해당 노드가 모두 삭제됩니다.",
                )
            } else {
                tr(
                    "再次点击确认删除。订阅节点可能在下次更新时重新出现。",
                    "Click again to delete. Feed nodes may return on refresh.",
                    "もう一度クリックで削除します。購読中のノードは次回の更新で再表示されることがあります。",
                    "다시 클릭하면 삭제됩니다. 구독 노드는 다음 업데이트 때 다시 나타날 수 있습니다.",
                )
            });
            return;
        }
        self.pending_delete = None;
        let mut next = self.store.data.clone();
        next.remove(id);
        if self.commit(next) {
            self.notice(tr(
                "已删除。",
                "Deleted.",
                "削除しました。",
                "삭제했습니다.",
            ));
            if removing_selected && (self.state == State::Idle || self.active_changed()) {
                self.apply_connection(self.system_proxy_enabled());
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn x11_id(window: &Window) -> Option<u32> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Xcb(w) => Some(w.window.get()),
        RawWindowHandle::Xlib(w) => Some(w.window as u32),
        _ => None,
    }
}

// Keep the window manager's resize border without a caption. GPUI's X11 client
// frame needs a transparent shadow and falls back to a full title bar without
// a compositor. RayKoi uses an opaque visual in both cases.
#[cfg(target_os = "linux")]
fn x11_border_only(xid: u32) -> Result<()> {
    use x11rb::{
        protocol::xproto::{ConnectionExt, PropMode},
        wrapper::ConnectionExt as _,
    };
    const MWM_HINTS_DECORATIONS: u32 = 1 << 1;
    const MWM_DECOR_BORDER: u32 = 1 << 1;
    let (conn, _) = x11rb::connect(None)?;
    let atom = conn.intern_atom(false, b"_MOTIF_WM_HINTS")?.reply()?.atom;
    // Request only the border. Openbox adds the entire caption for RESIZEH.
    conn.change_property32(
        PropMode::REPLACE,
        xid,
        atom,
        atom,
        &[MWM_HINTS_DECORATIONS, 0, MWM_DECOR_BORDER, 0, 0],
    )?
    .check()?;
    Ok(())
}

// On non-composited X11 a fully covered window also reports Hidden.
// Only remove a genuinely iconified window, never one behind another app.
#[cfg(target_os = "linux")]
fn minimized(window: &Window) -> bool {
    use x11rb::protocol::xproto::ConnectionExt;
    let check = || -> Option<bool> {
        // Wayland may also suspend a surface on another workspace.
        let xid = x11_id(window)?;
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
        // X11 uses the window icon directly, including in portable builds.
        #[cfg(target_os = "linux")]
        icon: Some(crate::icon::WINDOW.clone()),
        // The Linux build also selects an opaque visual when running under X11.
        window_background: WindowBackgroundAppearance::Opaque,
        titlebar: Some(TitlebarOptions {
            title: Some("RayKoi".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        #[cfg(target_os = "linux")]
        window_decorations: (cx.compositor_name() == "Wayland")
            .then_some(WindowDecorations::Client),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(860.), px(view::DEFAULT_HEIGHT)),
            cx,
        ))),
        window_min_size: Some(size(px(740.), px(666.))),
        ..Default::default()
    };
    #[cfg(windows)]
    let retry_view = view.clone();
    let task = cx.open_window(options, move |window, cx| {
        #[cfg(target_os = "linux")]
        if let Some(xid) = x11_id(window)
            && let Err(err) = x11_border_only(xid)
        {
            eprintln!("Unable to hide X11 title bar: {err:#}");
        }
        view.update(cx, |v, cx| {
            v.bind(window, cx);
            cx.observe_window_appearance(window, Dashboard::refresh_theme)
                .detach();
            #[cfg(windows)]
            if v.tray.is_none() {
                cx.observe_window_activation(window, Dashboard::refresh_theme)
                    .detach();
            }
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
        // Dashboard paints the shell. The default component root would cover Mica.
        cx.new(|cx| {
            let root = base::Root::new(view, window, cx);
            #[cfg(windows)]
            let root = root.bg(transparent_black());
            root
        })
    });
    cx.spawn(async move |_cx| {
        if let Err(e) = task.await {
            #[cfg(windows)]
            if e.chain()
                .any(|cause| cause.to_string() == "RAYKOI_DCOMP_INIT")
            {
                // The renderer disabled composition for the rest of this session.
                // WM_NCCREATE failed before the dashboard was bound.
                _cx.update(|cx| show(retry_view, cx, initial));
                return;
            }
            #[cfg(target_os = "linux")]
            if initial
                && format!("{e:#}").contains("RAYKOI_GPU_INIT")
                && let Err(err) = crate::linux_renderer::retry()
            {
                crate::fatal(&format!(
                    "{}\n{err:#}",
                    tr(
                        "无法启用软件渲染",
                        "Cannot enable software rendering.",
                        "ソフトウェアレンダリングを有効にできません。",
                        "소프트웨어 렌더링을 켤 수 없습니다.",
                    )
                ));
            }
            crate::fatal(&format!(
                "{}\n{e:#}",
                tr(
                    "无法创建 RayKoi 窗口",
                    "Cannot create the RayKoi window.",
                    "RayKoi ウィンドウを作成できません。",
                    "RayKoi 창을 만들 수 없습니다.",
                )
            ));
        }
    })
    .detach();
}

pub fn run(ports: Ports) -> Result<()> {
    let store = Store::open(&store::directory()?)?;
    let (service, events) = Service::new(ports)?;
    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        i18n::apply(store.data.language);
        let (tx, rx) = async_channel::unbounded();
        let tray = Tray::new(tx).ok();
        let view = cx.new(|cx| Dashboard::new(ports, store, service, events, tray, cx));
        show(view.clone(), cx, true);
        // Keep this entity alive when the explicit tray action closes the last window.
        cx.spawn(async move |cx| {
            while let Ok(action) = rx.recv().await {
                cx.update(|cx| match action {
                    tray::Action::Show => show(view.clone(), cx, false),
                    #[cfg(windows)]
                    tray::Action::AppearanceChanged => {
                        let language = view.read(cx).store.data.language;
                        let changed = language.resolve() != i18n::current();
                        if let Some(handle) = cx.windows().first() {
                            let _ = handle.update(cx, |_, window, cx| {
                                view.update(cx, |v, cx| {
                                    if changed {
                                        v.bind(window, cx);
                                        cx.notify();
                                    } else {
                                        v.refresh_theme(window, cx);
                                    }
                                });
                            });
                        } else if changed {
                            i18n::apply(language);
                            let v = view.read(cx);
                            if let Some(tray) = &v.tray {
                                tray.set_running(v.running());
                            }
                        }
                    }
                    tray::Action::Quit => cx.quit(),
                });
            }
        })
        .detach();
    });
    Ok(())
}
