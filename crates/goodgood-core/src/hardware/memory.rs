//! Installed memory modules, from the shared SMBIOS parser (type 17, Memory Device).

use serde::Serialize;
use windows::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;

use crate::smbios;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryInfo {
    /// Physically installed RAM in bytes (includes hardware-reserved memory).
    pub installed: u64,
    /// Configured speed in MT/s.
    pub speed: Option<u32>,
    pub slots_used: u32,
    pub slots_total: u32,
    /// e.g. `DIMM`, `SODIMM`; `onboard` for memory soldered to the board.
    pub form_factor: Option<String>,
    /// e.g. `DDR5`.
    pub kind: Option<String>,
}

pub fn memory_info() -> MemoryInfo {
    let mut kb = 0u64;
    let installed = if unsafe { GetPhysicallyInstalledSystemMemory(&mut kb) }.is_ok() {
        kb * 1024
    } else {
        0
    };
    from_smbios(&smbios::read(), installed)
}

fn from_smbios(smbios: &smbios::Smbios, installed: u64) -> MemoryInfo {
    let mut info = MemoryInfo {
        installed,
        slots_total: smbios.memory_slots,
        slots_used: smbios.memory_modules.len() as u32,
        ..MemoryInfo::default()
    };
    for module in &smbios.memory_modules {
        let speed = module.running_mts();
        if speed > 0 {
            info.speed = Some(info.speed.map_or(speed, |current| current.min(speed)));
        }
        if info.form_factor.is_none() {
            info.form_factor = module.form_factor.clone();
        }
        if info.kind.is_none() {
            info.kind = module.kind.clone();
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    fn structure(ty: u8, len: usize, set: &[(usize, &[u8])], strings: &[u8]) -> Vec<u8> {
        let mut formatted = vec![0u8; len];
        formatted[0] = ty;
        formatted[1] = len as u8;
        for (offset, bytes) in set {
            formatted[*offset..*offset + bytes.len()].copy_from_slice(bytes);
        }
        formatted.extend_from_slice(strings);
        formatted
    }

    #[test]
    fn summary_uses_corrected_speed_and_preserves_slot_counts() {
        let mut table = structure(
            17,
            0x28,
            &[(0x0C, &0u16.to_le_bytes()), (0x10, &[1])],
            b"DIMM_A2\0\0",
        );
        table.extend(structure(
            17,
            0x28,
            &[
                (0x0C, &16384u16.to_le_bytes()),
                (0x0E, &[0x09]),
                (0x10, &[2]),
                (0x12, &[0x1A]),
                (0x15, &(2133u16).to_le_bytes()),
                (0x20, &(1067u16).to_le_bytes()),
            ],
            b"DIMM_A1\0\0",
        ));
        table.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        let info = from_smbios(&smbios::parse(&table), 64 * 1024 * 1024 * 1024);
        assert_eq!(info.installed, 64 * 1024 * 1024 * 1024);
        assert_eq!((info.slots_used, info.slots_total), (1, 2));
        assert_eq!(info.speed, Some(2133));
        assert_eq!(info.kind.as_deref(), Some("DDR4"));
        assert_eq!(info.form_factor.as_deref(), Some("DIMM"));
    }

    #[test]
    fn summary_takes_the_lowest_running_speed() {
        let mut table = Vec::new();
        for (slot, rated, configured) in [(1u8, 3200u16, 3200u16), (2, 4800, 4200)] {
            table.extend(structure(
                17,
                0x28,
                &[
                    (0x0C, &8192u16.to_le_bytes()),
                    (0x10, &[slot]),
                    (0x12, &[0x22]),
                    (0x15, &rated.to_le_bytes()),
                    (0x20, &configured.to_le_bytes()),
                ],
                b"DIMM_A1\0\0",
            ));
        }
        table.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        let info = from_smbios(&smbios::parse(&table), 0);
        assert_eq!(info.speed, Some(3200));
        assert_eq!(info.kind.as_deref(), Some("DDR5"));
    }

    #[test]
    fn empty_smbios_leaves_fields_absent() {
        let info = from_smbios(&smbios::Smbios::default(), 0);
        assert_eq!(info.installed, 0);
        assert_eq!(info.speed, None);
        assert_eq!((info.slots_used, info.slots_total), (0, 0));
        assert_eq!(info.form_factor, None);
        assert_eq!(info.kind, None);
    }
}
