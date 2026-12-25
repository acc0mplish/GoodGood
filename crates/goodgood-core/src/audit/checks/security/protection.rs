//! Antivirus and firewall: W-45, W-64 and PC-13 to PC-15.

use windows::Win32::System::SecurityCenter::{
    WSC_SECURITY_PROVIDER_ANTIVIRUS, WSC_SECURITY_PROVIDER_FIREWALL,
};

use super::super::super::context::{Context, ServiceState};
use super::super::super::registry::{self, Read};
use super::super::super::{Fact, FactValue, Finding, Status};
use super::native::{self, Product, ProductState};
use super::{flag, verdict};

fn names<'a>(key: &'static str, products: impl Iterator<Item = &'a Product>) -> Fact {
    Fact::new(
        key,
        FactValue::List(products.map(|product| product.name.clone()).collect()),
    )
}

pub(super) fn antivirus_installed(context: &Context) -> Finding {
    judge_installed(
        native::products(WSC_SECURITY_PROVIDER_ANTIVIRUS),
        context.service("WinDefend"),
    )
}

/// Not finding one proves little: Windows Server keeps no list of products.
fn judge_installed(products: Result<Vec<Product>, u32>, defender: ServiceState) -> Finding {
    let running = match defender {
        ServiceState::Running => Some(true),
        ServiceState::Unreadable => None,
        _ => Some(false),
    };
    let listed = products.as_deref().unwrap_or_default();
    let finding = if running == Some(true) || !listed.is_empty() {
        Finding::new("W-45", Status::Good)
    } else if running.is_none() {
        Finding::new("W-45", Status::Unreadable)
    } else {
        Finding::new("W-45", Status::Manual).because("noAntivirusFound")
    };
    let finding = flag(finding, "defenderRunning", running);
    match products {
        Ok(products) => finding.fact(names("antivirusProducts", products.iter())),
        Err(_) => finding,
    }
}

pub(super) fn antivirus_state() -> [Finding; 2] {
    let products = native::products(WSC_SECURITY_PROVIDER_ANTIVIRUS);
    [judge_updated(&products), judge_realtime(&products)]
}

/// PC-13: installed and up to date. The products that are on are the ones that
/// protect; with none on, every registered one is looked at.
fn judge_updated(products: &Result<Vec<Product>, u32>) -> Finding {
    let products = match products {
        Ok(products) if products.is_empty() => {
            return Finding::new("PC-13", Status::Manual).because("noAntivirusFound");
        }
        Ok(products) => products,
        Err(_) => return Finding::new("PC-13", Status::Unreadable),
    };
    let active = |product: &&Product| product.state == ProductState::On;
    let any_active = products.iter().any(|product| active(&product));
    let considered: Vec<&Product> = products
        .iter()
        .filter(|product| !any_active || active(product))
        .collect();
    let current = |product: &&&Product| {
        product.up_to_date == Some(true) && product.state != ProductState::Expired
    };
    let finding = if considered.iter().any(|product| current(&product)) {
        Finding::new("PC-13", Status::Good)
    } else if considered
        .iter()
        .all(|product| product.up_to_date == Some(false) || product.state == ProductState::Expired)
    {
        Finding::new("PC-13", Status::Vulnerable)
    } else {
        Finding::new("PC-13", Status::Manual).because("updateStatusUnknown")
    };
    finding
        .fact(names("antivirusProducts", products.iter()))
        .fact(names(
            "outdatedAntivirusProducts",
            products
                .iter()
                .filter(|product| product.up_to_date == Some(false)),
        ))
}

/// PC-14: some product is watching in real time.
fn judge_realtime(products: &Result<Vec<Product>, u32>) -> Finding {
    let products = match products {
        Ok(products) if products.is_empty() => {
            return Finding::new("PC-14", Status::Manual).because("noAntivirusFound");
        }
        Ok(products) => products,
        Err(_) => return Finding::new("PC-14", Status::Unreadable),
    };
    let on = |product: &&Product| product.state == ProductState::On;
    let finding = if products.iter().any(|product| on(&product)) {
        Finding::new("PC-14", Status::Good)
    } else if products
        .iter()
        .any(|product| product.state == ProductState::Unknown)
    {
        Finding::new("PC-14", Status::Unreadable)
    } else {
        Finding::new("PC-14", Status::Vulnerable)
    };
    finding
        .fact(names("antivirusProducts", products.iter()))
        .fact(names("activeAntivirusProducts", products.iter().filter(on)))
}

