use super::*;
use crate::update::{self, Check, Release, Verified};
use tokio::sync::oneshot;

pub(super) const COUNTDOWN_SECS: u64 = 10;

#[derive(Default, PartialEq, Eq)]
enum Countdown {
    #[default]
    Off,
    AwaitingWindow,
    Running(Instant),
}

#[derive(Default)]
pub(super) struct Updates {
    pub phase: Phase,
    pub release: Option<Release>,
    last_check: Option<Instant>,
    generation: u64,
    countdown: Countdown,
}

pub(super) struct Prepared {
    pub file: Verified,
    // Standalone packages do not have a GitHub release or a trusted remote digest.
    pub offline: Option<(semver::Version, bool)>,
}

impl Updates {
    pub(super) fn channel_changed(&mut self) {
        if matches!(self.phase, Phase::Installing | Phase::Importing)
            || self.phase.prepared().is_some_and(|p| p.offline.is_some())
        {
            return;
        }
        // Drop the cancellation sender and ignore any already queued results.
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Self::default()
        };
    }

    pub(super) fn has_update(&self) -> bool {
        self.release.is_some() || self.phase.prepared().is_some()
    }

    pub(super) fn seconds_left(&self, now: Instant) -> Option<u64> {
        match self.countdown {
            Countdown::Off => None,
            Countdown::AwaitingWindow => Some(COUNTDOWN_SECS),
            Countdown::Running(deadline) => {
                Some(deadline.saturating_duration_since(now).as_secs_f64().ceil() as u64)
            }
        }
    }

    pub(super) fn cancel_countdown(&mut self) {
        self.countdown = Countdown::Off;
    }

    pub(super) fn dismiss_package(&mut self) {
        if self.phase.prepared().is_some() {
            self.cancel_countdown();
            self.phase = if self.release.is_some() {
                Phase::Available
            } else {
                Phase::Idle
            };
        }
    }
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
    Importing,
    ImportFailed(String),
    Ready(Prepared),
    InstallFailed(Prepared),
    Installing,
}

impl Phase {
    pub(super) fn can_import(&self) -> bool {
        matches!(self, Self::Checking) || (!self.busy() && self.prepared().is_none())
    }

    pub(super) fn prepared(&self) -> Option<&Prepared> {
        match self {
            Self::Ready(package) | Self::InstallFailed(package) => Some(package),
            _ => None,
        }
    }

    pub(super) fn busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading(..) | Self::Importing | Self::Installing
        )
    }
}

