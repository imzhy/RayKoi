use super::*;
use std::cell::Cell;

#[derive(Default)]
struct Mock {
    state: Cell<[u16; 2]>,
    fail: Cell<bool>,
}

impl Backend for Mock {
    type Settings = [u16; 2];

    fn local(http: u16, socks: u16) -> Self::Settings {
        [http, socks]
    }

    fn read(&self) -> Result<Self::Settings> {
        Ok(self.state.get())
    }

    fn write(&self, from: &Self::Settings, to: &Self::Settings) -> Result<()> {
        if self.fail.replace(false) {
            self.state.set([to[0], from[1]]);
            bail!("mock partial write");
        }
        self.state.set(*to);
        Ok(())
    }

    fn restore_plan(
        before: &Self::Settings,
        local: &Self::Settings,
        current: &Self::Settings,
    ) -> Self::Settings {
        std::array::from_fn(|i| {
            if local[i] == current[i] {
                before[i]
            } else {
                current[i]
            }
        })
    }
}

#[test]
fn failed_activation_rolls_back_partial_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mock = Mock::default();
    mock.state.set([8000, 8001]);
    mock.fail.set(true);
    assert!(enable(&mock, dir.path(), 10809, 10808).is_err());
    assert_eq!(mock.state.get(), [8000, 8001]);
    assert!(!dir.path().join(FILE).exists());
}

#[test]
fn interrupted_restore_is_retried_and_respects_new_edits() {
    let dir = tempfile::tempdir().unwrap();
    let mock = Mock::default();
    mock.state.set([8000, 8001]);
    enable(&mock, dir.path(), 10809, 10808).unwrap();
    assert_eq!(mock.state.get(), [10809, 10808]);
    mock.fail.set(true);
    assert!(recover_with(&mock, dir.path()).is_err());
    assert!(dir.path().join(FILE).exists());
    mock.state.set([9000, 10808]);
    recover_with(&mock, dir.path()).unwrap();
    assert_eq!(mock.state.get(), [9000, 8001]);
    assert!(!dir.path().join(FILE).exists());
    recover_with(&mock, dir.path()).unwrap();
}

#[test]
fn a_damaged_journal_blocks_overwriting_the_previous_backup() {
    let dir = tempfile::tempdir().unwrap();
    let mock = Mock::default();
    fs::write(dir.path().join(FILE), b"invalid").unwrap();
    assert!(enable(&mock, dir.path(), 10809, 10808).is_err());
    assert_eq!(mock.state.get(), [0, 0]);
    assert_eq!(fs::read(dir.path().join(FILE)).unwrap(), b"invalid");
}

#[cfg(target_os = "linux")]
#[test]
fn respect_desktop_names_and_only_fall_back_if_unspecified() {
    use LinuxDesktop::{Gnome, Plasma};
    let detect = LinuxDesktop::detect;
    assert_eq!(detect("ubuntu:GNOME", "true"), Some(Gnome));
    assert_eq!(detect("gnome", ""), Some(Gnome));
    assert_eq!(detect("KDE", ""), Some(Plasma));
    assert_eq!(detect("other:Plasma", ""), Some(Plasma));
    assert_eq!(detect("", "true"), Some(Plasma));
    assert_eq!(detect("", "1"), Some(Plasma));
    assert_eq!(detect("XFCE", "true"), None);
    assert_eq!(detect("GNOMEish", ""), None);
    assert_eq!(detect("", ""), None);
}

#[cfg(target_os = "linux")]
#[test]
fn unknown_desktop_does_not_create_proxy_journals() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(Guard::pending_for(None, dir.path(), 10809, 10808).is_err());
    assert!(dir.path().read_dir()?.next().is_none());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn gsettings_in_memory_restores_defaults_and_preserves_changed_endpoints() -> Result<()> {
    // Settings::new uses g_memory_settings_backend_new exclusively in tests.
    if !Path::new("/usr/share/glib-2.0/schemas/org.gnome.system.proxy.gschema.xml").exists() {
        eprintln!("Install gsettings-desktop-schemas to run the in-memory GNOME test");
        return Ok(());
    }
    let dir = tempfile::tempdir().unwrap();
    let mut before = Desktop.read()?;
    before[0] = Some("'prior.example'".into());
    before[1] = Some("8091".into());
    before[2] = Some("true".into());
    before[9] = Some("'auto'".into());
    Desktop.write(&Desktop.read()?, &before)?;
    let pending = Guard::pending_for(Some(LinuxDesktop::Gnome), dir.path(), 10809, 10808)?;
    let mut active = Guard {
        dir: dir.path().to_owned(),
        pending: Some(pending),
    };
    let assigned = Desktop::local(10809, 10808);
    assert_eq!(Desktop.read()?, assigned);
    active.restore()?;
    assert_eq!(Desktop.read()?, before);
    assert!(!dir.path().join(FILE).exists());

    // Simulate loss of the owner, followed by an external change.
    enable(&Desktop, dir.path(), 10809, 10808)?;
    let mut edited = assigned.clone();
    edited[0] = Some("'new-host.example'".into());
    Desktop.write(&assigned, &edited)?;
    recover(dir.path())?;
    before[..3].clone_from_slice(&edited[..3]);
    assert_eq!(Desktop.read()?, before);
    Ok(())
}
