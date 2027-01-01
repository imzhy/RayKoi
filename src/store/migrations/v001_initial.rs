//! V1 starts with separate settings and node storage. Node storage is
//! created lazily on the first save. Never import pre-baseline fields.
use super::Documents;
use anyhow::Result;

pub(super) fn apply(files: &mut Documents) -> Result<()> {
    if files.settings.is_none() {
        files.settings = Some(
            br#"{
  "language": "system",
  "theme": "system",
  "minimize": false,
  "auto_refresh": false,
  "auto_check_updates": true,
  "update_channel": "stable",
  "rules": {
    "mode": "Proxy",
    "direct": "",
    "proxy": "",
    "blocked": "",
    "lan": true,
    "dns": "",
    "internal_dns": ""
  }
}
"#
            .to_vec(),
        );
    }
    Ok(())
}
