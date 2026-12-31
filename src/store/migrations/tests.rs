use super::*;
use crate::catalog::ThemeChoice;

const SECOND: Migration = Migration {
    version: 2,
    description: "test-only",
    source: "test-only v2",
    apply: |files| {
        ensure!(
            files.settings.is_some() && files.profile.is_none(),
            "wrong order or repeated step"
        );
        files.settings = Some(br#"{"theme":"dark"}"#.to_vec());
        files.profile = Some(serde_json::to_vec(&Catalog::default())?);
        Ok(())
    },
};

#[test]
fn versioned_steps_are_ordered_and_never_rerun() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let steps = [MIGRATIONS[0], SECOND];
    let (db, _) = run(dir, &steps)?;
    assert_eq!(db.theme, ThemeChoice::Dark);
    let file = dir.join(HISTORY);
    let before = fs::read(&file)?;
    let log: Vec<Applied> = serde_json::from_slice(&before)?;
    assert_eq!(log.len(), 2);
    assert_eq!(log[1].checksum, SECOND.checksum());
    assert!(dir.join(PROFILE).is_file());
    assert!(!dir.join(PENDING).exists());
    fs::write(dir.join(SETTINGS), br#"{"theme":"light"}"#)?;
    assert_eq!(run(dir, &steps)?.0.theme, ThemeChoice::Light);
    assert_eq!(fs::read(file)?, before);
    Ok(())
}

#[test]
fn incompatible_or_edited_history_stops_before_writing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let initial = MIGRATIONS[0];
    for invalid in [
        initial,
        Migration {
            version: 3,
            ..SECOND
        },
    ] {
        assert!(run(dir, &[initial, invalid]).is_err());
    }
    assert!(!dir.join(HISTORY).exists());
    run(dir, &[initial, SECOND])?;
    let file = dir.join(HISTORY);
    let before = fs::read(&file)?;
    assert!(run(dir, &[initial]).is_err());
    assert!(
        run(
            dir,
            &[
                initial,
                Migration {
                    source: "changed",
                    ..SECOND
                }
            ]
        )
        .is_err()
    );
    assert_eq!(fs::read(&file)?, before);
    fs::write(&file, "[]")?;
    assert!(open(dir).is_err());
    assert_eq!(fs::read(&file)?, b"[]");
    Ok(())
}

#[test]
fn failed_step_or_invalid_output_leaves_both_files_intact() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    run(dir, &MIGRATIONS[..1])?;
    let before = fs::read(dir.join(HISTORY))?;
    let settings = fs::read(dir.join(SETTINGS))?;
    for step in [
        Migration {
            apply: |files| {
                files.settings = Some(b"{}".to_vec());
                anyhow::bail!("migration failed")
            },
            ..SECOND
        },
        Migration {
            apply: |files| {
                files.settings = Some(br#"{"theme":"unknown"}"#.to_vec());
                Ok(())
            },
            ..SECOND
        },
    ] {
        assert!(run(dir, &[MIGRATIONS[0], step]).is_err());
        assert_eq!(fs::read(dir.join(HISTORY))?, before);
        assert_eq!(fs::read(dir.join(SETTINGS))?, settings);
        assert!(!dir.join(PENDING).exists());
    }
    Ok(())
}

#[test]
fn interrupted_commit_replays_only_matching_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let steps = [MIGRATIONS[0], SECOND];
    run(dir, &steps[..1])?;
    let log = fs::read(dir.join(HISTORY))?;
    let mut history: Vec<Applied> = serde_json::from_slice(&log)?;
    history.push(Applied {
        version: SECOND.version,
        description: SECOND.description.into(),
        checksum: SECOND.checksum(),
        applied_at: 42,
    });
    let path = dir.join(SETTINGS);
    let next = br#"{"theme":"dark"}"#;
    let pending = Pending {
        settings: Some(Change::new(Some(&fs::read(&path)?), next)),
        profile: None,
        history: Change::new(Some(&log), &serde_json::to_vec_pretty(&history)?),
    };
    fs::write(dir.join(PENDING), serde_json::to_vec(&pending)?)?;
    fs::write(&path, b"{}")?;
    assert!(run(dir, &steps).is_err());
    assert_eq!(fs::read(&path)?, b"{}");
    assert_eq!(fs::read(dir.join(HISTORY))?, log);
    // Power loss after replacing settings but before publishing the history.
    fs::write(&path, next)?;
    assert_eq!(run(dir, &steps)?.0.theme, ThemeChoice::Dark);
    assert!(!dir.join(PENDING).exists());
    assert_eq!(
        fs::read(dir.join(HISTORY))?,
        serde_json::to_vec_pretty(&history)?
    );
    Ok(())
}

#[test]
fn invalid_unversioned_input_is_not_baselined_or_modified() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let path = dir.join(SETTINGS);
    let bad = br#"{"unknown_key":true}"#;
    fs::write(&path, bad)?;
    assert!(open(dir).is_err());
    assert_eq!(fs::read(path)?, bad);
    assert!(!dir.join(HISTORY).exists());
    Ok(())
}
