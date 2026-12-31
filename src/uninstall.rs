//! The DEB desktop action runs as the user. Only dpkg needs elevation.
use crate::{
    autostart,
    i18n::{self, tr},
    store,
};
use anyhow::{Context, Result, ensure};
use std::{env, path::Path, process::Command};

fn dialog() -> Command {
    let mut command = Command::new("/usr/bin/zenity");
    command.args(["--title", "RayKoi", "--width=480"]);
    command
}

fn confirm() -> Result<Option<bool>> {
    let label = tr(
        "保留本地数据（节点、订阅、流量、配置等）",
        "Keep local data (nodes, subscriptions, traffic and settings)",
        "ローカルデータを保持（ノード、購読、通信量、設定など）",
        "로컬 데이터 유지 (노드, 구독, 트래픽, 설정 등)",
    );
    let answer = dialog().args([
        "--list", "--checklist", "--hide-header", "--column=", "--column=Data",
        "--print-column=2", "--text",
        tr(
            "卸载系统中的 RayKoi？取消勾选将永久删除当前用户的数据，便携版也会受影响。",
            "Uninstall RayKoi for all users? Unchecking the box permanently deletes your data, including data shared with portable copies.",
            "RayKoi をアンインストールしますか？チェックを外すと、ポータブル版と共有するこのユーザーのデータも削除されます。",
            "RayKoi를 제거할까요? 선택을 해제하면 휴대용 버전과 공유하는 현재 사용자의 데이터도 영구 삭제됩니다.",
        ),
        "--ok-label", tr("卸载", "Uninstall", "アンインストール", "제거"),
        "TRUE", label,
    ]).output().context("无法启动卸载界面，请安装 zenity")?;
    if !answer.status.success() {
        return Ok(None);
    }
    let selected = std::str::from_utf8(&answer.stdout)?.trim();
    if selected == label {
        return Ok(Some(true));
    }
    ensure!(selected.is_empty(), "无法确认本地数据选项");
    let delete = dialog()
        .args([
            "--question",
            "--default-cancel",
            "--text",
            tr(
                "确认卸载并永久删除当前用户的 RayKoi 数据？此操作无法撤销。",
                "Uninstall and permanently delete your RayKoi data? This cannot be undone.",
                "アンインストールしてこのユーザーのデータを完全に削除しますか？元に戻せません。",
                "제거하고 현재 사용자의 데이터를 영구 삭제할까요? 취소할 수 없습니다.",
            ),
        ])
        .status()?;
    Ok(delete.success().then_some(false))
}

fn remove() -> Result<()> {
    let exe = env::current_exe()?;
    ensure!(
        exe == Path::new("/usr/lib/raykoi/raykoi"),
        "此选项仅供 DEB 安装版使用"
    );
    let Some(keep) = confirm()? else {
        return Ok(());
    };
    store::uninstall(keep, || {
        let status = Command::new("/usr/bin/pkexec")
            .args(["/usr/bin/dpkg", "--remove", "raykoi"])
            .status()
            .context("无法启动 pkexec")?;
        ensure!(status.success(), "卸载失败或授权已取消");
        // A different portable copy may own the login entry.
        if let Err(e) = autostart::remove_installed(&exe) {
            eprintln!("RayKoi: {e:#}");
        }
        Ok(())
    })
}

pub(crate) fn run() -> Result<()> {
    i18n::apply(i18n::LanguageChoice::System);
    remove().inspect_err(|e| {
        let _ = dialog()
            .args(["--error", "--no-markup", "--text", &format!("{e:#}")])
            .status();
    })
}
