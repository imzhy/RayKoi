use super::*;
use crate::update::{self, Check, Release, Verified};
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct Updates {
    pub phase: Phase,
    pub release: Option<Release>,
    last_check: Option<Instant>,
}

#[derive(Default)]
pub(super) enum Phase {
    #[default]
    Idle,
    Checking,
    Unpublished,
    Current,
    CheckFailed,
    Available,
    Downloading(u8, Option<oneshot::Sender<()>>),
    DownloadFailed,
    Ready(Verified),
    InstallFailed(Verified),
    Installing,
}

impl Phase {
    pub(super) fn busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading(..) | Self::Installing
        )
    }
}

enum Event {
    Checked(Result<Check>),
    Progress(u8),
    Downloaded(Result<Option<Verified>>),
    Installed(Result<()>, Verified),
}

impl Dashboard {
    pub(super) fn auto_check_updates(&mut self, cx: &mut Context<Self>) {
        let updates = &self.extra.updates;
        if !self.busy()
            && self.store.data.auto_check_updates
            && !matches!(updates.phase, Phase::Ready(_) | Phase::InstallFailed(_))
            && updates
                .last_check
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(86400))
        {
            self.check_updates(cx);
        }
    }

    pub(super) fn check_updates(&mut self, cx: &mut Context<Self>) {
        if self.extra.updates.phase.busy() || matches!(self.extra.updates.phase, Phase::Ready(_)) {
            return;
        }
        self.extra.updates.last_check = Some(Instant::now());
        let port = self.running().then_some(self.ports.http);
        self.update_worker(Phase::Checking, cx, move |_| {
            Event::Checked(update::check(port))
        });
    }

    pub(super) fn download_update(&mut self, cx: &mut Context<Self>) {
        let updates = &self.extra.updates;
        if !matches!(
            updates.phase,
            Phase::Available | Phase::DownloadFailed | Phase::InstallFailed(_)
        ) {
            return;
        }
        let Some(release) = updates.release.clone() else {
            return;
        };
        let port = self.running().then_some(self.ports.http);
        let (tx, cancel) = oneshot::channel();
        self.update_worker(Phase::Downloading(0, Some(tx)), cx, move |events| {
            Event::Downloaded(update::download(
                &release,
                port,
                |percent| {
                    let _ = events.try_send(Event::Progress(percent));
                },
                cancel,
            ))
        });
    }

    pub(super) fn install_update(&mut self, cx: &mut Context<Self>) {
        let phase = &mut self.extra.updates.phase;
        if !matches!(phase, Phase::Ready(_)) {
            return;
        }
        let Phase::Ready(file) = std::mem::take(phase) else {
            unreachable!()
        };
        self.update_worker(Phase::Installing, cx, move |_| {
            Event::Installed(file.install(), file)
        });
    }

    fn update_worker(
        &mut self,
        phase: Phase,
        cx: &mut Context<Self>,
        run: impl FnOnce(&async_channel::Sender<Event>) -> Event + Send + 'static,
    ) {
        let (tx, rx) = async_channel::bounded(4);
        self.extra.updates.phase = phase;
        cx.notify();
        let worker = thread::Builder::new()
            .name("raykoi-update".into())
            .spawn(move || {
                let result = run(&tx);
                let _ = tx.send_blocking(result);
            });
        if let Err(e) = worker {
            self.extra.updates.phase = Phase::CheckFailed;
            self.fail_with(
                tr(
                    "无法启动更新任务",
                    "Could not start updater.",
                    "更新を開始できません。",
                    "업데이트를 시작할 수 없습니다.",
                ),
                e,
            );
            return;
        }
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this
                    .update(cx, |view, cx| view.update_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn update_event(&mut self, event: Event, cx: &mut Context<Self>) {
        use Phase::*;
        let phase = match event {
            Event::Checked(Ok(Check::New(release))) => {
                self.extra.updates.release = Some(release);
                Available
            }
            Event::Checked(Ok(status)) => {
                self.extra.updates.release = None;
                if matches!(status, Check::Unpublished) {
                    Unpublished
                } else {
                    Current
                }
            }
            Event::Checked(Err(e)) => {
                // A scheduled network failure must not overwrite connection status.
                if self.extra.screen == Screen::Preferences {
                    self.fail_with(
                        tr(
                            "检查更新失败。",
                            "Update check failed.",
                            "更新を確認できません。",
                            "업데이트 확인 실패.",
                        ),
                        e,
                    );
                }
                if self.extra.updates.release.is_some() {
                    Available
                } else {
                    CheckFailed
                }
            }
            Event::Progress(percent) => {
                if let Downloading(value, _) = &mut self.extra.updates.phase {
                    *value = percent;
                    if self.extra.screen == Screen::Preferences {
                        cx.notify();
                    }
                }
                return;
            }
            Event::Downloaded(Ok(Some(file))) => Ready(file),
            Event::Downloaded(Ok(None)) => Available,
            Event::Downloaded(Err(e)) => {
                self.fail_with(
                    tr(
                        "更新包下载或校验失败，请查看日志。",
                        "Download or verification failed. See Logs.",
                        "ダウンロードまたは検証に失敗しました。ログをご確認ください。",
                        "다운로드 또는 검증 실패. 로그를 확인하세요.",
                    ),
                    e,
                );
                DownloadFailed
            }
            Event::Installed(Ok(()), _) => {
                cx.quit();
                return;
            }
            Event::Installed(Err(e), file) => {
                self.fail_with(
                    tr(
                        "无法安装更新，请查看日志。",
                        "Could not install update. See Logs.",
                        "更新できません。ログをご確認ください。",
                        "설치 실패. 로그를 확인하세요.",
                    ),
                    e,
                );
                InstallFailed(file)
            }
        };
        self.extra.updates.phase = phase;
        cx.notify();
    }
}
