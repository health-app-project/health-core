use super::{
    DailyMetric, DailyValue, Database, DatabaseError, ImportKind, ImportedMeasurement, KEY_LENGTH,
};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const KEY: [u8; KEY_LENGTH] = [41; KEY_LENGTH];

#[test]
fn recovers_an_interrupted_schema_write() -> Result<(), Box<dyn std::error::Error>> {
    const CHILD_PATH: &str = "HEALTH_TEST_INTERRUPTED_DB";
    const INTERRUPTED: i32 = 86;
    if let Some(path) = std::env::var_os(CHILD_PATH) {
        let connection = rusqlite::Connection::open(path)?;
        super::key_connection(&connection, &KEY)?;
        connection.execute_batch(
            "PRAGMA synchronous = FULL; PRAGMA cache_size = 1; BEGIN IMMEDIATE;
             CREATE TABLE interrupted (payload BLOB);
             WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<32)
             INSERT INTO interrupted SELECT zeroblob(8192) FROM n;",
        )?;
        std::process::exit(INTERRUPTED);
    }

    let directory = TestDirectory::new()?;
    let path = directory.database_path();
    let child = Command::new(std::env::current_exe()?)
        .args(["--exact", "tests::recovers_an_interrupted_schema_write"])
        .env(CHILD_PATH, &path)
        .output()?;
    assert_eq!(child.status.code(), Some(INTERRUPTED));
    assert!(fs::metadata(&path)?.len() > 0);
    let journal = directory.0.join("health.db-journal");
    assert!(fs::read(&journal)?.starts_with(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]));

    let database = Database::open(&path, &KEY)?;
    assert!(database.read_weights(0, 100)?.is_empty());
    assert!(!journal.exists());
    Ok(())
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> io::Result<Self> {
        static NEXT_DIRECTORY: AtomicUsize = AtomicUsize::new(0);
        loop {
            let number = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("health-core-test-{}-{number}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error),
            }
        }
    }

    fn database_path(&self) -> PathBuf {
        self.0.join("health.db")
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn rereads_weights_in_order_after_reopening() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let path = directory.database_path();
    let database = Database::open(&path, &KEY)?;
    let later = database.add_weight(20, 72_504)?;
    let earlier = database.add_weight(10, 72_505)?;
    database.add_weight(30, 72_503)?;
    drop(database);

    let database = Database::open(&path, &KEY)?;
    let weights = database.read_weights(10, 30)?;
    assert_eq!(weights.len(), 2);
    assert!(
        weights[0].id == earlier
            && weights[0].measured_at_utc_ms == 10
            && weights[0].grams == 72_505
    );
    assert!(
        weights[1].id == later && weights[1].measured_at_utc_ms == 20 && weights[1].grams == 72_504
    );
    assert!(!fs::read(path)?.starts_with(b"SQLite format 3"));
    Ok(())
}

#[test]
fn rejects_the_wrong_key_without_modifying_the_file() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let path = directory.database_path();
    drop(Database::open(&path, &KEY)?);
    let original = fs::read(&path)?;

    assert!(matches!(
        Database::open(&path, &[42; KEY_LENGTH]),
        Err(DatabaseError::Unreadable)
    ));
    assert!(original == fs::read(path)?);
    Ok(())
}

#[test]
fn rejects_an_altered_page_without_modifying_the_file() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let path = directory.database_path();
    let database = Database::open(&path, &KEY)?;
    database.add_weight(10, 72_505)?;
    drop(database);
    let mut altered = fs::read(&path)?;
    let offset = altered.len() / 2;
    altered[offset] ^= 1;
    fs::write(&path, &altered)?;

    assert!(matches!(
        Database::open(&path, &KEY),
        Err(DatabaseError::Unreadable)
    ));
    assert!(altered == fs::read(path)?);
    Ok(())
}

#[test]
fn rejects_an_unknown_schema_without_modifying_the_file() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = TestDirectory::new()?;
    let path = directory.database_path();
    drop(Database::open(&path, &KEY)?);
    let connection = rusqlite::Connection::open(&path)?;
    super::key_connection(&connection, &KEY)?;
    connection.pragma_update(None, "user_version", 99)?;
    drop(connection);
    let original = fs::read(&path)?;

    assert!(matches!(
        Database::open(&path, &KEY),
        Err(DatabaseError::UnsupportedSchema)
    ));
    assert!(original == fs::read(path)?);
    Ok(())
}

