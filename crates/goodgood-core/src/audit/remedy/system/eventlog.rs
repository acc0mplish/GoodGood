//! The largest size of an event log.

use windows::Win32::System::EventLog::{
    EVT_VARIANT, EVT_VARIANT_0, EvtChannelLoggingConfigMaxSize, EvtOpenChannelConfig,
    EvtSaveChannelConfig, EvtSetChannelConfigProperty, EvtVarTypeUInt64,
};
use windows::core::PCWSTR;

use super::super::Error;
use super::{ERROR_INVALID_DATA, win32};
use crate::audit::checks::system::source::{Channel, property};
use crate::audit::registry::{self, Read};
use crate::util::wide;

const LOG_POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\EventLog";
const ERROR_ARITHMETIC_OVERFLOW: u32 = 534;
const ERROR_ACCESS_DISABLED_BY_POLICY: u32 = 1260;

fn open(name: &str) -> Result<Channel, Error> {
    let path = wide(name);
    unsafe { EvtOpenChannelConfig(None, PCWSTR(path.as_ptr()), 0) }
        .map(Channel)
        .map_err(|error| Error::new("log.open", win32(&error)))
}

/// A size a policy sets wins over the channel's, so writing the channel would
/// change nothing that counts.
fn unless_policy(policy: Read<u32>) -> Result<(), Error> {
    match policy {
        Read::Missing => Ok(()),
        Read::Value(_) => Err(Error::new("log.policy", ERROR_ACCESS_DISABLED_BY_POLICY)),
        Read::Failed(code) => Err(Error::new("log.policy", code)),
    }
}

/// A larger size does not fit a setting, and is left alone.
fn number(bytes: u64) -> Result<u32, Error> {
    u32::try_from(bytes).map_err(|_| Error::new("log.read", ERROR_ARITHMETIC_OVERFLOW))
}

pub(super) fn read(name: &str) -> Result<u32, Error> {
    unless_policy(registry::number(
        &format!(r"{LOG_POLICY}\{name}"),
        "MaxSize",
    ))?;
    let value = property(&open(name)?, EvtChannelLoggingConfigMaxSize)
        .map_err(|code| Error::new("log.read", code))?;
    if value.Type != EvtVarTypeUInt64.0 as u32 {
        return Err(Error::new("log.read", ERROR_INVALID_DATA));
    }
    number(unsafe { value.Anonymous.UInt64Val })
}

pub(super) fn write(name: &str, bytes: u32) -> Result<(), Error> {
    let failed = |error| Error::new("log.write", win32(&error));
    let channel = open(name)?;
    let value = EVT_VARIANT {
        Anonymous: EVT_VARIANT_0 {
            UInt64Val: bytes.into(),
        },
        Count: 0,
        Type: EvtVarTypeUInt64.0 as u32,
    };
    unsafe { EvtSetChannelConfigProperty(channel.0, EvtChannelLoggingConfigMaxSize, 0, &value) }
        .map_err(failed)?;
    unsafe { EvtSaveChannelConfig(channel.0, 0) }.map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_a_policy_sizes_or_too_large_to_hold_is_left_alone() {
        assert!(unless_policy(Read::Missing).is_ok());
        assert!(unless_policy(Read::Value(20_480)).is_err());
        assert!(unless_policy(Read::Failed(5)).is_err());
        assert_eq!(number(10_485_760), Ok(10_485_760));
        assert!(number(1 << 32).is_err());
    }
}
