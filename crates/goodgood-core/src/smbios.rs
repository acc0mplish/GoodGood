// Copyright (C) 2026 Plugged contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Upstream: Plugged (https://github.com/TriptoAfsin/plugged), commit ff614fd,
// `smbios.rs` and the memory speed rules of `notes.rs`. Modified for GoodGood on 2026-12-28: the parser is a pure
// function over raw bytes, reads no serial numbers, asset tags or system UUID,
// extracts the fields GoodGood shows, and combines SMBIOS identity with CPUID
// hypervisor information for virtual machine detection.

//! SMBIOS tables (DMTF DSP0134): firmware, system, baseboard, processor,
//! caches, memory arrays, memory modules and system slots. The only Windows
//! call is `GetSystemFirmwareTable` in [`read`]; [`parse`] and [`parse_raw`]
//! operate on bytes.

use std::collections::HashMap;

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Smbios {
    pub bios: Bios,
    pub system: System,
    pub board: Board,
    pub processor: Processor,
    pub caches: Vec<Cache>,
    pub memory_arrays: Vec<MemoryArray>,
    /// Populated modules only; empty slots are counted in `memory_slots`.
    pub memory_modules: Vec<MemoryModule>,
    /// Number of type 17 structures, including empty slots.
    pub memory_slots: u32,
    pub slots: Vec<Slot>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bios {
    pub manufacturer: String,
    pub version: String,
    /// ISO date when the firmware date can be parsed.
    pub release_date: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct System {
    pub manufacturer: String,
    pub product: String,
    pub version: String,
    pub family: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    pub manufacturer: String,
    pub product: String,
    pub version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Processor {
    pub socket: String,
    pub manufacturer: String,
    pub name: String,
    pub cores: u32,
    pub threads: u32,
    pub base_mhz: u32,
    pub max_mhz: u32,
    pub l1_kb: u32,
    pub l2_kb: u32,
    pub l3_kb: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cache {
    pub handle: u16,
    pub designation: String,
    pub level: u8,
    pub size_kb: u32,
    pub maximum_kb: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryArray {
    pub location: u8,
    pub usage: u8,
    pub error_correction: u8,
    pub slot_count: u16,
    pub maximum_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryModule {
    pub slot: String,
    pub bank: String,
    pub size_mb: u64,
    pub kind: Option<String>,
    /// The rated speed the firmware reports, in MT/s (JEDEC).
    pub rated_mts: u32,
    /// The running speed in MT/s, with the clock report correction applied.
    pub configured_mts: u32,
    pub manufacturer: String,
    pub part_number: String,
    pub form_factor: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    pub designation: String,
    pub slot_type: u8,
    pub width: u8,
    pub length: u8,
    pub in_use: bool,
    pub segment: Option<u16>,
    pub bus: Option<u8>,
    pub device: Option<u8>,
    pub function: Option<u8>,
}

/// A note about a memory module's speed. Memory running below its SMBIOS
/// rating is informational, never a slow-link problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MemorySpeedNote {
    /// Both the running and rated speeds are the generation's base speed.
    BaseSpeed,
    /// Running below the SMBIOS rating; a slot or CPU limit may explain it.
    BelowRated,
}

impl MemorySpeedNote {
    pub fn key(self) -> &'static str {
        match self {
            Self::BaseSpeed => "devices.memory.note.baseSpeed",
            Self::BelowRated => "devices.memory.note.belowRated",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VmKind {
    HyperV,
    VMware,
    VirtualBox,
    Kvm,
    Qemu,
    Xen,
    Parallels,
    Unknown,
}

impl VmKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::HyperV => "devices.virtualMachine.hyperV",
            Self::VMware => "devices.virtualMachine.vmware",
            Self::VirtualBox => "devices.virtualMachine.virtualBox",
            Self::Kvm => "devices.virtualMachine.kvm",
            Self::Qemu => "devices.virtualMachine.qemu",
            Self::Xen => "devices.virtualMachine.xen",
            Self::Parallels => "devices.virtualMachine.parallels",
            Self::Unknown => "devices.virtualMachine.unknown",
        }
    }
}

/// CPUID hypervisor information. The presence bit alone is not enough: Windows
/// sets it on physical PCs with virtualization-based security enabled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hypervisor {
    pub present: bool,
    /// CPUID.4000_0000h EBX, ECX and EDX vendor signature.
    pub vendor: [u8; 12],
}

impl Hypervisor {
    pub fn current() -> Self {
        use std::arch::x86_64::__cpuid;
        let present = __cpuid(1).ecx & (1 << 31) != 0;
        if !present {
            return Self::default();
        }
        // Hypervisor leaves have their own range: leaf 0 reports only the
        // highest basic leaf, so it says nothing about 4000_0000h.
        let leaf = __cpuid(0x4000_0000);
        let mut vendor = [0u8; 12];
        vendor[0..4].copy_from_slice(&leaf.ebx.to_le_bytes());
        vendor[4..8].copy_from_slice(&leaf.ecx.to_le_bytes());
        vendor[8..12].copy_from_slice(&leaf.edx.to_le_bytes());
        Self { present, vendor }
    }
}

impl Smbios {
    /// Detect a virtual machine from this SMBIOS table and the current CPUID
    /// hypervisor signature.
    pub fn virtual_machine(&self) -> Option<VmKind> {
        detect_virtual_machine(self, Hypervisor::current())
    }
}

impl MemoryModule {
    /// The speed to report for the module, falling back to the rated speed
    /// when the firmware omits the configured speed.
    pub fn running_mts(&self) -> u32 {
        if self.configured_mts > 0 {
            self.configured_mts
        } else {
            self.rated_mts
        }
    }

    pub fn speed_note(&self) -> Option<MemorySpeedNote> {
        memory_speed_note(
            self.kind.as_deref().unwrap_or(""),
            self.rated_mts,
            self.configured_mts,
        )
    }

    /// The speed note to show, left out on virtual machines where reported
    /// speeds do not describe the physical hardware.
    pub fn speed_note_for(&self, virtual_machine: bool) -> Option<MemorySpeedNote> {
        if virtual_machine {
            None
        } else {
            self.speed_note()
        }
    }
}

const RSMB: windows::Win32::System::SystemInformation::FIRMWARE_TABLE_PROVIDER =
    windows::Win32::System::SystemInformation::FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(
        *b"RSMB",
    ));

/// Read the SMBIOS table from the firmware and parse it. The only place that
/// calls `GetSystemFirmwareTable`.
pub fn read() -> Smbios {
    raw_firmware_table()
        .as_deref()
        .map(parse_raw)
        .unwrap_or_default()
}

fn raw_firmware_table() -> Option<Vec<u8>> {
    use windows::Win32::System::SystemInformation::GetSystemFirmwareTable;
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, None) };
    if size == 0 {
        return None;
    }
    let mut raw = vec![0u8; size as usize];
    let written = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut raw)) };
    if written == 0 {
        return None;
    }
    if (written as usize) < raw.len() {
        raw.truncate(written as usize);
    }
    Some(raw)
}

