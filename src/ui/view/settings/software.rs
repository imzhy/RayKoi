use super::*;
use crate::{
    ui::updates::Phase,
    update::{self, Action},
};

impl Dashboard {
    pub(super) fn software_section(&self) -> Section {
        Section {
            title: tr(
                "软件更新",
                "Software updates",
                "ソフトウェア更新",
                "소프트웨어 업데이트",
            ),
            icon: glyph(IconName::RefreshCw, 16., MUTED).into_any_element(),
            items: vec![
                Setting::new(
                    glyph(IconName::HardDrive, 19., INK),
                    concat!("RayKoi ", env!("CARGO_PKG_VERSION")),
                    tr(
                        "检查更新",
                        "Check for updates",
                        "更新を確認",
                        "업데이트 확인",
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
                        "启动后和运行期间每天检查 GitHub 正式版。仅在确认后下载。",
                        "Check GitHub at startup and daily. Downloads require confirmation.",
                        "起動時と毎日 GitHub の正式版を確認します。ダウンロードには確認が必要です。",
                        "시작할 때와 매일 GitHub 정식 버전을 확인합니다. 확인 후에만 다운로드합니다.",
                    ),
                    Control::Toggle(Toggle::AutoCheck, self.store.data.auto_check_updates),
                ),
            ],
        }
    }

    pub(super) fn update_status(&self) -> Div {
        use Phase::*;
        let updates = &self.extra.updates;
        let mut color = MUTED;
        let message = match &updates.phase {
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
                "未找到公开的正式版。",
                "No public stable release found.",
                "公開された正式版が見つかりません。",
                "공개된 정식 버전이 없습니다.",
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
            DownloadFailed | InstallFailed(_) => {
                color = DANGER;
                tr(
                    "更新失败，请查看日志或重新下载。",
                    "Update failed. See Logs or download again.",
                    "更新に失敗しました。ログを確認するか、再度ダウンロードしてください。",
                    "업데이트 실패. 로그를 확인하거나 다시 다운로드하세요.",
                )
            }
            Ready(file) => {
                color = POSITIVE;
                match file.action() {
                    Action::Install => tr(
                        "校验通过。安装时将退出 RayKoi 并断开代理。",
                        "Verified. Installing closes RayKoi and stops the proxy.",
                        "検証済み。インストール時に RayKoi とプロキシを停止します。",
                        "검증 완료. 설치 시 RayKoi와 프록시가 종료됩니다.",
                    ),
                    Action::ReplaceImage => tr(
                        "校验通过。替换当前 AppImage 后，请重新启动。",
                        "Verified. Reopen the AppImage after replacement.",
                        "検証済み。置き換え後に AppImage を再起動してください。",
                        "검증 완료. 교체 후 AppImage를 다시 실행하세요.",
                    ),
                    Action::Extract => tr(
                        "校验通过。解压到同级新目录后将退出，请从新目录启动。",
                        "Verified. RayKoi will extract to a new folder next to this copy and quit. Launch it there.",
                        "検証済み。隣の新しいフォルダーに展開して終了します。そこから起動してください。",
                        "검증 완료. 옆에 새 폴더를 만들어 압축을 풀고 종료합니다. 새 폴더에서 실행하세요.",
                    ),
                }
            }
            Installing => tr(
                "正在校验更新包…",
                "Verifying package…",
                "パッケージを検証中…",
                "패키지 검증 중…",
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
        let mut buttons = row().flex_wrap().justify_end().gap(px(8.));
        if !updates.phase.busy() {
            buttons = buttons.child(pages::action(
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
            ));
        }
        if matches!(updates.phase, Ready(_) | InstallFailed(_)) {
            buttons = buttons.child(pages::action(
                "show-update",
                tr("打开目录", "Show folder", "フォルダー", "폴더 열기"),
                false,
                cx,
                |v, _, cx| {
                    if let Ready(file) | InstallFailed(file) = &v.extra.updates.phase {
                        cx.open_with_system(file.path.parent().unwrap());
                    }
                },
            ));
        } else if !updates.phase.busy() {
            buttons = buttons.child(pages::action(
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
        }
        match &updates.phase {
            Downloading(_, Some(_)) => buttons.child(pages::action(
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
            )),
            Available | DownloadFailed | InstallFailed(_)
                if updates
                    .release
                    .as_ref()
                    .is_some_and(|r| r.package.is_some()) =>
            {
                buttons.child(pages::action(
                    "download-update",
                    tr("下载更新", "Download", "ダウンロード", "다운로드"),
                    true,
                    cx,
                    |v, _, cx| v.download_update(cx),
                ))
            }
            Ready(file) => {
                let action = file.action();
                let label = match action {
                    Action::Install => tr(
                        "退出并安装",
                        "Quit and install",
                        "終了してインストール",
                        "종료 후 설치",
                    ),
                    Action::ReplaceImage => tr(
                        "替换并退出",
                        "Replace and quit",
                        "置き換えて終了",
                        "교체 후 종료",
                    ),
                    Action::Extract => tr(
                        "解压并退出",
                        "Extract and quit",
                        "展開して終了",
                        "압축 풀고 종료",
                    ),
                };
                buttons.child(pages::action(
                    "install-update",
                    label,
                    true,
                    cx,
                    |v, _, cx| v.install_update(cx),
                ))
            }
            _ => buttons,
        }
    }
}
