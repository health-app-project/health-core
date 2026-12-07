uniffi::setup_scaffolding!();

/// Returns the version of the core library.
#[must_use]
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

#[cfg(test)]
mod tests {
    use super::core_version;

    #[test]
    fn returns_the_package_version() {
        assert_eq!(core_version(), env!("CARGO_PKG_VERSION"));
    }
}