/// Parse the `RawSMBIOSData` buffer returned by `GetSystemFirmwareTable`
/// (an 8-byte header followed by the structure table).
pub fn parse_raw(raw: &[u8]) -> Smbios {
    if raw.len() < 8 {
        return Smbios::default();
    }
    let table_len = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let end = 8usize.saturating_add(table_len).min(raw.len());
    parse(&raw[8..end])
}

/// Parse SMBIOS structures without the 8-byte `RawSMBIOSData` header.
pub fn parse(table: &[u8]) -> Smbios {
    let mut out = Smbios::default();
    let mut cache_sizes: HashMap<u16, u32> = HashMap::new();
    let mut cpu_caches: Option<[u16; 3]> = None;
    let mut cpu_selected = false;
    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let kind = table[pos];
        let len = usize::from(table[pos + 1]);
        if len < 4 {
            break;
        }
        let Some(formatted_end) = pos.checked_add(len) else {
            break;
        };
        if formatted_end > table.len() {
            break;
        }
        let formatted = &table[pos..formatted_end];
        if kind == 127 {
            break;
        }
        let strings_start = formatted_end;
        let mut strings_end = strings_start;
        let mut terminated = false;
        while strings_end + 1 < table.len() {
            if table[strings_end] == 0 && table[strings_end + 1] == 0 {
                terminated = true;
                break;
            }
            strings_end += 1;
        }
        let raw_strings = if terminated {
            &table[strings_start..strings_end]
        } else {
            &table[strings_start..]
        };
        let strings: Vec<String> = raw_strings
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| sanitize(&String::from_utf8_lossy(s)))
            .collect();
        let string = |offset: usize| -> String {
            formatted
                .get(offset)
                .copied()
                .filter(|&index| index != 0)
                .and_then(|index| strings.get(usize::from(index - 1)).cloned())
                .unwrap_or_default()
        };
        match kind {
            0 => {
                if out.bios.manufacturer.is_empty() && out.bios.version.is_empty() {
                    let date = clean(&string(0x08));
                    out.bios = Bios {
                        manufacturer: clean(&string(0x04)),
                        version: clean(&string(0x05)),
                        release_date: iso_date(&date),
                    };
                }
            }
            1 => {
                if out.system.manufacturer.is_empty()
                    && out.system.product.is_empty()
                    && out.system.version.is_empty()
                {
                    out.system = System {
                        manufacturer: clean(&string(0x04)),
                        product: clean(&string(0x05)),
                        version: clean(&string(0x06)),
                        family: clean(&string(0x1A)),
                    };
                }
            }
            2 => {
                if out.board.manufacturer.is_empty()
                    && out.board.product.is_empty()
                    && out.board.version.is_empty()
                {
                    out.board = Board {
                        manufacturer: clean(&string(0x04)),
                        product: clean(&string(0x05)),
                        version: clean(&string(0x06)),
                    };
                }
            }
            4 => {
                let populated = formatted.get(0x18).is_none_or(|status| status & 0x40 != 0);
                if !cpu_selected && populated {
                    cpu_selected = true;
                    let count = |short: usize, long: usize| match formatted.get(short).copied() {
                        Some(0xFF) => u32::from(u16_at(formatted, long).unwrap_or(0)),
                        Some(value) => u32::from(value),
                        None => 0,
                    };
                    let base = u32::from(u16_at(formatted, 0x16).unwrap_or(0));
                    let max = u32::from(u16_at(formatted, 0x14).unwrap_or(0));
                    out.processor = Processor {
                        socket: clean(&string(0x04)),
                        manufacturer: clean(&string(0x07)),
                        name: clean(&string(0x10)),
                        cores: count(0x23, 0x2A),
                        threads: count(0x25, 0x2E),
                        base_mhz: base,
                        // Some boards report a maximum below the boot clock.
                        max_mhz: if max >= base { max } else { 0 },
                        ..Processor::default()
                    };
                    let handle = |offset: usize| u16_at(formatted, offset).unwrap_or(0xFFFF);
                    cpu_caches = Some([handle(0x1A), handle(0x1C), handle(0x1E)]);
                }
            }
            7 => {
                let handle = u16_at(formatted, 0x02).unwrap_or(0xFFFF);
                let configuration = u16_at(formatted, 0x05).unwrap_or(0);
                let level = ((configuration & 0x7) + 1) as u8;
                let maximum_kb = cache_size_kb(formatted, 0x07, 0x13);
                let size_kb = cache_size_kb(formatted, 0x09, 0x17);
                out.caches.push(Cache {
                    handle,
                    designation: clean(&string(0x04)),
                    level,
                    size_kb,
                    maximum_kb,
                });
                if handle != 0xFFFF {
                    cache_sizes.insert(handle, size_kb);
                }
            }
            9 => {
                let bus = formatted.get(0x0F).copied().filter(|&value| value != 0xFF);
                let devfn = formatted.get(0x10).copied().filter(|&value| value != 0xFF);
                let (bus, device, function) = match (bus, devfn) {
                    (Some(bus), Some(devfn)) => (Some(bus), Some(devfn >> 3), Some(devfn & 7)),
                    _ => (None, None, None),
                };
                out.slots.push(Slot {
                    designation: clean(&string(0x04)),
                    slot_type: formatted.get(0x05).copied().unwrap_or(0),
                    width: formatted.get(0x06).copied().unwrap_or(0),
                    length: formatted.get(0x08).copied().unwrap_or(0),
                    in_use: formatted.get(0x07) == Some(&4),
                    segment: u16_at(formatted, 0x0D).filter(|&value| value != 0xFFFF),
                    bus,
                    device,
                    function,
                });
            }
            16 => {
                let capacity_kb = u32_at(formatted, 0x07).unwrap_or(0);
                let maximum_bytes = if capacity_kb == 0x8000_0000 {
                    u64_at(formatted, 0x0F).unwrap_or(0)
                } else {
                    u64::from(capacity_kb) * 1024
                };
                out.memory_arrays.push(MemoryArray {
                    location: formatted.get(0x04).copied().unwrap_or(0),
                    usage: formatted.get(0x05).copied().unwrap_or(0),
                    error_correction: formatted.get(0x06).copied().unwrap_or(0),
                    slot_count: u16_at(formatted, 0x0D).unwrap_or(0),
                    maximum_bytes,
                });
            }
            17 if formatted.len() >= 0x17 => {
                out.memory_slots = out.memory_slots.saturating_add(1);
                if let Some(module) = parse_memory_device(formatted, &string) {
                    out.memory_modules.push(module);
                }
            }
            _ => {}
        }
        if terminated {
            pos = strings_end + 2;
        } else {
            break;
        }
    }
    if let Some([l1, l2, l3]) = cpu_caches {
        let kb = |handle: u16| {
            if handle == 0xFFFF {
                0
            } else {
                cache_sizes.get(&handle).copied().unwrap_or(0)
            }
        };
        out.processor.l1_kb = kb(l1);
        out.processor.l2_kb = kb(l2);
        out.processor.l3_kb = kb(l3);
    }
    out
}

