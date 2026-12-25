//! The local account policy and the built-in guest account.

use std::ptr::null_mut;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::NetworkManagement::NetManagement::{
    NetApiBufferFree, NetUserGetInfo, NetUserModalsGet, NetUserModalsSet, NetUserSetInfo,
    USER_ACCOUNT_FLAGS, USER_INFO_20, USER_INFO_1008, USER_MODALS_INFO_0, USER_MODALS_INFO_3,
};
use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows::Win32::Security::{LookupAccountSidW, PSID, SID_NAME_USE};
use windows::core::{PCWSTR, PWSTR};

use super::super::Error;
use super::super::targets::AccountField;
use super::{ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER};
use crate::audit::checks::account::source;
use crate::util::wide;

const GUEST_RID: u32 = 501;
const ACCOUNT_DISABLED: u32 = 0x0002;

struct NetBuffer(*mut u8);

impl Drop for NetBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                NetApiBufferFree(Some(self.0.cast()));
            }
        }
    }
}

fn succeeded(operation: &'static str, code: u32) -> Result<(), Error> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::new(operation, code))
    }
}

fn modals<T: Copy>(level: u32) -> Result<T, Error> {
    let mut buffer = NetBuffer(null_mut());
    let code = unsafe { NetUserModalsGet(PCWSTR::null(), level, &mut buffer.0) };
    succeeded("account.read", code)?;
    if buffer.0.is_null() {
        return Err(Error::new("account.read", ERROR_INVALID_DATA));
    }
    Ok(unsafe { *buffer.0.cast::<T>() })
}

fn set_modals<T>(level: u32, value: &T) -> Result<(), Error> {
    let code = unsafe { NetUserModalsSet(PCWSTR::null(), level, (value as *const T).cast(), None) };
    succeeded("account.write", code)
}

pub(super) fn read(field: AccountField) -> Result<u32, Error> {
    use AccountField::*;
    Ok(match field {
        MinLength => modals::<USER_MODALS_INFO_0>(0)?.usrmod0_min_passwd_len,
        MaxAge => modals::<USER_MODALS_INFO_0>(0)?.usrmod0_max_passwd_age,
        MinAge => modals::<USER_MODALS_INFO_0>(0)?.usrmod0_min_passwd_age,
        History => modals::<USER_MODALS_INFO_0>(0)?.usrmod0_password_hist_len,
        LockoutThreshold => modals::<USER_MODALS_INFO_3>(3)?.usrmod3_lockout_threshold,
        LockoutDuration => modals::<USER_MODALS_INFO_3>(3)?.usrmod3_lockout_duration,
        LockoutWindow => modals::<USER_MODALS_INFO_3>(3)?.usrmod3_lockout_observation_window,
    })
}

fn password_field(field: AccountField) -> bool {
    use AccountField::*;
    matches!(field, MinLength | MaxAge | MinAge | History)
}

/// The present level 0 values with the changed ones in place.
fn passwords(mut now: USER_MODALS_INFO_0, changes: &[(AccountField, u32)]) -> USER_MODALS_INFO_0 {
    for &(field, value) in changes {
        match field {
            AccountField::MinLength => now.usrmod0_min_passwd_len = value,
            AccountField::MaxAge => now.usrmod0_max_passwd_age = value,
            AccountField::MinAge => now.usrmod0_min_passwd_age = value,
            AccountField::History => now.usrmod0_password_hist_len = value,
            _ => {}
        }
    }
    now
}

/// The same for level 3.
fn lockout(mut now: USER_MODALS_INFO_3, changes: &[(AccountField, u32)]) -> USER_MODALS_INFO_3 {
    for &(field, value) in changes {
        match field {
            AccountField::LockoutThreshold => now.usrmod3_lockout_threshold = value,
            AccountField::LockoutDuration => now.usrmod3_lockout_duration = value,
            AccountField::LockoutWindow => now.usrmod3_lockout_observation_window = value,
            _ => {}
        }
    }
    now
}

/// One call per level: Windows refuses a lockout window longer than the
/// duration, so the two cannot be set one after the other.
pub(super) fn write(changes: &[(AccountField, u32)]) -> Result<(), Error> {
    if changes.iter().any(|&(field, _)| password_field(field)) {
        set_modals(0, &passwords(modals(0)?, changes))?;
    }
    if changes.iter().any(|&(field, _)| !password_field(field)) {
        set_modals(3, &lockout(modals(3)?, changes))?;
    }
    Ok(())
}

