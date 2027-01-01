use std::collections::HashSet;
use std::sync::MutexGuard;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::{Database, DatabaseError};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum ImportKind {
    Steps = 1,
    ActiveCalories = 2,
    Distance = 3,
    HeartRate = 4,
    Weight = 5,
    Height = 6,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum DailyMetric {
    Steps = 1,
    ActiveCalories = 2,
    NonCyclingDistance = 3,
    CyclingDistance = 4,
    HeartRateMin = 5,
    HeartRateAverage = 6,
    HeartRateMax = 7,
}

impl ImportKind {
    fn daily_metrics(self) -> Result<(DailyMetric, DailyMetric), DatabaseError> {
        use DailyMetric::{
            ActiveCalories, CyclingDistance, HeartRateMax, HeartRateMin, NonCyclingDistance, Steps,
        };
        match self {
            Self::Steps => Ok((Steps, Steps)),
            Self::ActiveCalories => Ok((ActiveCalories, ActiveCalories)),
            Self::Distance => Ok((NonCyclingDistance, CyclingDistance)),
            Self::HeartRate => Ok((HeartRateMin, HeartRateMax)),
            Self::Weight | Self::Height => Err(DatabaseError::OperationFailed),
        }
    }
}

impl DailyMetric {
    fn from_sql(value: i64) -> rusqlite::Result<Self> {
        match value {
            1 => Ok(Self::Steps),
            2 => Ok(Self::ActiveCalories),
            3 => Ok(Self::NonCyclingDistance),
            4 => Ok(Self::CyclingDistance),
            5 => Ok(Self::HeartRateMin),
            6 => Ok(Self::HeartRateAverage),
            7 => Ok(Self::HeartRateMax),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

pub struct DailyValue {
    pub day: i64,
    pub metric: DailyMetric,
    pub value: f64,
}

pub struct ImportedMeasurement {
    pub health_connect_id: String,
    pub measured_at_utc_ms: i64,
    pub zone_offset_seconds: Option<i32>,
    pub value: f64,
}

impl Database {
    /// Replaces daily values of one type in an inclusive-start, exclusive-end epoch-day range.
    /// Empty responses preserve stored values. The two distance metrics are handled separately.
    ///
    /// # Errors
    /// Returns an error if the batch does not belong to the range and type or cannot be committed.
    pub fn replace_daily(
        &self,
        kind: ImportKind,
        start_day: i64,
        end_day: i64,
        values: &[DailyValue],
        imported_at: i64,
        full_history: bool,
    ) -> Result<(), DatabaseError> {
        let (first, last) = kind.daily_metrics()?;
        let metrics = (first as i64)..=(last as i64);
        let days = start_day..end_day;
        self.import(kind, imported_at, full_history, |transaction| {
            if values.is_empty() {
                return Ok(());
            }
            let mut delete = transaction.prepare(
                "DELETE FROM daily_health_values WHERE day >= ?1 AND day < ?2 AND metric BETWEEN ?3 AND ?4",
            )?;
            if kind == ImportKind::Distance {
                for metric in [first, last] {
                    if values.iter().any(|value| value.metric == metric) {
                        delete.execute(params![start_day, end_day, metric as i64, metric as i64])?;
                    }
                }
            } else {
                delete.execute(params![start_day, end_day, metrics.start(), metrics.end()])?;
            }
            let mut insert = transaction.prepare("INSERT INTO daily_health_values (day, metric, value) VALUES (?1, ?2, ?3)")?;
            for value in values {
                if !days.contains(&value.day) || !metrics.contains(&(value.metric as i64)) || !value.value.is_finite() {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                insert.execute(params![value.day, value.metric as i64, value.value])?;
            }
            Ok(())
        })
    }

    /// Reconciles height or weight samples in the given UTC window. Weight values use grams, height values use meters.
    ///
    /// # Errors
    /// Returns an error if a sample is invalid or the batch cannot be committed.
    pub fn replace_measurements(
        &self,
        kind: ImportKind,
        start_ms: i64,
        end_ms: i64,
        values: &[ImportedMeasurement],
        imported_at: i64,
        full_history: bool,
    ) -> Result<(), DatabaseError> {
        let statements = MeasurementStatements::for_kind(kind)?;
        self.import(kind, imported_at, full_history, |transaction| {
            if values.is_empty() {
                return Ok(());
            }
            let window = start_ms..end_ms;
            let mut seen = HashSet::with_capacity(values.len());
            let mut upsert = transaction.prepare(statements.upsert)?;
            for measurement in values {
                if !window.contains(&measurement.measured_at_utc_ms)
                    || !measurement.value.is_finite()
                    || measurement.health_connect_id.is_empty()
                    || !seen.insert(measurement.health_connect_id.as_str())
                {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                upsert.execute(params![
                    measurement.health_connect_id,
                    measurement.measured_at_utc_ms,
                    measurement.zone_offset_seconds,
                    measurement.value,
                    start_ms,
                    end_ms
                ])?;
            }
            let mut existing = transaction.prepare(statements.existing)?;
            let mut remove = transaction.prepare(statements.remove)?;
            let ids =
                existing.query_map(params![start_ms, end_ms], |row| row.get::<_, String>(0))?;
            let missing = ids.collect::<rusqlite::Result<Vec<_>>>()?;
            for id in missing.iter().filter(|id| !seen.contains(id.as_str())) {
                remove.execute([id])?;
            }
            Ok(())
        })
    }

    /// Reads daily values in the given epoch-day range, with an exclusive end.
    ///
    /// # Errors
    /// Returns an error if the values cannot be read.
    pub fn read_daily(
        &self,
        start_day: i64,
        end_day: i64,
    ) -> Result<Vec<DailyValue>, DatabaseError> {
        let connection = self.lock_for_import()?;
        let mut query = connection.prepare(
            "SELECT day, metric, value FROM daily_health_values WHERE day >= ?1 AND day < ?2 ORDER BY day, metric",
        ).map_err(operation_failed)?;
        let rows = query
            .query_map(params![start_day, end_day], |row| {
                Ok(DailyValue {
                    day: row.get(0)?,
                    metric: DailyMetric::from_sql(row.get(1)?)?,
                    value: row.get(2)?,
                })
            })
            .map_err(operation_failed)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(operation_failed)
    }

    /// Reads imported heights in the given UTC window, with an exclusive end.
    ///
    /// # Errors
    /// Returns an error if the measurements cannot be read.
    pub fn read_heights(
        &self,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Vec<ImportedMeasurement>, DatabaseError> {
        let connection = self.lock_for_import()?;
        let mut query = connection
            .prepare(
                "SELECT health_connect_id, measured_at_utc_ms, zone_offset_seconds, meters
             FROM height_measurements WHERE measured_at_utc_ms >= ?1 AND measured_at_utc_ms < ?2
             ORDER BY measured_at_utc_ms, health_connect_id",
            )
            .map_err(operation_failed)?;
        let rows = query
            .query_map(params![start_ms, end_ms], |row| {
                Ok(ImportedMeasurement {
                    health_connect_id: row.get(0)?,
                    measured_at_utc_ms: row.get(1)?,
                    zone_offset_seconds: row.get(2)?,
                    value: row.get(3)?,
                })
            })
            .map_err(operation_failed)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(operation_failed)
    }

    /// Reads the latest successful import time for one type, or across all types.
    ///
    /// # Errors
    /// Returns an error if the import time cannot be read.
    pub fn last_import(&self, kind: Option<ImportKind>) -> Result<Option<i64>, DatabaseError> {
        self.lock_for_import()?
            .query_row(
                "SELECT MAX(imported_at_utc_ms) FROM health_imports WHERE ?1 IS NULL OR kind = ?1",
                [kind.map(|kind| kind as i64)],
                |row| row.get(0),
            )
            .map_err(operation_failed)
    }

    /// Checks whether a successful import has covered the full history for this type.
    ///
    /// # Errors
    /// Returns an error if the import state cannot be read.
    pub fn has_imported_history(&self, kind: ImportKind) -> Result<bool, DatabaseError> {
        self.lock_for_import()?
            .query_row(
                "SELECT full_history FROM health_imports WHERE kind = ?1",
                [kind as i64],
                |row| row.get(0),
            )
            .optional()
            .map(|value| value.unwrap_or(false))
            .map_err(operation_failed)
    }

    fn import(
        &self,
        kind: ImportKind,
        imported_at: i64,
        full_history: bool,
        write_values: impl FnOnce(&Connection) -> rusqlite::Result<()>,
    ) -> Result<(), DatabaseError> {
        let mut connection = self.lock_for_import()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(operation_failed)?;
        write_values(&transaction).map_err(operation_failed)?;
        transaction
            .execute(
                "INSERT INTO health_imports (kind, imported_at_utc_ms, full_history) VALUES (?1, ?2, ?3)
                 ON CONFLICT(kind) DO UPDATE SET
                 imported_at_utc_ms = MAX(imported_at_utc_ms, excluded.imported_at_utc_ms),
                 full_history = MAX(full_history, excluded.full_history)",
                params![kind as i64, imported_at, full_history],
            )
            .map_err(operation_failed)?;
        transaction.commit().map_err(operation_failed)
    }

    pub(super) fn lock_for_import(&self) -> Result<MutexGuard<'_, Connection>, DatabaseError> {
        self.connection
            .lock()
            .map_err(|_| DatabaseError::OperationFailed)
    }
}

fn operation_failed(_: rusqlite::Error) -> DatabaseError {
    DatabaseError::OperationFailed
}

struct MeasurementStatements {
    upsert: &'static str,
    existing: &'static str,
    remove: &'static str,
}

impl MeasurementStatements {
    fn for_kind(kind: ImportKind) -> Result<Self, DatabaseError> {
        match kind {
            ImportKind::Weight => Ok(Self {
                upsert: "INSERT INTO weight_measurements (health_connect_id, measured_at_utc_ms, zone_offset_seconds, grams)
                         VALUES (?1, ?2, ?3, ?4) ON CONFLICT(health_connect_id) DO UPDATE SET
                         measured_at_utc_ms = excluded.measured_at_utc_ms, zone_offset_seconds = excluded.zone_offset_seconds,
                         grams = excluded.grams WHERE measured_at_utc_ms >= ?5 AND measured_at_utc_ms < ?6",
                existing: "SELECT health_connect_id FROM weight_measurements WHERE health_connect_id IS NOT NULL
                           AND measured_at_utc_ms >= ?1 AND measured_at_utc_ms < ?2",
                remove: "DELETE FROM weight_measurements WHERE health_connect_id = ?1",
            }),
            ImportKind::Height => Ok(Self {
                upsert: "INSERT INTO height_measurements (health_connect_id, measured_at_utc_ms, zone_offset_seconds, meters)
                         VALUES (?1, ?2, ?3, ?4) ON CONFLICT(health_connect_id) DO UPDATE SET
                         measured_at_utc_ms = excluded.measured_at_utc_ms, zone_offset_seconds = excluded.zone_offset_seconds,
                         meters = excluded.meters WHERE measured_at_utc_ms >= ?5 AND measured_at_utc_ms < ?6",
                existing: "SELECT health_connect_id FROM height_measurements WHERE measured_at_utc_ms >= ?1 AND measured_at_utc_ms < ?2",
                remove: "DELETE FROM height_measurements WHERE health_connect_id = ?1",
            }),
            _ => Err(DatabaseError::OperationFailed),
        }
    }
}