fn parse_memory_device(
    formatted: &[u8],
    string: &impl Fn(usize) -> String,
) -> Option<MemoryModule> {
    let size = u16_at(formatted, 0x0C).unwrap_or(0);
    let size_mb = match size {
        0 | 0xFFFF => return None,
        0x7FFF => u64::from(u32_at(formatted, 0x1C).unwrap_or(0) & 0x7FFF_FFFF),
        value if value & 0x8000 != 0 => u64::from(value & 0x7FFF) / 1024,
        value => u64::from(value),
    };
    if size_mb == 0 {
        return None;
    }
    let speed = |base: usize, ext: usize| match u16_at(formatted, base) {
        Some(0xFFFF) => u32_at(formatted, ext).unwrap_or(0),
        Some(value) => u32::from(value),
        None => 0,
    };
    let kind = memory_type(formatted.get(0x12).copied().unwrap_or(0));
    let rated_mts = speed(0x15, 0x54);
    let configured_mts = configured_speed(kind.unwrap_or(""), rated_mts, speed(0x20, 0x58));
    let part_number = junk(string(0x1A));
    let manufacturer = maker(&junk(string(0x17)), &part_number);
    Some(MemoryModule {
        slot: clean(&string(0x10)),
        bank: clean(&string(0x11)),
        size_mb,
        kind: kind.map(str::to_owned),
        rated_mts,
        configured_mts,
        manufacturer,
        part_number,
        form_factor: form_factor(formatted.get(0x0E).copied().unwrap_or(0)).map(str::to_owned),
    })
}

/// The configured speed in MT/s. SMBIOS up to 3.0 gave this field in MHz,
/// so some boards report the clock, half the transfer rate: DDR4-2133 shows
/// as rated 2133, configured 1067 (DSP0134 §7.18.4). It is doubled only when
/// it is half the rated speed and slower than the generation can run at,
/// so a real half-speed setting (DDR4-3200 at 1600) is still reported.
pub fn configured_speed(kind: &str, rated: u32, configured: u32) -> u32 {
    // The slowest data rate with the DLL on, 2 / the longest tCK(avg) in
    // the speed bin tables. DDR5 and LPDDR5 came to SMBIOS after the field
    // changed to MT/s, and LPDDR runs at low clocks by design.
    let slowest = match kind {
        "DDR3" => 606,  // 3.3 ns (DDR3 datasheets)
        "DDR4" => 1250, // 1.6 ns (JESD79-4)
        _ => return configured,
    };
    let doubled = configured.saturating_mul(2);
    if configured > 0 && configured < slowest && doubled.abs_diff(rated) <= 1 {
        // 1067 is 1066.67 rounded: the rated speed is the exact one.
        rated
    } else {
        configured
    }
}

/// The base speed of a memory generation: what a board runs a kit at until
/// its XMP or EXPO profile is enabled.
pub fn base_speed(kind: &str) -> Option<u32> {
    match kind {
        "DDR3" => Some(1333),
        "DDR4" => Some(2133),
        "DDR5" => Some(4800),
        _ => None,
    }
}

