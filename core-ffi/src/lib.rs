use core_security::DatabaseKey;
use std::fmt;

mod database;

uniffi::setup_scaffolding!();

/// Returns the version of the core library.
#[must_use]
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum DatabaseKeyError {
    RandomnessUnavailable,
}

impl fmt::Display for DatabaseKeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RandomnessUnavailable => formatter.write_str("System randomness is unavailable"),
        }
    }
}

impl std::error::Error for DatabaseKeyError {}

/// Generates a new database key. The caller owns the returned bytes and must clear them after use.
///
/// # Errors
///
/// Returns [`DatabaseKeyError::RandomnessUnavailable`] if the operating system cannot provide
/// random bytes.
#[uniffi::export]
pub fn generate_database_key() -> Result<Vec<u8>, DatabaseKeyError> {
    DatabaseKey::generate()
        .map(|key| key.as_bytes().to_vec())
        .map_err(|_| DatabaseKeyError::RandomnessUnavailable)
}

#[cfg(test)]
mod tests {
    use super::{DatabaseKeyError, core_version, generate_database_key};

    #[test]
    fn returns_the_package_version() {
        assert_eq!(core_version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn exports_a_32_byte_database_key() -> Result<(), DatabaseKeyError> {
        let mut key = generate_database_key()?;
        let length = key.len();
        key.fill(0);
        assert_eq!(length, 32);
        Ok(())
    }
}
