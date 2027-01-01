use super::*;
use crate::{catalog::ThemeChoice, store::Store};

#[test]
fn v2_keeps_v1_manual_nodes_independent_and_preserves_new_batches() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    run(dir, &MIGRATIONS[..1])?;
    let profile = dir.join(PROFILE);
    let legacy = profile_bytes(
        br#"{
            "next": 4, "selected": 2,
            "nodes": [
                {"id": 1, "feed": null, "link": "trojan://pw@a.example:443"},
                {"id": 2, "feed": null, "link": "trojan://pw@b.example:443"},
                {"id": 4, "feed": 3, "link": "trojan://pw@c.example:443"}
            ],
            "feeds": [{"id": 3, "url": "https://feed.example/a", "updated": 0}]
        }"#
        .to_vec(),
        true,
    )?;
    fs::write(&profile, &legacy)?;
    let mut store = Store::open(dir)?;
    let history = fs::read(dir.join(HISTORY))?;
    assert_eq!(fs::read(&profile)?, legacy);
    let mut next = store.data.clone();
    next.manual(vec![
        "trojan://pw@d.example:443".into(),
        "trojan://pw@e.example:443".into(),
    ]);
    let batch = next.nodes[3].group();
    assert!(batch > 4);
    store.commit(next)?;
    drop(store);
    let (db, _) = open(dir)?;
    assert_eq!(db.selected, Some(2));
    assert_eq!(db.nodes[0].group(), 1);
    assert_eq!(db.nodes[1].group(), 2);
    assert_eq!(db.nodes[2].group(), 3);
    assert_eq!(db.nodes[3].group(), batch);
    assert_eq!(db.nodes[4].group(), batch);
    assert_eq!(fs::read(dir.join(HISTORY))?, history);
    assert!(run(dir, &MIGRATIONS[..1]).is_err());
    Ok(())
}

#[test]
fn v2_keeps_profiles_lazy_and_rejects_invalid_batches_before_publishing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    run(dir, &MIGRATIONS[..1])?;
    let history = fs::read(dir.join(HISTORY))?;
    let profile = dir.join(PROFILE);
    let invalid = profile_bytes(
        br#"{"next":1,"selected":1,"feeds":[],"nodes":[
            {"id":1,"feed":null,"link":"trojan://pw@a.example:443","batch":1}
        ]}"#
        .to_vec(),
        true,
    )?;
    fs::write(&profile, &invalid)?;
    assert!(open(dir).is_err());
    assert_eq!(fs::read(&profile)?, invalid);
    assert_eq!(fs::read(dir.join(HISTORY))?, history);
    fs::remove_file(&profile)?;
    open(dir)?;
    assert!(!profile.exists());
    Ok(())
}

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