/// Classify a memory module's speed. Running below the SMBIOS rating is a
/// note, not a slow-link problem, because slot population or the CPU's
/// memory controller can limit the speed.
pub fn memory_speed_note(
    kind: &str,
    rated_mts: u32,
    configured_mts: u32,
) -> Option<MemorySpeedNote> {
    if rated_mts == 0 || configured_mts == 0 {
        return None;
    }
    if configured_mts < rated_mts {
        return Some(MemorySpeedNote::BelowRated);
    }
    if configured_mts == rated_mts && base_speed(kind) == Some(configured_mts) {
        return Some(MemorySpeedNote::BaseSpeed);
    }
    None
}

/// Detect a virtual machine from SMBIOS identity and CPUID hypervisor data.
/// The hypervisor presence bit alone does not mark a machine as virtual, and
/// "Microsoft Hv" is also present on physical PCs running virtualization-based
/// security or a Hyper-V root partition.
pub fn detect_virtual_machine(smbios: &Smbios, hypervisor: Hypervisor) -> Option<VmKind> {
    let dmi = smbios_vm_kind(smbios);
    if let Some(cpu) = hypervisor_kind(hypervisor) {
        if cpu == VmKind::HyperV {
            if let Some(dmi) = dmi {
                return Some(if dmi == VmKind::Unknown {
                    VmKind::HyperV
                } else {
                    dmi
                });
            }
            return if smbios_has_identity(smbios) {
                None
            } else {
                Some(VmKind::Unknown)
            };
        }
        if dmi.is_none() || dmi == Some(VmKind::Unknown) {
            return Some(cpu);
        }
        if dmi == Some(VmKind::Qemu) && cpu == VmKind::Kvm {
            return Some(cpu);
        }
        return dmi;
    }
    dmi
}

fn hypervisor_kind(hypervisor: Hypervisor) -> Option<VmKind> {
    if !hypervisor.present || hypervisor.vendor.iter().all(|&byte| byte == 0) {
        return None;
    }
    let end = hypervisor
        .vendor
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(hypervisor.vendor.len());
    let signature = std::str::from_utf8(&hypervisor.vendor[..end])
        .unwrap_or("")
        .trim();
    Some(match signature {
        "Microsoft Hv" => VmKind::HyperV,
        "VMwareVMware" => VmKind::VMware,
        "VBoxVBoxVBox" => VmKind::VirtualBox,
        "KVMKVMKVM" => VmKind::Kvm,
        "TCGTCGTCGTCG" => VmKind::Qemu,
        "XenVMMXenVMM" => VmKind::Xen,
        "lrpepyh  vr" => VmKind::Parallels,
        _ => VmKind::Unknown,
    })
}

fn smbios_vm_kind(smbios: &Smbios) -> Option<VmKind> {
    let manufacturer = smbios.system.manufacturer.to_lowercase();
    let product = smbios.system.product.to_lowercase();
    let fields = [
        smbios.system.manufacturer.as_str(),
        smbios.system.product.as_str(),
        smbios.system.version.as_str(),
        smbios.system.family.as_str(),
        smbios.board.manufacturer.as_str(),
        smbios.board.product.as_str(),
        smbios.board.version.as_str(),
        smbios.bios.manufacturer.as_str(),
    ];
    let all = fields
        .iter()
        .map(|value| value.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    if (manufacturer.contains("microsoft") && product.contains("virtual machine"))
        || all.contains("hyper-v")
    {
        return Some(VmKind::HyperV);
    }
    if all.contains("vmware") {
        return Some(VmKind::VMware);
    }
    if all.contains("innotek") || all.contains("virtualbox") {
        return Some(VmKind::VirtualBox);
    }
    if all.contains("parallels") {
        return Some(VmKind::Parallels);
    }
    if all.contains("kvm") {
        return Some(VmKind::Kvm);
    }
    if all.contains("qemu")
        || all.contains("bochs")
        || all.contains("seabios")
        || all.contains("standard pc (")
    {
        return Some(VmKind::Qemu);
    }
    if all
        .split(|character: char| !character.is_alphanumeric())
        .any(|word| word == "xen")
    {
        return Some(VmKind::Xen);
    }
    if all.contains("virtual machine")
        || all.contains("virtual platform")
        || all.contains("virtual server")
        || all.contains("amazon ec2")
        || all.contains("google compute engine")
        || all.contains("openstack")
        || all.contains("kubevirt")
        || all.contains("bhyve")
        || all.contains("acrn")
        || all.contains("apple virtualization")
    {
        return Some(VmKind::Unknown);
    }
    None
}

fn smbios_has_identity(smbios: &Smbios) -> bool {
    !smbios.system.manufacturer.is_empty()
        || !smbios.system.product.is_empty()
        || !smbios.board.manufacturer.is_empty()
        || !smbios.board.product.is_empty()
}

fn memory_type(code: u8) -> Option<&'static str> {
    match code {
        0x12 => Some("DDR"),
        0x13 => Some("DDR2"),
        0x18 => Some("DDR3"),
        0x1A => Some("DDR4"),
        0x1B => Some("LPDDR"),
        0x1C => Some("LPDDR2"),
        0x1D => Some("LPDDR3"),
        0x1E => Some("LPDDR4"),
        0x20 => Some("HBM"),
        0x21 => Some("HBM2"),
        0x22 => Some("DDR5"),
        0x23 => Some("LPDDR5"),
        0x24 => Some("HBM3"),
        _ => None,
    }
}