const FIREWALL_POLICY: &str = r"SOFTWARE\Policies\Microsoft\WindowsFirewall";

/// The group policy value of the private or public profile. MS-GPFAS: the
/// legacy StandardProfile counts only when the policy has neither of their keys.
fn profile_policy(
    profile: &str,
    keys: Read<Vec<String>>,
    value: impl Fn(&str) -> Read<u32>,
) -> Read<u32> {
    let keys = match keys {
        Read::Value(keys) => keys,
        Read::Missing => Vec::new(),
        Read::Failed(code) => return Read::Failed(code),
    };
    let own = keys.iter().any(|key| {
        key.eq_ignore_ascii_case("PrivateProfile") || key.eq_ignore_ascii_case("PublicProfile")
    });
    value(if own { profile } else { "StandardProfile" })
}

fn policy_value(profile: &str) -> Read<u32> {
    registry::number(&format!(r"{FIREWALL_POLICY}\{profile}"), "EnableFirewall")
}

/// Group policy overrides what the firewall's local store says.
fn enforced(policy: Read<u32>, local: Option<bool>) -> Option<bool> {
    match policy {
        Read::Value(value) => Some(value != 0),
        Read::Missing => local,
        Read::Failed(_) => None,
    }
}

pub(super) fn firewall(context: &Context, id: &'static str) -> Finding {
    let [domain, private, public] = native::firewall_profiles();
    let legacy_aware =
        |profile| profile_policy(profile, registry::subkeys(FIREWALL_POLICY), policy_value);
    let profiles = [
        enforced(policy_value("DomainProfile"), domain),
        enforced(legacy_aware("PrivateProfile"), private),
        enforced(legacy_aware("PublicProfile"), public),
    ];
    // Only PC-15 accepts another firewall in place of Windows'.
    let others = (id == "PC-15").then(|| native::products(WSC_SECURITY_PROVIDER_FIREWALL));
    judge_firewall(id, profiles, context.service("mpssvc"), others)
}

