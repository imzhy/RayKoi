use super::*;
use crate::{ui::updates::Phase, update};

impl SelectItem for UpdateChannel {
    type Value = Self;
    fn value(&self) -> &Self {
        self
    }
    fn title(&self) -> SharedString {
        match self {
            Self::Stable => tr("正式版", "Stable", "正式版", "정식 버전"),
            Self::Preview => tr("测试版", "Preview", "テスト版", "테스트 버전"),
        }
        .into()
    }
}

impl Dashboard {
    pub(super) fn software_section(&self) -> Section {
        let mut items = vec![
            Setting::new(
                glyph(IconName::HardDrive, 19., INK),
                concat!("RayKoi ", env!("CARGO_PKG_VERSION")),
                tr(
                    "检查更新、立即升级或选择安装包离线升级",
                    "Check for updates, upgrade now or select an offline installer",
                    "更新を確認、今すぐ更新、オフラインパッケージを選択",
                    "업데이트 확인, 지금 업그레이드 또는 오프라인 설치 파일 선택",
                ),
                Control::Update,
            ),
            Setting::new(
                glyph(IconName::RefreshCw, 19., INK),
                tr(
                    "自动检查更新",
                    "Check automatically",
                    "更新を自動確認",
                    "자동으로 업데이트 확인",
                ),
                tr(
                    "启动后和每天检查一次。点击「立即升级」才会下载。",
                    "Check at startup and daily. Downloads start only when you choose Upgrade now.",
                    "起動時と毎日確認します。「今すぐアップグレード」でダウンロードします。",
                    "시작할 때와 매일 확인합니다. 지금 업그레이드를 눌러야 다운로드합니다.",
                ),
                Control::Toggle(Toggle::AutoCheck, self.store.data.auto_check_updates),
            ),
        ];
        if update::preview_label().is_none() {
            items.push(Setting::new(
                glyph(IconName::Settings, 19., INK),
                tr(
                    "更新渠道",
                    "Update channel",
                    "更新チャンネル",
                    "업데이트 채널",
                ),
                tr(
                    "正式版仅检查稳定版本。测试版还包括 Alpha 和 Beta。",
                    "Stable checks releases only. Preview also includes Alpha and Beta.",
                    "正式版のみ、または Alpha と Beta も含むテスト版を選択します。",
                    "정식 버전만 확인하거나 Alpha 및 Beta도 포함할 수 있습니다.",
                ),
                Control::UpdateChannel,
            ));
        }
        Section {
            title: tr(
                "软件更新",
                "Software updates",
                "ソフトウェア更新",
                "소프트웨어 업데이트",
            ),
            icon: glyph(IconName::RefreshCw, 16., MUTED).into_any_element(),
            items,
        }
    }

