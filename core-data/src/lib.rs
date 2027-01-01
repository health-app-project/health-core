use std::fmt;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use zeroize::Zeroizing;

mod imports;

pub use imports::{DailyMetric, DailyValue, ImportKind, ImportedMeasurement};

const KEY_LENGTH: usize = 32;
const SCHEMA_VERSION: i32 = 3;
const SELECT_WEIGHTS: &str =
    "SELECT id, measured_at_utc_ms, grams, health_connect_id, zone_offset_seconds
    FROM weight_measurements
    WHERE measured_at_utc_ms >= ?1 AND measured_at_utc_ms < ?2
    ORDER BY measured_at_utc_ms, id";

fn weight_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WeightMeasurement> {
    Ok(WeightMeasurement {
        id: row.get(0)?,
        measured_at_utc_ms: row.get(1)?,
        grams: row.get(2)?,
        health_connect_id: row.get(3)?,
        zone_offset_seconds: row.get(4)?,
    })
}

#[derive(Debug)]
pub enum DatabaseError {
    StorageUnavailable,
    Unreadable,
    UnsupportedSchema,
    OperationFailed,
}

impl fmt::Display for DatabaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::StorageUnavailable => "Cannot access the local database.",
            Self::Unreadable => "Cannot read or verify the local database.",
            Self::UnsupportedSchema => "The local database has an unsupported schema version.",
            Self::OperationFailed => "The local database operation failed.",
        })
    }
}

impl std::error::Error for DatabaseError {}

pub struct WeightMeasurement {
    pub id: i64,
    pub measured_at_utc_ms: i64,
    pub grams: u32,
    pub health_connect_id: Option<String>,
    pub zone_offset_seconds: Option<i32>,
}

pub struct Database {
    connection: Mutex<Connection>,
}

impl Database {
    /// Opens an encrypted database and initializes the schema if recovery leaves it uninitialized.
    ///
    /// # Errors
    /// Returns an error if the database cannot be opened, authenticated, or understood.
    pub fn open(path: &Path, key: &[u8; KEY_LENGTH]) -> Result<Self, DatabaseError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        let mut connection = Connection::open_with_flags(path, flags)
            .map_err(|_| DatabaseError::StorageUnavailable)?;
        key_connection(&connection, key).map_err(|_| DatabaseError::Unreadable)?;
        let cipher_status: String = connection
            .pragma_query_value(None, "cipher_status", |row| row.get(0))
            .map_err(|_| DatabaseError::Unreadable)?;
        if cipher_status != "1" {
            return Err(DatabaseError::Unreadable);
        }

        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| DatabaseError::Unreadable)?;
        let version: i32 = transaction
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|_| DatabaseError::Unreadable)?;
        match version {
            0 => {
                initialize_schema(&transaction)?;
                migrate_to_version_two(&transaction)?;
                migrate_to_version_three(&transaction)?;
            }
            1 => {
                verify_database(&transaction)?;
                migrate_to_version_two(&transaction)?;
                migrate_to_version_three(&transaction)?;
            }
            2 => {
                verify_database(&transaction)?;
                migrate_to_version_three(&transaction)?;
            }
            SCHEMA_VERSION => verify_database(&transaction)?,
            _ => return Err(DatabaseError::UnsupportedSchema),
        }
        transaction
            .prepare(SELECT_WEIGHTS)
            .map_err(|_| DatabaseError::Unreadable)?;
        transaction
            .commit()
            .map_err(|_| DatabaseError::OperationFailed)?;

        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    /// Adds a weight in grams with its measurement time in Unix milliseconds (UTC).
    ///
    /// # Errors
    /// Returns an error if the weight cannot be stored, including when it is zero.
    pub fn add_weight(&self, measured_at_utc_ms: i64, grams: u32) -> Result<i64, DatabaseError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| DatabaseError::OperationFailed)?;
        connection
            .execute(
                "INSERT INTO weight_measurements (measured_at_utc_ms, grams) VALUES (?1, ?2)",
                params![measured_at_utc_ms, grams],
            )
            .map_err(|_| DatabaseError::OperationFailed)?;
        Ok(connection.last_insert_rowid())
    }

    /// Reads weights from the inclusive start to the exclusive end, in chronological order.
    ///
    /// # Errors
    /// Returns an error if the measurements cannot be read.
    pub fn read_weights(
        &self,
        start_utc_ms: i64,
        end_utc_ms: i64,
    ) -> Result<Vec<WeightMeasurement>, DatabaseError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| DatabaseError::OperationFailed)?;
        let mut statement = connection
            .prepare(SELECT_WEIGHTS)
            .map_err(|_| DatabaseError::OperationFailed)?;
        let rows = statement
            .query_map(params![start_utc_ms, end_utc_ms], weight_from_row)
            .map_err(|_| DatabaseError::OperationFailed)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(|_| DatabaseError::OperationFailed)
    }

    /// Reads the newest weight, including manual measurements.
    ///
    /// # Errors
    /// Returns an error if the measurement cannot be read.
    pub fn latest_weight(&self) -> Result<Option<WeightMeasurement>, DatabaseError> {
        self.lock_for_import()?
            .query_row(
                "SELECT id, measured_at_utc_ms, grams, health_connect_id, zone_offset_seconds
                 FROM weight_measurements ORDER BY measured_at_utc_ms DESC, id DESC LIMIT 1",
                [],
                weight_from_row,
            )
            .optional()
            .map_err(|_| DatabaseError::OperationFailed)
    }

    /// Checks whether there are any stored health values.
    ///
    /// # Errors
    /// Returns an error if the tables cannot be read.
    pub fn has_health_data(&self) -> Result<bool, DatabaseError> {
        self.lock_for_import()?
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM daily_health_values)
                     OR EXISTS (SELECT 1 FROM weight_measurements)
                     OR EXISTS (SELECT 1 FROM height_measurements)",
                [],
                |row| row.get(0),
            )
            .map_err(|_| DatabaseError::OperationFailed)
    }
}