fn judge_firewall(
    id: &'static str,
    profiles: [Option<bool>; 3],
    service: ServiceState,
    others: Option<Result<Vec<Product>, u32>>,
) -> Finding {
    // Enabled profiles enforce nothing while the service is stopped.
    let running = match service {
        ServiceState::Running => Some(true),
        ServiceState::Unreadable => None,
        _ => Some(false),
    };
    let mut finding = verdict(id, &[profiles[0], profiles[1], profiles[2], running]);
    let mut registered = None;
    if finding.status != Status::Good {
        match &others {
            Some(Ok(products)) => {
                // The list also holds Windows Firewall, under a localized name,
                // so an active entry does not show that another one protects.
                if products.iter().any(|product| {
                    matches!(product.state, ProductState::On | ProductState::Unknown)
                }) {
                    finding = Finding::new(id, Status::Manual).because("firewallSourceUnconfirmed");
                    finding.partial = profiles.contains(&None) || running.is_none();
                }
                registered = Some(names("registeredFirewalls", products.iter()));
            }
            // It may be protected by something that could not be listed.
            Some(Err(_)) => finding = Finding::new(id, Status::Unreadable).partial(),
            None => {}
        }
    }
    let finding = flag(finding, "firewallDomain", profiles[0]);
    let finding = flag(finding, "firewallPrivate", profiles[1]);
    let finding = flag(finding, "firewallPublic", profiles[2]);
    let finding = flag(finding, "firewallServiceRunning", running);
    match registered {
        Some(fact) => finding.fact(fact),
        None => finding,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn product(state: ProductState, up_to_date: Option<bool>) -> Product {
        Product {
            name: "av".into(),
            state,
            up_to_date,
        }
    }

    #[test]
    fn w45_is_good_when_found_and_manual_when_not() {
        let status = |products, defender| judge_installed(products, defender).status;
        let one = vec![product(ProductState::Off, None)];
        assert_eq!(status(Err(1), ServiceState::Running), Status::Good);
        assert_eq!(status(Ok(one), ServiceState::Absent), Status::Good);
        assert_eq!(status(Ok(Vec::new()), ServiceState::Absent), Status::Manual);
        assert_eq!(status(Err(1), ServiceState::Absent), Status::Manual);
        assert_eq!(status(Err(1), ServiceState::Unreadable), Status::Unreadable);
    }

    #[test]
    fn pc13_and_pc14_follow_the_active_products() {
        use ProductState::{Expired, Off, On, Snoozed};
        let judge = |products: Vec<Product>| {
            let products = Ok(products);
            (
                judge_updated(&products).status,
                judge_realtime(&products).status,
            )
        };
        assert_eq!(
            judge(vec![product(On, Some(true))]),
            (Status::Good, Status::Good)
        );
        assert_eq!(
            judge(vec![product(Off, Some(true)), product(On, Some(false))]),
            (Status::Vulnerable, Status::Good)
        );
        assert_eq!(
            judge(vec![product(Snoozed, Some(true))]),
            (Status::Good, Status::Vulnerable)
        );
        assert_eq!(
            judge(vec![product(Expired, Some(true))]),
            (Status::Vulnerable, Status::Vulnerable)
        );
        assert_eq!(
            judge(vec![product(On, None)]),
            (Status::Manual, Status::Good)
        );
        assert_eq!(judge(Vec::new()), (Status::Manual, Status::Manual));
        assert_eq!(judge_updated(&Err(1)).status, Status::Unreadable);
        assert_eq!(judge_realtime(&Err(1)).status, Status::Unreadable);
    }

    #[test]
    fn a_firewall_needs_every_profile_and_the_service() {
        let on = [Some(true); 3];
        let off = [Some(true), Some(false), Some(true)];
        let status =
            |profiles, service, others| judge_firewall("PC-15", profiles, service, others).status;
        let running = ServiceState::Running;
        let stopped = ServiceState::Stopped { disabled: true };
        let other = || Some(Ok(vec![product(ProductState::On, None)]));
        assert_eq!(status(on, running, Some(Ok(Vec::new()))), Status::Good);
        assert_eq!(
            status(off, running, Some(Ok(Vec::new()))),
            Status::Vulnerable
        );
        assert_eq!(status(on, stopped, None), Status::Vulnerable);
        assert_eq!(status(off, running, other()), Status::Manual);
        assert_eq!(status(off, running, Some(Err(1))), Status::Unreadable);
        assert_eq!(
            status([Some(true), None, Some(true)], running, None),
            Status::Unreadable
        );
        assert_eq!(
            judge_firewall("W-64", off, running, None).status,
            Status::Vulnerable
        );
    }

    #[test]
    fn an_active_entry_in_the_security_center_never_makes_pc15_good() {
        // What the list holds on a machine with no other firewall installed.
        let built_in = || Some(Ok(vec![product(ProductState::On, Some(true))]));
        let judge = |profiles: [Option<bool>; 3]| {
            let finding = judge_firewall("PC-15", profiles, ServiceState::Running, built_in());
            (finding.status, finding.partial, finding.reason)
        };
        let reason = Some("firewallSourceUnconfirmed");
        assert_eq!(
            judge([Some(true), Some(false), Some(true)]),
            (Status::Manual, false, reason)
        );
        assert_eq!(
            judge([Some(true), None, Some(true)]),
            (Status::Manual, true, reason)
        );
        assert_eq!(judge([None; 3]), (Status::Manual, true, reason));
        assert_eq!(judge([Some(true); 3]), (Status::Good, false, None));
    }

    #[test]
    fn standard_profile_counts_only_without_both_new_profile_keys() {
        let read = |keys: Read<Vec<String>>| {
            profile_policy("PublicProfile", keys, |profile| match profile {
                "StandardProfile" => Read::Value(1),
                _ => Read::Missing,
            })
        };
        let keys = |names: &[&str]| Read::Value(names.iter().map(|&n| n.to_owned()).collect());
        // Either new key retires StandardProfile, even one without the value.
        assert_eq!(
            read(keys(&["PublicProfile", "StandardProfile"])),
            Read::Missing
        );
        assert_eq!(
            read(keys(&["privateprofile", "StandardProfile"])),
            Read::Missing
        );
        assert_eq!(
            read(keys(&["DomainProfile", "StandardProfile"])),
            Read::Value(1)
        );
        assert_eq!(read(Read::Failed(5)), Read::Failed(5));
    }

    #[test]
    fn group_policy_overrides_the_local_firewall_setting() {
        assert_eq!(enforced(Read::Value(0), Some(true)), Some(false));
        assert_eq!(enforced(Read::Value(1), Some(false)), Some(true));
        assert_eq!(enforced(Read::Missing, Some(false)), Some(false));
        assert_eq!(enforced(Read::Failed(5), Some(true)), None);
    }
}
