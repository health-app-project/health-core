use super::{Database, DatabaseError, KEY_LENGTH};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const KEY: [u8; KEY_LENGTH] = [41; KEY_LENGTH];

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
    connection.pragma_update(None, "user_version", 2)?;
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
