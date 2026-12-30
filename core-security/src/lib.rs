use zeroize::Zeroizing;

const DATABASE_KEY_LENGTH: usize = 32;

/// A database key whose backing allocation is cleared on drop.
pub struct DatabaseKey(Box<Zeroizing<[u8; DATABASE_KEY_LENGTH]>>);

impl DatabaseKey {
    /// Generates a database key using the operating system's random source.
    ///
    /// # Errors
    ///
    /// Returns an error when the operating system cannot provide random bytes.
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = Box::new(Zeroizing::new([0; DATABASE_KEY_LENGTH]));
        getrandom::fill(&mut bytes[..])?;
        Ok(Self(bytes))
    }

    /// Borrows the key bytes for the lifetime of this key.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; DATABASE_KEY_LENGTH] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::DatabaseKey;

    #[test]
    fn generates_a_32_byte_key() -> Result<(), getrandom::Error> {
        let key = DatabaseKey::generate()?;
        assert_eq!(key.as_bytes().len(), 32);
        Ok(())
    }

    #[test]
    fn generates_different_keys() -> Result<(), getrandom::Error> {
        let first = DatabaseKey::generate()?;
        let second = DatabaseKey::generate()?;
        assert!(first.as_bytes() != second.as_bytes(), "keys must differ");
        Ok(())
    }
}
