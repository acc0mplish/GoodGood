//! Proof that this process may change settings.

use super::Error;

/// Held by what writes to Windows. Only an elevated process gets one, and a
/// test never does: the tests must not change the machine they run on.
#[derive(Debug)]
pub struct Authority(());

impl Authority {
    pub fn acquire() -> Result<Self, Error> {
        const ERROR_ELEVATION_REQUIRED: u32 = 740;
        if cfg!(test) || !crate::privilege::is_elevated() {
            return Err(Error::new("elevation", ERROR_ELEVATION_REQUIRED));
        }
        Ok(Self(()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_test_never_gets_to_change_settings() {
        assert!(super::Authority::acquire().is_err());
    }
}