/// The name and flags of the account with RID 501, whatever it is called.
fn guest() -> Result<(Vec<u16>, u32), Error> {
    const OPERATION: &str = "guest.read";
    let failed = |code| Error::new(OPERATION, code);
    let domain = source::account_domain().map_err(failed)?;
    let sid_text = wide(&format!("{domain}-{GUEST_RID}"));
    let mut sid = PSID::default();
    unsafe { ConvertStringSidToSidW(PCWSTR(sid_text.as_ptr()), &mut sid) }
        .map_err(|error| failed(super::win32(&error)))?;

    let mut name = [0u16; 257];
    let mut domain_name = [0u16; 257];
    let (mut name_length, mut domain_length) = (name.len() as u32, domain_name.len() as u32);
    let mut usage = SID_NAME_USE::default();
    let found = unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_length,
            Some(PWSTR(domain_name.as_mut_ptr())),
            &mut domain_length,
            &mut usage,
        )
    };
    unsafe {
        LocalFree(Some(HLOCAL(sid.0)));
    }
    found.map_err(|error| failed(super::win32(&error)))?;
    let name = name[..=(name_length as usize).min(name.len() - 1)].to_vec();

    let mut buffer = NetBuffer(null_mut());
    let code = unsafe { NetUserGetInfo(PCWSTR::null(), PCWSTR(name.as_ptr()), 20, &mut buffer.0) };
    succeeded(OPERATION, code)?;
    if buffer.0.is_null() {
        return Err(failed(ERROR_INVALID_DATA));
    }
    let info = unsafe { &*buffer.0.cast::<USER_INFO_20>() };
    if info.usri20_user_id != GUEST_RID {
        return Err(failed(ERROR_INVALID_DATA));
    }
    Ok((name, info.usri20_flags.0))
}

pub(super) fn guest_enabled() -> Result<bool, Error> {
    guest().map(|(_, flags)| flags & ACCOUNT_DISABLED == 0)
}

/// The flags with only the disabled bit changed.
fn with_enabled(flags: u32, enabled: bool) -> u32 {
    if enabled {
        flags & !ACCOUNT_DISABLED
    } else {
        flags | ACCOUNT_DISABLED
    }
}

pub(super) fn set_guest_enabled(enabled: bool) -> Result<(), Error> {
    let (name, flags) = guest()?;
    // A name that fills the buffer is not terminated.
    if name.last() != Some(&0) {
        return Err(Error::new("guest.write", ERROR_INVALID_PARAMETER));
    }
    let info = USER_INFO_1008 {
        usri1008_flags: USER_ACCOUNT_FLAGS(with_enabled(flags, enabled)),
    };
    let code = unsafe {
        NetUserSetInfo(
            PCWSTR::null(),
            PCWSTR(name.as_ptr()),
            1008,
            (&info as *const USER_INFO_1008).cast(),
            None,
        )
    };
    succeeded("guest.write", code)
}

#[cfg(test)]
mod tests {
    use super::AccountField::*;
    use super::*;

    const FOREVER: u32 = u32::MAX;

    #[test]
    fn only_the_changed_values_of_a_level_differ() {
        let now = USER_MODALS_INFO_0 {
            usrmod0_min_passwd_len: 0,
            usrmod0_max_passwd_age: FOREVER,
            usrmod0_min_passwd_age: 0,
            usrmod0_force_logoff: FOREVER,
            usrmod0_password_hist_len: 3,
        };
        let new = passwords(now, &[(MinLength, 8), (MinAge, 86_400), (LockoutWindow, 1)]);
        assert_eq!(new.usrmod0_min_passwd_len, 8);
        assert_eq!(new.usrmod0_min_passwd_age, 86_400);
        assert_eq!(new.usrmod0_max_passwd_age, FOREVER);
        assert_eq!(new.usrmod0_force_logoff, FOREVER);
        assert_eq!(new.usrmod0_password_hist_len, 3);

        let now = USER_MODALS_INFO_3 {
            usrmod3_lockout_duration: 600,
            usrmod3_lockout_observation_window: 600,
            usrmod3_lockout_threshold: 0,
        };
        let new = lockout(
            now,
            &[
                (LockoutThreshold, 5),
                (LockoutDuration, FOREVER),
                (MinLength, 8),
            ],
        );
        assert_eq!(new.usrmod3_lockout_threshold, 5);
        assert_eq!(new.usrmod3_lockout_duration, FOREVER);
        assert_eq!(new.usrmod3_lockout_observation_window, 600);
    }

    #[test]
    fn enabling_keeps_every_other_flag() {
        let flags = 0x1_0221;
        assert_eq!(with_enabled(flags, true), flags);
        assert_eq!(with_enabled(flags, false), flags | ACCOUNT_DISABLED);
        assert_eq!(with_enabled(flags | ACCOUNT_DISABLED, true), flags);
        assert_eq!(with_enabled(flags | ACCOUNT_DISABLED, false), flags | 2);
    }

    #[test]
    fn the_guest_account_and_the_policy_are_read_without_rights() {
        assert!(guest_enabled().is_ok());
        assert!(read(MinLength).is_ok());
        assert!(read(LockoutThreshold).is_ok());
    }
}