fn form_factor(code: u8) -> Option<&'static str> {
    match code {
        0x09 => Some("DIMM"),
        // Soldered to the board; the UI names it.
        0x0B => Some("onboard"),
        0x0D => Some("SODIMM"),
        0x0F => Some("FB-DIMM"),
        0x10 => Some("Die"),
        0x11 => Some("CAMM"),
        _ => None,
    }
}

/// The maker from a JEDEC code or a well-known part-number prefix, when
/// the firmware says "Unknown" (common on desktop boards).
pub fn maker(manufacturer: &str, part: &str) -> String {
    let m = manufacturer.trim();
    let jedec = match m.to_uppercase().as_str() {
        "04CD" | "CD04" => Some("G.Skill"),
        "0198" | "9801" | "017A" => Some("Kingston"),
        "029E" | "9E02" => Some("Corsair"),
        "859B" | "9B85" | "059B" => Some("Crucial"),
        "80CE" | "CE00" | "00CE" => Some("Samsung"),
        "80AD" | "AD00" | "00AD" => Some("SK hynix"),
        "802C" | "2C00" | "002C" => Some("Micron"),
        "0B4F" | "4F0B" => Some("Team Group"),
        "06C1" | "C106" => Some("ADATA"),
        _ => None,
    };
    if let Some(jedec) = jedec {
        return jedec.to_string();
    }
    if !m.is_empty() {
        return m.to_string();
    }
    let p = part.trim().to_uppercase();
    let prefixes: [(&str, &str); 12] = [
        ("F5-", "G.Skill"),
        ("F4-", "G.Skill"),
        ("F3-", "G.Skill"),
        ("KF", "Kingston"),
        ("KVR", "Kingston"),
        ("HX", "Kingston"),
        ("CM", "Corsair"),
        ("BL", "Crucial"),
        ("CT", "Crucial"),
        ("TF", "Team Group"),
        ("AX", "ADATA"),
        ("M3", "Samsung"),
    ];
    prefixes
        .iter()
        .find(|(prefix, _)| p.starts_with(prefix))
        .map(|(_, name)| name.to_string())
        .unwrap_or_default()
}

fn cache_size_kb(formatted: &[u8], word_offset: usize, extended_offset: usize) -> u32 {
    match u16_at(formatted, word_offset) {
        Some(0xFFFF) => match u32_at(formatted, extended_offset).unwrap_or(0) {
            value if value & 0x8000_0000 != 0 => (value & 0x7FFF_FFFF).saturating_mul(64),
            value => value,
        },
        Some(value) if value & 0x8000 != 0 => u32::from(value & 0x7FFF) * 64,
        Some(value) => u32::from(value),
        None => 0,
    }
}

/// Firmware placeholders ("To be filled by O.E.M.", "Default string") and
/// padding become empty.
fn clean(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_lowercase();
    if lower.is_empty()
        || lower.contains("o.e.m")
        || lower.starts_with("default string")
        || matches!(
            lower.as_str(),
            "system manufacturer" | "system product name" | "system version"
        )
        || lower == "unknown"
        || lower == "not specified"
        || lower == "none"
    {
        String::new()
    } else {
        trimmed.to_string()
    }
}

fn junk(value: String) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_lowercase();
    if lower.is_empty()
        || lower.contains("unknown")
        || lower.starts_with("not specified")
        || trimmed.chars().all(|c| c == '0')
    {
        String::new()
    } else {
        trimmed.to_string()
    }
}

/// Limit firmware strings and replace control and bidirectional formatting
/// characters with spaces.
fn sanitize(raw: &str) -> String {
    const MAX_CHARS: usize = 256;
    let mut out = String::new();
    let mut count = 0usize;
    let mut previous_space = false;
    for c in raw.chars() {
        if count >= MAX_CHARS {
            break;
        }
        let c = match c {
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        };
        if c == ' ' {
            if previous_space {
                continue;
            }
            previous_space = true;
        } else {
            previous_space = false;
        }
        out.push(c);
        count += 1;
    }
    out.trim().to_string()
}

/// An SMBIOS BIOS date ("03/14/2025", "03/14/25") as "2025-03-14".
fn iso_date(mmddyyyy: &str) -> String {
    let parts: Vec<&str> = mmddyyyy.trim().split('/').collect();
    if let [month, day, year] = parts.as_slice()
        && let (Ok(month), Ok(day), Ok(year)) = (
            month.parse::<u32>(),
            day.parse::<u32>(),
            year.parse::<u32>(),
        )
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
    {
        let year = if year < 100 {
            1900u32
                .saturating_add(year)
                .saturating_add(if year < 80 { 100 } else { 0 })
        } else {
            year
        };
        return format!("{year:04}-{month:02}-{day:02}");
    }
    mmddyyyy.trim().to_string()
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    data.get(offset..)
        .and_then(|slice| slice.first_chunk::<2>())
        .map(|bytes| u16::from_le_bytes(*bytes))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    data.get(offset..)
        .and_then(|slice| slice.first_chunk::<4>())
        .map(|bytes| u32::from_le_bytes(*bytes))
}

