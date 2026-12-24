use rusqlite::Connection;
use std::{
    env, fs,
    process::{self, Command},
};

// Run the exact DDL inside an uncommitted transaction and terminate without Drop.
#[test]
fn interrupted_upgrade_is_retryable() -> anyhow::Result<()> {
    const CHILD: &str = "WORK_MIGRATION_CHILD";
    if let Some(path) = env::var_os(CHILD) {
        let db = Connection::open(path)?;
        db.execute_batch("BEGIN IMMEDIATE")?;
        db.execute_batch(include_str!("../migrations/002.sql"))?;
        process::exit(73)
    }
    let root = env::temp_dir().join(format!(
        "work-interrupt-{}-{}",
        process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&root)?;
    let file = root.join("sample.sqlite");
    let db = Connection::open(&file)?;
    db.execute_batch(include_str!("../migrations/001.sql"))?;
    let mut scene = handoff::sample().scene;
    scene.draft.push_str("保留这句");
    db.execute(
        "INSERT INTO reading VALUES(1,9,?)",
        [serde_json::to_string(&scene)?],
    )?;
    drop(db);
    let status = Command::new(env::current_exe()?)
        .args(["--exact", "interrupted_upgrade_is_retryable"])
        .env(CHILD, &file)
        .status()?;
    assert_eq!(status.code(), Some(73));
    let db = Connection::open(&file)?;
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))?,
        1
    );
    drop(db);
    let recovered = records::Core::open(&file)?.read()?;
    assert_eq!(recovered.revision, 9);
    assert_eq!(recovered.scene, scene);
    fs::remove_dir_all(root)?;
    Ok(())
}

// Same drill for the v3 step: run its DDL uncommitted and terminate.
#[test]
fn interrupted_v3_upgrade_is_retryable() -> anyhow::Result<()> {
    const CHILD: &str = "WORK_MIGRATION_V3_CHILD";
    if let Some(path) = env::var_os(CHILD) {
        let db = Connection::open(path)?;
        db.execute_batch("BEGIN IMMEDIATE")?;
        db.execute_batch(include_str!("../migrations/003.sql"))?;
        process::exit(73)
    }
    let root = env::temp_dir().join(format!(
        "work-interrupt-v3-{}-{}",
        process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&root)?;
    let file = root.join("sample.sqlite");
    let db = Connection::open(&file)?;
    db.execute_batch(include_str!("../migrations/001.sql"))?;
    let mut scene = handoff::sample().scene;
    scene.draft.push_str("v2 保留");
    db.execute(
        "INSERT INTO reading VALUES(1,9,?)",
        [serde_json::to_string(&scene)?],
    )?;
    db.execute_batch(include_str!("../migrations/002.sql"))?;
    let report = &handoff::sample().reports[0];
    db.execute(
        "INSERT INTO reports VALUES(?,?,?,?,?,?)",
        rusqlite::params![
            report.source,
            report.account,
            report.event,
            report.target,
            report.version,
            serde_json::to_string(report)?
        ],
    )?;
    drop(db);
    let status = Command::new(env::current_exe()?)
        .args(["--exact", "interrupted_v3_upgrade_is_retryable"])
        .env(CHILD, &file)
        .status()?;
    assert_eq!(status.code(), Some(73));
    let db = Connection::open(&file)?;
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))?,
        2
    );
    drop(db);
    let recovered = records::Core::open(&file)?.read()?;
    assert_eq!(recovered.revision, 9);
    assert_eq!(recovered.scene, scene);
    fs::remove_dir_all(root)?;
    Ok(())
}
