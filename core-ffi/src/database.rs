use core_data::{Database, DatabaseError};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use zeroize::Zeroizing;

#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum HealthDatabaseError {
    InvalidKey,
    StorageUnavailable,
    Unreadable,
    UnsupportedSchema,
    OperationFailed,
}

impl fmt::Display for HealthDatabaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey => formatter.write_str("The local database key must be 32 bytes."),
            Self::StorageUnavailable => DatabaseError::StorageUnavailable.fmt(formatter),
            Self::Unreadable => DatabaseError::Unreadable.fmt(formatter),
            Self::UnsupportedSchema => DatabaseError::UnsupportedSchema.fmt(formatter),
            Self::OperationFailed => DatabaseError::OperationFailed.fmt(formatter),
        }
    }
}

impl std::error::Error for HealthDatabaseError {}

impl From<DatabaseError> for HealthDatabaseError {
    fn from(error: DatabaseError) -> Self {
        match error {
            DatabaseError::StorageUnavailable => Self::StorageUnavailable,
            DatabaseError::Unreadable => Self::Unreadable,
            DatabaseError::UnsupportedSchema => Self::UnsupportedSchema,
            DatabaseError::OperationFailed => Self::OperationFailed,
        }
    }
}

#[derive(uniffi::Record)]
pub struct WeightMeasurement {
    pub id: i64,
    pub measured_at_utc_ms: i64,
    pub grams: u32,
}

#[derive(uniffi::Object)]
pub struct HealthDatabase(Database);

#[uniffi::export]
impl HealthDatabase {
    #[uniffi::constructor]
    pub fn open(path: String, key: Vec<u8>) -> Result<Arc<Self>, HealthDatabaseError> {
        let key = Zeroizing::new(key);
        let key_bytes = key
            .as_slice()
            .try_into()
            .map_err(|_| HealthDatabaseError::InvalidKey)?;
        Ok(Arc::new(Self(Database::open(
            &PathBuf::from(path),
            key_bytes,
        )?)))
    }

    pub fn add_weight(
        &self,
        measured_at_utc_ms: i64,
        grams: u32,
    ) -> Result<i64, HealthDatabaseError> {
        Ok(self.0.add_weight(measured_at_utc_ms, grams)?)
    }

    pub fn read_weights(
        &self,
        start_utc_ms: i64,
        end_utc_ms: i64,
    ) -> Result<Vec<WeightMeasurement>, HealthDatabaseError> {
        Ok(self
            .0
            .read_weights(start_utc_ms, end_utc_ms)?
            .into_iter()
            .map(|measurement| WeightMeasurement {
                id: measurement.id,
                measured_at_utc_ms: measurement.measured_at_utc_ms,
                grams: measurement.grams,
            })
            .collect())
    }
}