fn u64_at(data: &[u8], offset: usize) -> Option<u64> {
    data.get(offset..)
        .and_then(|slice| slice.first_chunk::<8>())
        .map(|bytes| u64::from_le_bytes(*bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A structure: formatted area of `len` bytes from `set`, then strings.
    fn structure(
        ty: u8,
        len: usize,
        handle: u16,
        set: &[(usize, &[u8])],
        strings: &[u8],
    ) -> Vec<u8> {
        let mut formatted = vec![0u8; len];
        formatted[0] = ty;
        formatted[1] = len as u8;
        formatted[2..4].copy_from_slice(&handle.to_le_bytes());
        for (offset, bytes) in set {
            formatted[*offset..*offset + bytes.len()].copy_from_slice(bytes);
        }
        formatted.extend_from_slice(strings);
        formatted
    }

    fn module_device(code: u8, rated: u16, configured: u16) -> MemoryModule {
        let mut table = structure(
            17,
            0x28,
            0,
            &[
                (0x0C, &16384u16.to_le_bytes()),
                (0x10, &[1]),
                (0x12, &[code]),
                (0x15, &rated.to_le_bytes()),
                (0x1A, &[2]),
                (0x20, &configured.to_le_bytes()),
            ],
            b"DIMM_B2\0CMK32GX4\0\0",
        );
        table.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        let mut smbios = parse(&table);
        smbios.memory_modules.remove(0)
    }

    #[test]
    fn damaged_bios_dates_are_converted_without_overflow() {
        assert_eq!(iso_date("1/1/4294967295"), "4294967295-01-01");
        assert_eq!(iso_date("03/14/25"), "2025-03-14");
        assert_eq!(iso_date("03/14/00"), "2000-03-14");
        assert_eq!(iso_date("03/14/79"), "2079-03-14");
        assert_eq!(iso_date("03/14/99"), "1999-03-14");
        assert_eq!(iso_date("not a date"), "not a date");
    }

    #[test]
    fn makers_from_codes_and_parts() {
        assert_eq!(maker("", "F5-6000J3238G32G"), "G.Skill");
        assert_eq!(maker("04CD", ""), "G.Skill");
        assert_eq!(maker("Kingston", "KF560C36-16"), "Kingston");
        assert_eq!(maker("", "XYZ"), "");
    }

    /// A real table (types 0, 4 and 7 only; the CPU's serial, asset tag
    /// and part number blanked): MSI MAG B850, Ryzen 9 9900X.
    #[test]
    fn parses_a_real_ryzen_table() {
        let smbios = parse(include_bytes!("../tests/fixtures/smbios-ryzen-9900x.bin"));
        assert_eq!(smbios.bios.version, "2.A48");
        assert_eq!(smbios.bios.release_date, "2025-09-09");
        assert_eq!(smbios.processor.name, "AMD Ryzen 9 9900X 12-Core Processor");
        assert_eq!(
            (
                smbios.processor.socket.as_str(),
                smbios.processor.cores,
                smbios.processor.threads
            ),
            ("AM5", 12, 24)
        );
        assert_eq!(
            (
                smbios.processor.l1_kb,
                smbios.processor.l2_kb,
                smbios.processor.l3_kb
            ),
            (960, 12288, 65536)
        );
        assert!(
            smbios.processor.base_mhz > 0 && smbios.processor.max_mhz >= smbios.processor.base_mhz
        );
    }

    #[test]
    fn parses_the_cpu_caches_and_bios() {
        let mut table = structure(
            0,
            0x1A,
            0,
            &[(0x04, &[1]), (0x05, &[2]), (0x08, &[3])],
            b"American Megatrends International, LLC.\x001.A0\x0003/14/2025\0\0",
        );
        let cache = |handle: u16, size: u16| {
            structure(7, 0x1B, handle, &[(0x09, &size.to_le_bytes())], b"\0\0")
        };
        table.extend(cache(0x10, 960));
        table.extend(cache(0x11, 12288));
        // 64 MB in 64 KB units.
        table.extend(cache(0x12, 0x8000 | 1024));
        table.extend(structure(
            4,
            0x32,
            0x20,
            &[
                (0x04, &[1]),
                (0x07, &[2]),
                (0x10, &[3]),
                (0x14, &5650u16.to_le_bytes()),
                (0x16, &4400u16.to_le_bytes()),
                (0x18, &[0x41]),
                (0x1A, &0x10u16.to_le_bytes()),
                (0x1C, &0x11u16.to_le_bytes()),
                (0x1E, &0x12u16.to_le_bytes()),
                (0x23, &[12]),
                (0x25, &[24]),
            ],
            b"AM5\0Advanced Micro Devices, Inc.\0AMD Ryzen 9 9900X 12-Core Processor            \0\0",
        ));
        table.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        let smbios = parse(&table);
        assert_eq!(smbios.bios.version, "1.A0");
        assert_eq!(smbios.bios.release_date, "2025-03-14");
        assert_eq!(smbios.processor.name, "AMD Ryzen 9 9900X 12-Core Processor");
        assert_eq!(smbios.processor.socket, "AM5");
        assert_eq!((smbios.processor.cores, smbios.processor.threads), (12, 24));
        assert_eq!(
            (smbios.processor.base_mhz, smbios.processor.max_mhz),
            (4400, 5650)
        );
        assert_eq!(
            (
                smbios.processor.l1_kb,
                smbios.processor.l2_kb,
                smbios.processor.l3_kb
            ),
            (960, 12288, 65536)
        );
    }

    /// ASUS PRIME X370-PRO with DDR4-2133: the firmware gives the clock.
    #[test]
    fn a_clock_in_mhz_is_not_a_slow_module() {
        let module = module_device(0x1A, 2133, 1067);
        assert_eq!(module.configured_mts, 2133);
        assert_eq!(module.running_mts(), 2133);
        assert_eq!(module.speed_note(), Some(MemorySpeedNote::BaseSpeed));
    }

    #[test]
    fn real_underclocking_is_still_slow() {
        // Adapted from Plugged's test with the GoodGood rule: a speed below
        // the SMBIOS rating is a note, not a slow-link problem.
        let module = module_device(0x1A, 3200, 2133);
        assert_eq!(module.configured_mts, 2133);
        assert_eq!(module.speed_note(), Some(MemorySpeedNote::BelowRated));
        // Half the rated speed, but one DDR4 can run at.
        let half = module_device(0x1A, 3200, 1600);
        assert_eq!(half.configured_mts, 1600);
        assert_eq!(half.speed_note(), Some(MemorySpeedNote::BelowRated));
    }

    #[test]
    fn configured_speed_only_doubles_a_clock() {
        // Rounded down or up.
        assert_eq!(configured_speed("DDR4", 2133, 1066), 2133);
        assert_eq!(configured_speed("DDR4", 2400, 1200), 2400);
        assert_eq!(configured_speed("DDR3", 1066, 533), 1066);
        // Possible data rates, not half, not reported, other generations.
        assert_eq!(configured_speed("DDR4", 2666, 1333), 1333);
        assert_eq!(configured_speed("DDR3", 1600, 800), 800);
        assert_eq!(configured_speed("DDR4", 3200, 1200), 1200);
        assert_eq!(configured_speed("DDR4", 0, 0), 0);
        assert_eq!(configured_speed("DDR5", 4800, 6000), 6000);
        assert_eq!(configured_speed("LPDDR4", 2133, 1067), 1067);
    }

    #[test]
    fn memory_speed_notes_cover_base_and_below_rated() {
        assert_eq!(
            memory_speed_note("DDR4", 2133, 2133),
            Some(MemorySpeedNote::BaseSpeed)
        );
        assert_eq!(
            memory_speed_note("DDR5", 4800, 4800),
            Some(MemorySpeedNote::BaseSpeed)
        );
        assert_eq!(
            memory_speed_note("DDR4", 3200, 2133),
            Some(MemorySpeedNote::BelowRated)
        );
        assert_eq!(memory_speed_note("DDR4", 3200, 3200), None);
        assert_eq!(memory_speed_note("DDR4", 6000, 6000), None);
        assert_eq!(memory_speed_note("DDR4", 0, 2133), None);
        assert_eq!(memory_speed_note("DDR4", 2133, 0), None);
        assert_eq!(
            MemorySpeedNote::BaseSpeed.key(),
            "devices.memory.note.baseSpeed"
        );
        assert_eq!(
            MemorySpeedNote::BelowRated.key(),
            "devices.memory.note.belowRated"
        );
    }

    #[test]
    fn parses_a_ddr5_module() {
        let mut formatted = vec![0u8; 0x5C];
        formatted[0] = 17;
        formatted[1] = 0x5C;
        formatted[0x0C..0x0E].copy_from_slice(&16384u16.to_le_bytes());
        formatted[0x0E] = 0x09;
        formatted[0x10] = 1;
        formatted[0x11] = 2;
        formatted[0x12] = 0x22;
        formatted[0x15..0x17].copy_from_slice(&4800u16.to_le_bytes());
        formatted[0x17] = 3;
        formatted[0x1A] = 4;
        formatted[0x20..0x22].copy_from_slice(&6000u16.to_le_bytes());
        let mut table = formatted;
        table.extend_from_slice(b"DIMM_A1\0P0 CHANNEL A\0Kingston\0KF560C36-16\0\0");
        table.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        let smbios = parse(&table);
        assert_eq!(
            smbios.memory_modules,
            vec![MemoryModule {
                slot: "DIMM_A1".into(),
                bank: "P0 CHANNEL A".into(),
                size_mb: 16384,
                kind: Some("DDR5".into()),
                rated_mts: 4800,
                configured_mts: 6000,
                manufacturer: "Kingston".into(),
                part_number: "KF560C36-16".into(),
                form_factor: Some("DIMM".into()),
            }]
        );
    }

    #[test]
    fn extended_size_covers_modules_of_32_gb_and_more() {
        for (extended_mb, expected) in [(32768u32, 32768u64), (65536, 65536)] {
            let mut table = structure(
                17,
                0x5C,
                0,
                &[
                    (0x0C, &0x7FFFu16.to_le_bytes()),
                    (0x10, &[1]),
                    (0x12, &[0x22]),
                    (0x15, &0xFFFFu16.to_le_bytes()),
                    (0x1A, &[2]),
                    (0x1C, &extended_mb.to_le_bytes()),
                    (0x20, &0xFFFFu16.to_le_bytes()),
                    (0x54, &5600u32.to_le_bytes()),
                    (0x58, &4800u32.to_le_bytes()),
                ],
                b"DIMM_A1\0M393A\0\0",
            );
            table.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
            let smbios = parse(&table);
            assert_eq!(smbios.memory_modules.len(), 1);
            let module = &smbios.memory_modules[0];
            assert_eq!(module.size_mb, expected);
            assert_eq!(module.rated_mts, 5600);
            assert_eq!(module.configured_mts, 4800);
            assert_eq!(smbios.memory_slots, 1);
        }
    }

    #[test]
    fn malformed_tables_do_not_stop_or_panic() {
        assert_eq!(parse(&[]), Smbios::default());
        assert_eq!(parse_raw(&[0, 0, 0, 0, 0, 0, 0]), Smbios::default());
        // Length zero in a structure stops safely.
        assert_eq!(parse(&[2, 0, 0, 0, 2, 4, 0, 0]), Smbios::default());
        // A structure that claims to be longer than the table is ignored.
        let truncated = vec![17, 0x28, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(parse(&truncated), Smbios::default());
        // Invalid string indexes read as empty strings.
        let table = structure(2, 8, 0, &[(0x04, &[0xFF]), (0x05, &[0xFE])], b"\0\0");
        let smbios = parse(&table);
        assert!(smbios.board.manufacturer.is_empty());
        assert!(smbios.board.product.is_empty());
        // Missing string terminator and a single truncated structure.
        let unterminated = vec![2, 6, 0, 0, 1, 1, b'x'];
        let _ = parse(&unterminated);
        // Header length beyond the buffer and an empty table length.
        let raw = [0u8, 3, 2, 0, 0xFF, 0xFF, 0xFF, 0xFF, 2, 4, 0, 0];
        let _ = parse_raw(&raw);
        let raw = [0u8, 3, 2, 0, 0, 0, 0, 0];
        assert_eq!(parse_raw(&raw), Smbios::default());
    }

    #[test]
    fn reads_slots_and_memory_arrays() {
        let mut table = structure(
            16,
            0x17,
            0,
            &[
                (0x04, &[3]),
                (0x05, &[3]),
                (0x06, &[5]),
                (0x07, &(16u32 * 1024 * 1024).to_le_bytes()),
                (0x0D, &2u16.to_le_bytes()),
            ],
            b"\0\0",
        );
        table.extend(structure(
            9,
            0x11,
            0,
            &[
                (0x04, &[1]),
                (0x05, &[0xA5]),
                (0x06, &[0x08]),
                (0x07, &[4]),
                (0x0F, &[0x01]),
                (0x10, &[0x08]),
            ],
            b"PCIe Slot 1\0\0",
        ));
        let smbios = parse(&table);
        assert_eq!(smbios.memory_arrays.len(), 1);
        assert_eq!(smbios.memory_arrays[0].slot_count, 2);
        assert_eq!(
            smbios.memory_arrays[0].maximum_bytes,
            16u64 * 1024 * 1024 * 1024
        );
        assert_eq!(smbios.slots.len(), 1);
        let slot = &smbios.slots[0];
        assert_eq!(slot.designation, "PCIe Slot 1");
        assert!(slot.in_use);
        assert_eq!(
            (slot.bus, slot.device, slot.function),
            (Some(1), Some(1), Some(0))
        );
    }

    fn dmi(manufacturer: &str, product: &str) -> Smbios {
        Smbios {
            system: System {
                manufacturer: manufacturer.into(),
                product: product.into(),
                ..System::default()
            },
            ..Smbios::default()
        }
    }

    fn hypervisor(vendor: &[u8; 12]) -> Hypervisor {
        Hypervisor {
            present: true,
            vendor: *vendor,
        }
    }

    #[test]
    fn vbs_enabled_physical_pc_is_not_a_virtual_machine() {
        let smbios = dmi(
            "Micro-Star International Co., Ltd.",
            "MAG B850 TOMAHAWK MAX WIFI (MS-7E62)",
        );
        assert_eq!(
            detect_virtual_machine(&smbios, hypervisor(b"Microsoft Hv")),
            None
        );
    }

    #[test]
    fn hyper_v_guest_is_detected() {
        let smbios = dmi("Microsoft Corporation", "Virtual Machine");
        assert_eq!(
            detect_virtual_machine(&smbios, hypervisor(b"Microsoft Hv")),
            Some(VmKind::HyperV)
        );
    }

    #[test]
    fn vmware_guest_is_detected() {
        let smbios = dmi("VMware, Inc.", "VMware Virtual Platform");
        assert_eq!(
            detect_virtual_machine(&smbios, hypervisor(b"VMwareVMware")),
            Some(VmKind::VMware)
        );
    }

    #[test]
    fn virtual_box_guest_is_detected() {
        let smbios = dmi("innotek GmbH", "VirtualBox");
        assert_eq!(
            detect_virtual_machine(&smbios, hypervisor(b"VBoxVBoxVBox")),
            Some(VmKind::VirtualBox)
        );
    }

    #[test]
    fn kvm_and_qemu_guests_are_detected() {
        let smbios = dmi("QEMU", "Standard PC (Q35 + ICH9, 2009)");
        assert_eq!(
            detect_virtual_machine(&smbios, hypervisor(b"KVMKVMKVM\0\0\0")),
            Some(VmKind::Kvm)
        );
        let smbios = dmi("QEMU", "Standard PC (i440FX + PIIX, 1996)");
        assert_eq!(
            detect_virtual_machine(&smbios, hypervisor(b"TCGTCGTCGTCG")),
            Some(VmKind::Qemu)
        );
    }

    #[test]
    fn unknown_hypervisor_is_marked_unknown() {
        let smbios = dmi("Acme", "Mystery Workstation");
        assert_eq!(
            detect_virtual_machine(&smbios, hypervisor(b"UnknownHyp1 ")),
            Some(VmKind::Unknown)
        );
        // Without SMBIOS identity, Microsoft Hv cannot be told apart from a
        // physical PC's VBS hypervisor.
        assert_eq!(
            detect_virtual_machine(&Smbios::default(), hypervisor(b"Microsoft Hv")),
            Some(VmKind::Unknown)
        );
    }

    #[test]
    fn a_present_hypervisor_reports_its_signature() {
        let current = Hypervisor::current();
        assert!(!current.present || current.vendor != [0; 12]);
    }

    #[test]
    fn a_product_name_containing_xen_is_not_a_virtual_machine() {
        let smbios = dmi("Contoso", "Xenon Workstation");
        assert_eq!(detect_virtual_machine(&smbios, Hypervisor::default()), None);
        let guest = dmi("Xen", "HVM domU");
        assert_eq!(
            detect_virtual_machine(&guest, Hypervisor::default()),
            Some(VmKind::Xen)
        );
    }

    #[test]
    fn hypervisor_bit_without_a_signature_is_not_a_virtual_machine() {
        let smbios = dmi("ASUSTeK COMPUTER INC.", "ROG STRIX B650E-F GAMING WIFI");
        assert_eq!(
            detect_virtual_machine(
                &smbios,
                Hypervisor {
                    present: true,
                    vendor: [0; 12]
                }
            ),
            None
        );
    }
}