fn key_connection(connection: &Connection, key: &[u8; KEY_LENGTH]) -> rusqlite::Result<()> {
    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut raw_key = Zeroizing::new([0_u8; 2 * KEY_LENGTH + 3]);
    raw_key[..2].copy_from_slice(b"x'");
    raw_key[2 * KEY_LENGTH + 2] = b'\'';
    for (byte, digits) in key
        .iter()
        .zip(raw_key[2..2 * KEY_LENGTH + 2].chunks_exact_mut(2))
    {
        digits[0] = HEX_DIGITS[usize::from(byte >> 4)];
        digits[1] = HEX_DIGITS[usize::from(byte & 0x0f)];
    }

    connection.execute_batch("PRAGMA cipher_log_level = NONE; PRAGMA temp_store = MEMORY;")?;
    connection.key(None::<&str>, raw_key.as_slice(), false)
}

fn initialize_schema(connection: &Connection) -> Result<(), DatabaseError> {
    let has_schema: bool = connection
        .query_row("SELECT EXISTS (SELECT 1 FROM sqlite_schema)", [], |row| {
            row.get(0)
        })
        .map_err(|_| DatabaseError::Unreadable)?;
    if has_schema {
        return Err(DatabaseError::UnsupportedSchema);
    }
    connection
        .execute_batch(
            "CREATE TABLE weight_measurements (
                id INTEGER PRIMARY KEY,
                measured_at_utc_ms INTEGER NOT NULL,
                grams INTEGER NOT NULL CHECK (grams > 0)
            ) STRICT;
            CREATE INDEX weight_measurements_by_time ON weight_measurements (measured_at_utc_ms);",
        )
        .map_err(|_| DatabaseError::OperationFailed)?;
    Ok(())
}

fn migrate_to_version_two(connection: &Connection) -> Result<(), DatabaseError> {
    connection.execute_batch(
        "ALTER TABLE weight_measurements ADD COLUMN health_connect_id TEXT;
         ALTER TABLE weight_measurements ADD COLUMN zone_offset_seconds INTEGER;
         CREATE UNIQUE INDEX weight_measurements_by_source ON weight_measurements (health_connect_id);
         CREATE TABLE height_measurements (
            health_connect_id TEXT PRIMARY KEY NOT NULL,
            measured_at_utc_ms INTEGER NOT NULL,
            zone_offset_seconds INTEGER,
            meters REAL NOT NULL CHECK (meters > 0)
         ) STRICT;
         CREATE INDEX height_measurements_by_time ON height_measurements (measured_at_utc_ms);
         CREATE TABLE daily_health_values (
            day INTEGER NOT NULL,
            metric INTEGER NOT NULL,
            value REAL NOT NULL CHECK (value >= 0),
            PRIMARY KEY (metric, day)
         ) STRICT;
         CREATE TABLE health_imports (kind INTEGER PRIMARY KEY, imported_at_utc_ms INTEGER NOT NULL) STRICT;",
    ).map_err(|_| DatabaseError::OperationFailed)
}

fn migrate_to_version_three(connection: &Connection) -> Result<(), DatabaseError> {
    connection
        .execute_batch(
            "ALTER TABLE health_imports ADD COLUMN full_history INTEGER NOT NULL DEFAULT 0
             CHECK (full_history IN (0, 1));",
        )
        .map_err(|_| DatabaseError::OperationFailed)?;
    connection
        .pragma_update(None, "user_version", SCHEMA_VERSION)
        .map_err(|_| DatabaseError::OperationFailed)
}

fn verify_database(connection: &Connection) -> Result<(), DatabaseError> {
    let mut check = connection
        .prepare("PRAGMA cipher_integrity_check")
        .map_err(|_| DatabaseError::Unreadable)?;
    if check.exists([]).map_err(|_| DatabaseError::Unreadable)? {
        return Err(DatabaseError::Unreadable);
    }
    let integrity: String = connection
        .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
        .map_err(|_| DatabaseError::Unreadable)?;
    if integrity != "ok" {
        return Err(DatabaseError::Unreadable);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