#[test]
fn migrates_version_one_without_changing_manual_weights() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = TestDirectory::new()?;
    let path = directory.database_path();
    let connection = rusqlite::Connection::open(&path)?;
    super::key_connection(&connection, &KEY)?;
    super::initialize_schema(&connection)?;
    connection.pragma_update(None, "user_version", 1)?;
    connection.execute("INSERT INTO weight_measurements VALUES (19, 10, 72505)", [])?;
    drop(connection);

    let database = Database::open(&path, &KEY)?;
    let values = database.read_weights(0, 100)?;
    assert_eq!(values.len(), 1);
    let value = &values[0];
    assert!(value.id == 19 && value.grams == 72_505 && value.health_connect_id.is_none());
    assert!(database.read_daily(0, 100)?.is_empty());
    Ok(())
}

fn measurement(id: &str, time: i64, value: f64) -> ImportedMeasurement {
    ImportedMeasurement {
        health_connect_id: id.into(),
        measured_at_utc_ms: time,
        zone_offset_seconds: Some(3600),
        value,
    }
}

#[test]
fn reconciles_weights_without_duplicates_or_changes_outside_the_window()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let database = Database::open(&directory.database_path(), &KEY)?;
    let manual = database.add_weight(20, 72_500)?;
    let initial = [
        measurement("keep", 20, 72_000.0),
        measurement("remove", 30, 73_000.0),
        measurement("outside", 140, 74_000.0),
    ];
    database.replace_measurements(ImportKind::Weight, 0, 200, &initial, 100, false)?;
    let before = database.read_weights(0, 200)?;
    database.replace_measurements(ImportKind::Weight, 0, 200, &initial, 100, false)?;
    let after = database.read_weights(0, 200)?;
    assert_eq!(
        before.iter().map(|row| row.id).collect::<Vec<_>>(),
        after.iter().map(|row| row.id).collect::<Vec<_>>()
    );
    let new = [
        measurement("keep", 25, 72_100.0),
        measurement("outside", 80, 72_200.0),
    ];
    database.replace_measurements(ImportKind::Weight, 0, 100, &new, 101, false)?;
    database.replace_measurements(ImportKind::Weight, 0, 100, &[], 102, false)?;
    let values = database.read_weights(0, 200)?;
    assert_eq!(values.len(), 3);
    assert!(
        values
            .iter()
            .any(|row| row.id == manual && row.grams == 72_500)
    );
    assert!(
        values
            .iter()
            .any(|row| row.measured_at_utc_ms == 25 && row.zone_offset_seconds == Some(3600))
    );
    assert!(
        values
            .iter()
            .any(|row| row.measured_at_utc_ms == 140 && row.grams == 74_000)
    );
    Ok(())
}

#[test]
fn replaces_heights_and_preserves_a_type_after_an_empty_read()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let database = Database::open(&directory.database_path(), &KEY)?;
    let values = [
        measurement("first", 10, 1.80),
        measurement("second", 20, 1.81),
    ];
    database.replace_measurements(ImportKind::Height, 0, 100, &values, 100, false)?;
    database.replace_measurements(ImportKind::Height, 0, 100, &values[..1], 101, false)?;
    database.replace_measurements(ImportKind::Height, 0, 100, &[], 102, false)?;
    let rows = database.read_heights(0, 100)?;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].health_connect_id == "first" && (rows[0].value - 1.80).abs() < f64::EPSILON);
    assert_eq!(database.last_import(Some(ImportKind::Height))?, Some(102));
    Ok(())
}

#[test]
fn rolls_back_failed_daily_batches() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let database = Database::open(&directory.database_path(), &KEY)?;
    let value = || DailyValue {
        day: 2,
        metric: DailyMetric::NonCyclingDistance,
        value: 500.0,
    };
    database.replace_daily(ImportKind::Distance, 1, 3, &[value()], 100, false)?;
    database.replace_daily(ImportKind::Distance, 1, 3, &[value()], 100, false)?;
    let invalid =
        database.replace_daily(ImportKind::Distance, 1, 3, &[value(), value()], 200, true);
    assert!(matches!(invalid, Err(DatabaseError::OperationFailed)));
    assert_eq!(database.last_import(None)?, Some(100));
    let rows = database.read_daily(1, 3)?;
    assert_eq!(rows.len(), 1);
    assert!((rows[0].value - 500.0).abs() < f64::EPSILON);
    assert!(!database.has_imported_history(ImportKind::Distance)?);
    Ok(())
}

