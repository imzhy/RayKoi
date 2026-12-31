use super::*;

fn project(
    icon: IconName,
    name: &'static str,
    purpose: &'static str,
    url: &'static str,
) -> Setting {
    Setting::new(glyph(icon, 19., INK), name, purpose, Control::Project(url))
}

pub(super) fn items() -> Vec<Setting> {
    use IconName::*;

    let core = tr("代理内核", "Proxy core", "プロキシコア", "프록시 코어");
    vec![
        project(
            LayoutDashboard,
            "GPUI",
            tr(
                "界面框架",
                "UI framework",
                "UI フレームワーク",
                "UI 프레임워크",
            ),
            "https://github.com/zed-industries/gpui",
        ),
        project(
            PanelLeft,
            "GPUI Kit",
            tr(
                "界面组件库",
                "UI components",
                "UI コンポーネント",
                "UI 구성 요소",
            ),
            "https://github.com/longbridge/gpui-kit",
        ),
        project(Cpu, "Xray-core", core, "https://github.com/XTLS/Xray-core"),
        project(
            Cpu,
            "sing-box",
            core,
            "https://github.com/SagerNet/sing-box",
        ),
        #[cfg(windows)]
        project(
            Network,
            "Wintun",
            tr(
                "Windows 虚拟网卡",
                "Windows TUN adapter",
                "Windows 仮想アダプター",
                "Windows 가상 어댑터",
            ),
            "https://www.wintun.net/",
        ),
        project(
            Map,
            "v2ray-rules-dat",
            tr(
                "GeoIP 与 GeoSite 分流数据",
                "GeoIP and GeoSite rules",
                "GeoIP・GeoSite ルール",
                "GeoIP 및 GeoSite 규칙",
            ),
            "https://github.com/Loyalsoldier/v2ray-rules-dat",
        ),
        project(
            Globe,
            "domain-list-community",
            tr("域名分类", "Domain lists", "ドメインリスト", "도메인 목록"),
            "https://github.com/v2fly/domain-list-community",
        ),
        project(
            Palette,
            "Lucide",
            tr(
                "界面图标",
                "Interface icons",
                "画面アイコン",
                "인터페이스 아이콘",
            ),
            "https://github.com/lucide-icons/lucide",
        ),
        project(
            Frame,
            "rqrr",
            tr(
                "二维码识别",
                "QR code decoding",
                "QR コードの読み取り",
                "QR 코드 인식",
            ),
            "https://github.com/WanzenBug/rqrr",
        ),
        project(
            Frame,
            "image",
            tr(
                "图片解码",
                "Image decoding",
                "画像のデコード",
                "이미지 디코딩",
            ),
            "https://github.com/image-rs/image",
        ),
        project(
            Network,
            "Tokio",
            tr(
                "异步运行时",
                "Async runtime",
                "非同期ランタイム",
                "비동기 런타임",
            ),
            "https://github.com/tokio-rs/tokio",
        ),
        project(
            Globe,
            "reqwest",
            tr(
                "更新、订阅与测速",
                "Updates, feeds and speed tests",
                "更新、購読と速度テスト",
                "업데이트, 구독 및 속도 테스트",
            ),
            "https://github.com/seanmonstar/reqwest",
        ),
        project(
            FileText,
            "semver",
            tr(
                "版本比较",
                "Version comparison",
                "バージョン比較",
                "버전 비교",
            ),
            "https://github.com/dtolnay/semver",
        ),
        project(
            Globe,
            "rustls",
            tr("TLS 连接", "TLS connections", "TLS 接続", "TLS 연결"),
            "https://github.com/rustls/rustls",
        ),
        project(
            Network,
            "ipnet",
            tr(
                "IP 网段解析",
                "IP network parsing",
                "IP ネットワーク解析",
                "IP 대역 분석",
            ),
            "https://github.com/krisprice/ipnet",
        ),
        project(
            Globe,
            "rust-url",
            tr(
                "链接解析与解码",
                "URL parsing and decoding",
                "URL 解析とデコード",
                "URL 분석 및 디코딩",
            ),
            "https://github.com/servo/rust-url",
        ),
        project(
            FileText,
            "base64",
            tr(
                "节点与订阅解码",
                "Node and feed decoding",
                "ノードと購読のデコード",
                "노드 및 구독 디코딩",
            ),
            "https://github.com/marshallpierce/rust-base64",
        ),
        project(
            FileText,
            "uuid",
            tr(
                "节点 UUID 解析",
                "Node UUID parsing",
                "ノードの UUID 解析",
                "노드 UUID 분석",
            ),
            "https://github.com/uuid-rs/uuid",
        ),
        project(
            HardDrive,
            "sha2",
            tr("文件校验", "File verification", "ファイル検証", "파일 검증"),
            "https://github.com/RustCrypto/hashes",
        ),
        project(
            FileText,
            "Serde",
            tr(
                "数据序列化",
                "Data serialization",
                "データのシリアライズ",
                "데이터 직렬화",
            ),
            "https://github.com/serde-rs/serde",
        ),
        project(
            FileText,
            "serde_json",
            tr(
                "JSON 配置读写",
                "JSON configuration",
                "JSON 設定の読み書き",
                "JSON 설정 읽기 및 쓰기",
            ),
            "https://github.com/serde-rs/json",
        ),
        project(
            Calendar,
            "time",
            tr("日期与时间", "Date and time", "日付と時刻", "날짜 및 시간"),
            "https://github.com/time-rs/time",
        ),
        project(
            Folder,
            "tempfile",
            tr("临时文件", "Temporary files", "一時ファイル", "임시 파일"),
            "https://github.com/Stebalien/tempfile",
        ),
        project(
            Inbox,
            "async-channel",
            tr(
                "异步消息传递",
                "Async messaging",
                "非同期メッセージ通信",
                "비동기 메시지 전달",
            ),
            "https://github.com/smol-rs/async-channel",
        ),
        project(
            CircleAlert,
            "anyhow",
            tr("错误处理", "Error handling", "エラー処理", "오류 처리"),
            "https://github.com/dtolnay/anyhow",
        ),
        project(
            Folder,
            "rust-embed",
            tr(
                "资源嵌入",
                "Embedded assets",
                "リソースの埋め込み",
                "리소스 포함",
            ),
            "https://pyrossh.dev/repos/rust-embed",
        ),
        project(
            Frame,
            "raw-window-handle",
            tr(
                "原生窗口句柄",
                "Native window handles",
                "ネイティブウィンドウハンドル",
                "네이티브 창 핸들",
            ),
            "https://github.com/rust-windowing/raw-window-handle",
        ),
        #[cfg(windows)]
        project(
            Settings,
            "windows-sys",
            tr(
                "Windows 系统接口",
                "Windows APIs",
                "Windows API",
                "Windows API",
            ),
            "https://github.com/microsoft/windows-rs",
        ),
        #[cfg(target_os = "linux")]
        project(
            PanelBottom,
            "ksni",
            tr(
                "Linux 系统托盘",
                "Linux system tray",
                "Linux システムトレイ",
                "Linux 시스템 트레이",
            ),
            "https://github.com/iovxw/ksni",
        ),
        #[cfg(target_os = "linux")]
        project(
            Frame,
            "x11rb",
            tr(
                "X11 窗口管理",
                "X11 window management",
                "X11 ウィンドウ管理",
                "X11 창 관리",
            ),
            "https://github.com/psychon/x11rb",
        ),
        #[cfg(target_os = "linux")]
        project(
            Settings,
            "libc",
            tr(
                "Linux 系统接口",
                "Linux system APIs",
                "Linux システム API",
                "Linux 시스템 API",
            ),
            "https://github.com/rust-lang/libc",
        ),
    ]
}