    pub(super) fn update_status(&self) -> Div {
        use Phase::*;
        let updates = &self.extra.updates;
        let mut color = MUTED;
        let message = match &updates.phase {
            Idle if !self.store.data.update_channel.effective().is_stable() => tr(
                "检查 GitHub 上的 Alpha、Beta 和正式版。",
                "Check GitHub for Alpha, Beta and stable releases.",
                "GitHub の Alpha、Beta、正式版を確認します。",
                "GitHub에서 Alpha, Beta 및 정식 버전을 확인합니다.",
            ),
            Idle => tr(
                "从 GitHub 获取最新正式版。",
                "Get the latest stable release from GitHub.",
                "GitHub から最新の正式版を取得します。",
                "GitHub에서 최신 정식 버전을 확인합니다.",
            ),
            Checking => tr(
                "正在检查更新…",
                "Checking for updates…",
                "更新を確認中…",
                "업데이트 확인 중…",
            ),
            Unpublished => tr(
                "未找到可用的公开版本。",
                "No public release found.",
                "公開されたバージョンが見つかりません。",
                "공개된 버전이 없습니다.",
            ),
            Current => tr(
                "已是最新版本。",
                "You're up to date.",
                "最新バージョンです。",
                "최신 버전입니다.",
            ),
            CheckFailed => {
                color = DANGER;
                tr(
                    "检查失败，请稍后重试。",
                    "Check failed. Try again later.",
                    "確認に失敗しました。後でお試しください。",
                    "확인 실패. 나중에 다시 시도하세요.",
                )
            }
            Available => {
                color = ACCENT;
                if let Some(package) = updates.release.as_ref().and_then(|r| r.package.as_ref()) {
                    return text(
                        format!("{}  ·  {}", package.name, bytes(package.size)),
                        12.,
                        color,
                    )
                    .whitespace_normal();
                }
                tr(
                    "暂无可验证的对应安装包，请查看发布页。",
                    "No verified package for this build. See releases.",
                    "検証可能な対応パッケージはありません。リリースをご確認ください。",
                    "검증 가능한 패키지가 없습니다. 릴리스를 확인하세요.",
                )
            }
            Downloading(percent, _) => {
                let label = tr("正在下载", "Downloading", "ダウンロード中", "다운로드 중");
                return text(format!("{label}  {percent}%"), 12., ACCENT);
            }
            Importing => tr(
                "正在读取并校验离线安装包…",
                "Checking offline package…",
                "オフラインパッケージを確認中…",
                "오프라인 설치 파일 확인 중…",
            ),
            ImportFailed(error) => return text(error.clone(), 12., DANGER).whitespace_normal(),
            DownloadFailed | InstallFailed(_) => {
                color = DANGER;
                tr(
                    "更新失败，请查看日志或重试。",
                    "Update failed. See Logs or try again.",
                    "更新できません。ログを確認するか、再試行してください。",
                    "업데이트 실패. 로그를 확인하거나 다시 시도하세요.",
                )
            }
            Ready(package) => {
                if let Some((version, checked)) = &package.offline {
                    let warning = if *checked {
                        tr(
                            "与本地清单一致。请确认安装包来源可信，升级后将自动重启。",
                            "Matches the local checksum. Upgrade only if you trust the source. RayKoi will restart.",
                            "ローカルの検証値と一致。入手元を確認してください。更新後に再起動します。",
                            "로컬 체크섬과 일치합니다. 신뢰하는 파일만 설치하세요. 업데이트 후 다시 시작됩니다.",
                        )
                    } else {
                        tr(
                            "无校验清单，无法验证来源。请仅安装可信文件，升级后将自动重启。",
                            "No checksum file. Only install a package you trust. RayKoi will restart.",
                            "チェックサムなし。信頼できるファイルのみインストールしてください。更新後に再起動します。",
                            "체크섬 파일이 없습니다. 신뢰하는 파일만 설치하세요. 업데이트 후 다시 시작됩니다.",
                        )
                    };
                    return text(
                        format!("{version}  ·  {warning}"),
                        12.,
                        if *checked { INK } else { DANGER },
                    )
                    .whitespace_normal();
                }
                color = POSITIVE;
                tr(
                    "已下载并通过校验。更新时会断开代理并重启 RayKoi。",
                    "Downloaded and verified. Updating stops the proxy and restarts RayKoi.",
                    "ダウンロードと検証が完了しました。更新時にプロキシを停止し、RayKoi を再起動します。",
                    "다운로드 및 확인 완료. 업데이트 시 프록시가 중지되고 RayKoi가 다시 시작됩니다.",
                )
            }
            Installing => tr(
                "正在安装更新，完成后将自动重启…",
                "Installing and restarting RayKoi…",
                "インストール後に自動で再起動します…",
                "설치 후 RayKoi를 다시 시작합니다…",
            ),
        };
        let message = match &updates.release {
            Some(r) => format!("{}  ·  {message}", r.version),
            None => message.to_owned(),
        };
        text(message, 12., color).whitespace_normal()
    }

