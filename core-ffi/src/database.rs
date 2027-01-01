use core_data::{
    DailyMetric, DailyValue, Database, DatabaseError, ImportKind, ImportedMeasurement,
    WeightMeasurement,
};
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

#[uniffi::remote(Record)]
struct WeightMeasurement {
    id: i64,
    measured_at_utc_ms: i64,
    grams: u32,
    health_connect_id: Option<String>,
    zone_offset_seconds: Option<i32>,
}

#[uniffi::remote(Enum)]
enum ImportKind {
    Steps,
    ActiveCalories,
    Distance,
    HeartRate,
    Weight,
    Height,
}

#[uniffi::remote(Enum)]
enum DailyMetric {
    Steps,
    ActiveCalories,
    NonCyclingDistance,
    CyclingDistance,
    HeartRateMin,
    HeartRateAverage,
    HeartRateMax,
}

#[uniffi::remote(Record)]
struct DailyValue {
    day: i64,
    metric: DailyMetric,
    value: f64,
}

#[uniffi::remote(Record)]
struct ImportedMeasurement {
    health_connect_id: String,
    measured_at_utc_ms: i64,
    zone_offset_seconds: Option<i32>,
    value: f64,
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
        Ok(self.0.read_weights(start_utc_ms, end_utc_ms)?)
    }

    pub fn latest_weight(&self) -> Result<Option<WeightMeasurement>, HealthDatabaseError> {
        Ok(self.0.latest_weight()?)
    }

    pub fn has_health_data(&self) -> Result<bool, HealthDatabaseError> {
        Ok(self.0.has_health_data()?)
    }

    #[allow(
        clippy::needless_pass_by_value,
        reason = "UniFFI lifts foreign lists into owned vectors"
    )]
    pub fn replace_daily(
        &self,
        kind: ImportKind,
        start_day: i64,
        end_day: i64,
        values: Vec<DailyValue>,
        imported_at: i64,
        full_history: bool,
    ) -> Result<(), HealthDatabaseError> {
        Ok(self
            .0
            .replace_daily(kind, start_day, end_day, &values, imported_at, full_history)?)
    }

    #[allow(
        clippy::needless_pass_by_value,
        reason = "UniFFI lifts foreign lists into owned vectors"
    )]
    pub fn replace_measurements(
        &self,
        kind: ImportKind,
        start_ms: i64,
        end_ms: i64,
        values: Vec<ImportedMeasurement>,
        imported_at: i64,
        full_history: bool,
    ) -> Result<(), HealthDatabaseError> {
        Ok(self.0.replace_measurements(
            kind,
            start_ms,
            end_ms,
            &values,
            imported_at,
            full_history,
        )?)
    }

    pub fn read_daily(
        &self,
        start_day: i64,
        end_day: i64,
    ) -> Result<Vec<DailyValue>, HealthDatabaseError> {
        Ok(self.0.read_daily(start_day, end_day)?)
    }

    pub fn read_heights(
        &self,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Vec<ImportedMeasurement>, HealthDatabaseError> {
        Ok(self.0.read_heights(start_ms, end_ms)?)
    }

    pub fn last_import(
        &self,
        kind: Option<ImportKind>,
    ) -> Result<Option<i64>, HealthDatabaseError> {
        Ok(self.0.last_import(kind)?)
    }

    pub fn has_imported_history(&self, kind: ImportKind) -> Result<bool, HealthDatabaseError> {
        Ok(self.0.has_imported_history(kind)?)
    }
}