#[test]
fn preserves_empty_daily_types_and_replaces_each_distance_independently()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let database = Database::open(&directory.database_path(), &KEY)?;
    let walk = DailyValue {
        day: 1,
        metric: DailyMetric::NonCyclingDistance,
        value: 500.0,
    };
    let cycling = DailyValue {
        day: 1,
        metric: DailyMetric::CyclingDistance,
        value: 1000.0,
    };
    let steps = DailyValue {
        day: 1,
        metric: DailyMetric::Steps,
        value: 100.0,
    };
    database.replace_daily(ImportKind::Steps, 0, 3, &[steps], 100, false)?;
    database.replace_daily(ImportKind::Distance, 0, 3, &[walk, cycling], 100, false)?;
    database.replace_daily(ImportKind::Steps, 0, 3, &[], 200, false)?;
    database.replace_daily(ImportKind::Distance, 0, 3, &[], 200, false)?;

    assert_eq!(database.read_daily(1, 2)?.len(), 3);
    for metric in [
        DailyMetric::NonCyclingDistance,
        DailyMetric::CyclingDistance,
    ] {
        let updated = DailyValue {
            day: 2,
            metric,
            value: 1500.0,
        };
        database.replace_daily(ImportKind::Distance, 0, 3, &[updated], 300, false)?;
        let rows = database.read_daily(0, 3)?;
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().any(|row| row.metric == metric && row.day == 2));
    }
    assert_eq!(database.read_daily(1, 2)?.len(), 1);
    Ok(())
}

#[test]
fn tracks_completed_history_by_type_after_migrating_version_two()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let path = directory.database_path();
    let connection = rusqlite::Connection::open(&path)?;
    super::key_connection(&connection, &KEY)?;
    super::initialize_schema(&connection)?;
    super::migrate_to_version_two(&connection)?;
    connection.pragma_update(None, "user_version", 2)?;
    connection.execute("INSERT INTO health_imports VALUES (1, 100)", [])?;
    connection.execute("INSERT INTO daily_health_values VALUES (1, 1, 20)", [])?;
    drop(connection);

    let database = Database::open(&path, &KEY)?;
    assert_eq!(database.last_import(Some(ImportKind::Steps))?, Some(100));
    assert_eq!(database.read_daily(0, 2)?.len(), 1);
    assert!(!database.has_imported_history(ImportKind::Steps)?);
    database.replace_daily(ImportKind::Steps, 0, 2, &[], 200, true)?;
    database.replace_daily(ImportKind::Steps, 0, 2, &[], 300, false)?;
    database.replace_measurements(ImportKind::Weight, 0, 200, &[], 200, true)?;
    drop(database);

    let database = Database::open(&path, &KEY)?;
    assert!(database.has_imported_history(ImportKind::Steps)?);
    assert!(database.has_imported_history(ImportKind::Weight)?);
    assert!(!database.has_imported_history(ImportKind::Distance)?);
    assert_eq!(database.last_import(Some(ImportKind::Steps))?, Some(300));
    Ok(())
}

#[test]
fn finds_the_newest_weight_and_identifies_stored_values() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = TestDirectory::new()?;
    let database = Database::open(&directory.database_path(), &KEY)?;
    assert!(database.latest_weight()?.is_none());
    assert!(!database.has_health_data()?);
    let latest = database.add_weight(20, 72_000)?;
    database.add_weight(10, 70_000)?;
    assert!(database.has_health_data()?);
    assert_eq!(database.latest_weight()?.map(|row| row.id), Some(latest));
    Ok(())
}

#[test]
fn initializes_an_empty_file_left_by_an_interrupted_creation()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let path = directory.database_path();
    fs::File::create(&path)?;

    let database = Database::open(&path, &KEY)?;
    assert!(database.read_weights(0, 100)?.is_empty());
    database.add_weight(10, 72_505)?;
    assert_eq!(database.read_weights(0, 100)?.len(), 1);
    Ok(())
}