    pub(super) fn update_buttons(&self, cx: &mut Context<Self>) -> Div {
        use Phase::*;
        let updates = &self.extra.updates;
        let mut buttons = row().w_full().flex_wrap().justify_end().gap(px(8.));
        if let Downloading(_, Some(_)) = &updates.phase {
            return buttons.child(pages::action(
                "cancel-update",
                tr(
                    "取消下载",
                    "Cancel download",
                    "ダウンロードを中止",
                    "다운로드 취소",
                ),
                false,
                cx,
                |v, _, _| {
                    if let Downloading(_, cancel) = &mut v.extra.updates.phase
                        && let Some(cancel) = cancel.take()
                    {
                        let _ = cancel.send(());
                    }
                },
            ));
        }
        let offline = || {
            tr(
                "选择安装包",
                "Select installer",
                "パッケージを選択",
                "설치 파일 선택",
            )
        };
        if matches!(updates.phase, Checking) {
            return buttons.child(pages::action(
                "offline-update",
                offline(),
                false,
                cx,
                |v, _, cx| v.choose_package(cx),
            ));
        }
        if updates.phase.busy() {
            return buttons;
        }
        if let Some(package) = updates.phase.prepared() {
            buttons = buttons
                .child(pages::action(
                    "show-update",
                    tr("打开目录", "Show folder", "フォルダー", "폴더 열기"),
                    false,
                    cx,
                    |v, _, cx| {
                        if let Some(p) = v.extra.updates.phase.prepared()
                            && let Some(dir) = p.file.path.parent()
                        {
                            cx.open_with_system(dir);
                        }
                    },
                ))
                .child(pages::action(
                    "dismiss-update",
                    tr("返回", "Back", "戻る", "뒤로"),
                    false,
                    cx,
                    |v, _, _| v.extra.updates.dismiss_package(),
                ));
            let label = if package.offline.is_some() {
                upgrade_label()
            } else {
                update_now_label()
            };
            return buttons.child(pages::action(
                "install-update",
                label,
                true,
                cx,
                |v, _, cx| v.install_update(cx),
            ));
        }
        buttons = buttons
            .child(pages::action(
                "release-page",
                tr("发布页", "Releases", "リリース", "릴리스"),
                false,
                cx,
                |v, _, cx| {
                    if let Some(release) = &v.extra.updates.release {
                        cx.open_url(&format!("{}/tag/{}", update::RELEASES, release.tag));
                    } else {
                        cx.open_url(update::RELEASES);
                    }
                },
            ))
            .child(pages::action(
                "offline-update",
                offline(),
                false,
                cx,
                |v, _, cx| v.choose_package(cx),
            ))
            .child(pages::action(
                "check-update",
                tr(
                    "检查更新",
                    "Check for updates",
                    "更新を確認",
                    "업데이트 확인",
                ),
                false,
                cx,
                |v, _, cx| v.check_updates(cx),
            ));
        if updates
            .release
            .as_ref()
            .is_some_and(|r| r.package.is_some())
        {
            buttons = buttons.child(pages::action(
                "download-update",
                upgrade_label(),
                true,
                cx,
                |v, _, cx| v.download_update(cx),
            ));
        }
        buttons
    }

    pub(in crate::ui::view) fn update_dialog(
        &self,
        seconds: u64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let title = tr(
            "更新已就绪",
            "Update ready",
            "更新の準備ができました",
            "업데이트 준비 완료",
        );
        let message = tr(
            "{s} 秒后将自动安装并重启 RayKoi，代理连接会暂时中断。",
            "RayKoi will install the update and restart in {s} seconds. The proxy will disconnect briefly.",
            "{s} 秒後に自動でインストールして RayKoi を再起動します。プロキシ接続が一時的に切断されます。",
            "{s}초 뒤 자동으로 설치하고 RayKoi를 다시 시작합니다. 프록시 연결이 잠시 끊어집니다.",
        ).replace("{s}", &seconds.to_string());
        let version = self
            .extra
            .updates
            .release
            .as_ref()
            .map(|r| r.version.to_string())
            .unwrap_or_default();
        let panel = column()
            .w(px(388.))
            .p(px(24.))
            .gap(px(16.))
            .rounded(px(12.))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(EDGE))
            .shadow_lg()
            .child(
                row()
                    .gap(px(10.))
                    .child(glyph(IconName::RefreshCw, 20., ACCENT))
                    .child(bold(title, 17., INK)),
            )
            .child(
                column()
                    .gap(px(6.))
                    .child(bold(format!("RayKoi {version}"), 14., ACCENT))
                    .child(text(message, 14., INK).whitespace_normal()),
            )
            .child(
                div().w_full().h(px(4.)).rounded_full().bg(rgb(LINE)).child(
                    div()
                        .h_full()
                        .w(relative(
                            seconds as f32 / crate::ui::updates::COUNTDOWN_SECS as f32,
                        ))
                        .rounded_full()
                        .bg(rgb(ACCENT)),
                ),
            )
            .child(
                row()
                    .justify_end()
                    .gap(px(8.))
                    .child(pages::action(
                        "cancel-countdown",
                        tr("取消", "Cancel", "キャンセル", "취소"),
                        false,
                        cx,
                        |v, _, _| v.extra.updates.cancel_countdown(),
                    ))
                    .child(pages::action(
                        "update-now",
                        update_now_label(),
                        true,
                        cx,
                        |v, _, cx| v.install_update(cx),
                    )),
            );
        row()
            .absolute()
            .size_full()
            .justify_center()
            .bg(rgba(0x00000066))
            .id("update-dialog")
            .occlude()
            .aria_label(title)
            .child(panel)
    }
}

fn upgrade_label() -> &'static str {
    tr(
        "立即升级",
        "Upgrade now",
        "今すぐアップグレード",
        "지금 업그레이드",
    )
}

fn update_now_label() -> &'static str {
    tr("立即更新", "Update now", "今すぐ更新", "지금 업데이트")
}
