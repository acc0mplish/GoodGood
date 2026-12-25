//! The checks, grouped so that each reads its sources once.

pub(in crate::audit) mod account;
mod roles;
mod security;
mod service;
pub(in crate::audit) mod system;

use super::context::Context;
use super::{Finding, Profile};

type Check = fn(&Context) -> Vec<Finding>;

pub(super) fn of(profile: Profile) -> &'static [Check] {
    match profile {
        Profile::Server => &[
            account::server,
            service::server,
            roles::server,
            system::server,
            security::server,
        ],
        Profile::Pc => &[account::pc, service::pc, system::pc, security::pc],
    }
}
