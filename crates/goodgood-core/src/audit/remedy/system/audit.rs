//! The audit policy of one subcategory.

use std::ptr::null_mut;

use windows::Win32::Foundation::GetLastError;
use windows::Win32::Security::Authentication::Identity::{
    AUDIT_POLICY_INFORMATION, AuditFree, AuditQuerySystemPolicy, AuditSetSystemPolicy,
};
use windows::core::GUID;

use super::super::Error;
use super::ERROR_INVALID_DATA;
use crate::audit::checks::system::source::Privilege;

const SUCCESS_AND_FAILURE: u32 = 0x1 | 0x2;
/// `POLICY_AUDIT_EVENT_NONE`: clears what is there. Without it the flags are
/// added to the present ones (MS-LSAD 2.2.4.4), and zero changes nothing.
const NONE: u32 = 0x4;

fn last_error(operation: &'static str) -> Error {
    Error::new(operation, unsafe { GetLastError() }.0)
}

/// 1 for success, 2 for failure.
fn from_windows(flags: u32) -> u32 {
    flags & SUCCESS_AND_FAILURE
}

fn to_windows(value: u32) -> u32 {
    NONE | value
}

pub(super) fn read(subcategory: u128) -> Result<u32, Error> {
    let _privilege = Privilege::security();
    let subcategories = [GUID::from_u128(subcategory)];
    let mut policy: *mut AUDIT_POLICY_INFORMATION = null_mut();
    if !unsafe { AuditQuerySystemPolicy(&subcategories, &mut policy) } {
        return Err(last_error("audit.read"));
    }
    if policy.is_null() {
        return Err(Error::new("audit.read", ERROR_INVALID_DATA));
    }
    let flags = unsafe { (*policy).AuditingInformation };
    unsafe { AuditFree(policy.cast()) };
    Ok(from_windows(flags))
}

pub(super) fn write(subcategory: u128, value: u32) -> Result<(), Error> {
    set(subcategory, to_windows(value))?;
    // The SDK header says instead that the other flags are ignored next to
    // NONE. Should that hold, nothing is audited now and adding is enough.
    if value != 0 && read(subcategory)? != value {
        set(subcategory, value)?;
    }
    Ok(())
}

fn set(subcategory: u128, flags: u32) -> Result<(), Error> {
    let _privilege = Privilege::security();
    let policy = [AUDIT_POLICY_INFORMATION {
        AuditSubCategoryGuid: GUID::from_u128(subcategory),
        AuditingInformation: flags,
        ..Default::default()
    }];
    if unsafe { AuditSetSystemPolicy(&policy) } {
        Ok(())
    } else {
        Err(last_error("audit.write"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_replaces_the_present_flags() {
        assert_eq!(to_windows(0), NONE);
        assert_eq!(from_windows(NONE), 0);
        assert_eq!(from_windows(0), 0);
        for value in 1..=3 {
            assert_eq!(to_windows(value), NONE | value);
            assert_eq!(from_windows(value), value);
            assert_eq!(from_windows(to_windows(value)), value);
        }
    }
}