enum Event {
    Checked(Result<Check>),
    Progress(u8),
    Downloaded(Result<Option<Verified>>),
    Imported(Result<(semver::Version, Verified, bool)>),
    Installed(Result<()>, Prepared),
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
        let channel = self.store.data.update_channel;
        self.update_worker(Phase::Checking, cx, move |_| {
            Event::Checked(update::check(port, channel))
        });
    }

    pub(super) fn download_update(&mut self, cx: &mut Context<Self>) {
        let updates = &self.extra.updates;
        if !matches!(updates.phase, Phase::Available | Phase::DownloadFailed) {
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

    pub(super) fn choose_package(&mut self, cx: &mut Context<Self>) {
        if !self.extra.updates.phase.can_import() {
            return;
        }
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let selection = dialog.await;
            let _ = this.update(cx, |v, cx| {
                if !v.extra.updates.phase.can_import() {
                    return;
                }
                match selection {
                    Ok(Ok(Some(mut paths))) => {
                        if let Some(path) = paths.pop() {
                            // An automatic check may have started while the picker was open.
                            let updates = &mut v.extra.updates;
                            updates.generation = updates.generation.wrapping_add(1);
                            updates.release = None;
                            v.update_worker(Phase::Importing, cx, move |_| {
                                Event::Imported(update::import_offline(&path))
                            });
                        }
                    }
                    Ok(Ok(None)) => return,
                    _ => v.fail(tr(
                        "无法打开文件选择器。",
                        "Could not open file dialog.",
                        "ファイルを選択できません。",
                        "파일 선택 창을 열 수 없습니다.",
                    )),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // Start the clock when the dialog is first rendered, even when the tray
    // had to recreate the window after a background download.
    pub(super) fn start_countdown(&mut self, cx: &mut Context<Self>) {
        if self.extra.updates.countdown != Countdown::AwaitingWindow {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(COUNTDOWN_SECS);
        self.extra.updates.countdown = Countdown::Running(deadline);
        cx.spawn(async move |this, cx| {
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                cx.background_executor()
                    .timer(remaining.min(Duration::from_secs(1)))
                    .await;
                if !this
                    .update(cx, |view, cx| {
                        if view.extra.updates.countdown != Countdown::Running(deadline) {
                            return false;
                        }
                        if Instant::now() >= deadline {
                            view.install_update(cx);
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn install_update(&mut self, cx: &mut Context<Self>) {
        let updates = &mut self.extra.updates;
        if updates.phase.prepared().is_none() {
            return;
        }
        updates.cancel_countdown();
        let (Phase::Ready(package) | Phase::InstallFailed(package)) =
            std::mem::take(&mut updates.phase)
        else {
            unreachable!()
        };
        let ports = self.ports;
        self.update_worker(Phase::Installing, cx, move |_| {
            Event::Installed(package.file.install(ports), package)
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
        let generation = self.extra.updates.generation;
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
                    .update(cx, |view, cx| {
                        if generation == view.extra.updates.generation {
                            view.update_event(event, cx);
                        }
                    })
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
            Event::Imported(Ok((version, file, checked))) => Ready(Prepared {
                file,
                offline: Some((version, checked)),
            }),
            Event::Imported(Err(e)) => {
                self.fail(e.to_string());
                ImportFailed(e.to_string())
            }
            // The user can cancel between the last chunk and delivery of this event.
            Event::Downloaded(_) if matches!(self.extra.updates.phase, Downloading(_, None)) => {
                Available
            }
            Event::Downloaded(Ok(Some(file))) => {
                self.extra.updates.countdown = Countdown::AwaitingWindow;
                let dashboard = cx.entity();
                cx.defer(move |cx| show(dashboard, cx, false));
                Ready(Prepared {
                    file,
                    offline: None,
                })
            }
            Event::Downloaded(Ok(None)) => Available,
            Event::Downloaded(Err(e)) => {
                self.fail_with(
                    tr(
                        "安装包下载或校验失败，请查看日志。",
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

#[cfg(test)]
mod tests {
    use super::{COUNTDOWN_SECS, Countdown, Duration, Instant, Phase, Prepared, Updates, oneshot};

    fn prepared() -> Prepared {
        let file = serde_json::from_value(serde_json::json!({
            "path": "RayKoi-1.0.0-windows-x64.zip", "digest": vec![0u8; 32],
        }))
        .unwrap();
        Prepared {
            file,
            offline: None,
        }
    }

    #[test]
    fn countdown_has_ten_seconds_and_cancel_keeps_the_package() {
        let now = Instant::now();
        let mut state = Updates {
            phase: Phase::Ready(prepared()),
            countdown: Countdown::AwaitingWindow,
            ..Default::default()
        };
        assert_eq!(state.seconds_left(now), Some(10));
        let deadline = now + Duration::from_secs(COUNTDOWN_SECS);
        state.countdown = Countdown::Running(deadline);
        assert_eq!(
            state.seconds_left(now + Duration::from_millis(999)),
            Some(10)
        );
        assert_eq!(
            state.seconds_left(deadline - Duration::from_millis(100)),
            Some(1)
        );
        assert_eq!(state.seconds_left(deadline), Some(0));
        state.cancel_countdown();
        assert!(state.countdown != Countdown::Running(deadline));
        assert_eq!(state.seconds_left(deadline), None);
        assert!(state.phase.prepared().is_some());
        state.dismiss_package();
        assert!(!state.has_update());
    }

    #[test]
    fn changing_channels_invalidates_pending_network_work_only() {
        let (tx, mut rx) = oneshot::channel();
        let mut state = Updates {
            phase: Phase::Downloading(30, Some(tx)),
            last_check: Some(Instant::now()),
            ..Default::default()
        };
        assert!(!state.phase.can_import());
        state.channel_changed();
        assert!(matches!(
            rx.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(state.generation != 0 && state.last_check.is_none());
        assert!(Phase::Checking.can_import());
        let mut file = prepared();
        file.offline = Some((semver::Version::new(1, 0, 0), false));
        state.phase = Phase::Ready(file);
        state.channel_changed();
        assert!(state.phase.prepared().unwrap().offline.is_some());
    }
}
