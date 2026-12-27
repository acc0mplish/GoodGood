//! Nuvoton NCT6779/NCT679x monitoring. Only index/bank selectors and the
//! temporary I/O-space access latch are written; PWM and fan curves are untouched.
use std::time::{Duration, Instant};

use goodgood_core::hardware::{BoardMetric, BoardMetricKind as Kind, CpuFanReading, CpuSensors};
use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{PCWSTR, w};

use super::Module;
use crate::sensors::guard::{self, Probe};
use crate::util::Handle;

const BLOB: &[u8] = include_bytes!("../../../vendor/pawnio/LpcIO.bin");
const FAN_REGISTERS: [u16; 7] = [0x4b0, 0x4b2, 0x4b4, 0x4b6, 0x4b8, 0x4ba, 0x4cc];

struct IsaGuard(Handle);
impl IsaGuard {
    fn acquire() -> Option<Self> {
        let handle = Handle(
            unsafe { CreateMutexW(None, false, w!(r"Global\Access_ISABUS.HTP.Method")) }.ok()?,
        );
        matches!(
            unsafe { WaitForSingleObject(handle.0, 20) },
            WAIT_OBJECT_0 | WAIT_ABANDONED
        )
        .then(|| Self(handle))
    }
}
impl Drop for IsaGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0.0);
        }
    }
}

fn write_port(module: &Module, port: u16, value: u8) -> bool {
    module.call(b"ioctl_pio_outb", &[port as u64, value as u64], &mut [])
}
fn read_port(module: &Module, port: u16) -> Option<u8> {
    module
        .read(b"ioctl_pio_inb", &[port as u64])
        .and_then(|v| u8::try_from(v).ok())
}
fn read_config(module: &Module, register: u8) -> Option<u8> {
    module
        .read(b"ioctl_superio_inb", &[register as u64])
        .and_then(|v| u8::try_from(v).ok())
}
fn write_config(module: &Module, register: u8, value: u8) -> bool {
    module.call(
        b"ioctl_superio_outb",
        &[register as u64, value as u64],
        &mut [],
    )
}

trait ConfigIo {
    fn read(&self, register: u8) -> Option<u8>;
    fn write(&self, register: u8, value: u8) -> bool;
    fn port(&self, port: u16, value: u8) -> bool;
    /// A register pair, high byte first, such as the chip ID at 0x20.
    fn word(&self, register: u8) -> Option<u16>;
    /// Lets the module reach the monitoring I/O space named in configuration.
    fn find_bars(&self) -> bool;
}
impl ConfigIo for Module {
    fn read(&self, register: u8) -> Option<u8> {
        read_config(self, register)
    }
    fn write(&self, register: u8, value: u8) -> bool {
        write_config(self, register, value)
    }
    fn port(&self, port: u16, value: u8) -> bool {
        write_port(self, port, value)
    }
    fn word(&self, register: u8) -> Option<u16> {
        self.read(b"ioctl_superio_inw", &[register as u64])
            .map(|v| v as u16)
    }
    fn find_bars(&self) -> bool {
        self.call(b"ioctl_find_bars", &[], &mut [])
    }
}

/// Whether `id` is an ITE chip ID (IT86xx or IT87xx).
fn ite_id(id: u16) -> bool {
    matches!(id >> 8, 0x86 | 0x87)
}

/// Whether an ITE chip on the selected port answers its ID without a key:
/// the firmware left it in configuration mode. IT8790E, IT8792E/IT8795E and
/// early IT87952E are left so, and entering or leaving configuration mode on
/// them hangs some boards (Linux `it87`, `FEAT_NOCONF`).
fn left_in_configuration(io: &dyn ConfigIo) -> bool {
    io.word(0x20).is_some_and(ite_id)
}

struct Config<'a> {
    io: &'a dyn ConfigIo,
    port: u16,
    /// Whether this session sent the key, and so leaves configuration mode
    /// at its end. A chip found in configuration mode is left in it.
    keyed: bool,
    ldn: Option<u8>,
    options: Option<u8>,
    finished: bool,
}
impl<'a> Config<'a> {
    fn enter(io: &'a dyn ConfigIo, port: u16) -> Option<Self> {
        Self::open(io, port, true)
    }
    /// A session on a chip already in configuration mode: no key is sent
    /// and the chip stays in configuration mode afterwards.
    fn attach(io: &'a dyn ConfigIo, port: u16) -> Option<Self> {
        Self::open(io, port, false)
    }
    fn open(io: &'a dyn ConfigIo, port: u16, keyed: bool) -> Option<Self> {
        let mut value = Self {
            io,
            port,
            keyed,
            ldn: None,
            options: None,
            finished: false,
        };
        if !value.enter_mode() {
            return None;
        }
        value.ldn = io.read(0x07);
        value.ldn?;
        Some(value)
    }
    fn enter_mode(&self) -> bool {
        if !self.keyed {
            return true;
        }
        self.io.port(self.port, 0x87) && self.io.port(self.port, 0x87)
    }
    fn unlock(&mut self) -> Option<()> {
        if !self.io.write(0x07, 0x0b) {
            return None;
        }
        let options = self.io.read(0x28)?;
        self.options = Some(options);
        if options & 0x10 != 0 && !self.io.write(0x28, options & !0x10) {
            return None;
        }
        Some(())
    }
    fn exit_mode(&self) -> bool {
        if !self.keyed {
            return true;
        }
        self.io.port(self.port, 0xaa)
    }
    fn finish(&mut self) -> bool {
        // Re-enter because hardware-monitor reads happen outside configuration mode.
        let mut ok = self.enter_mode();
        if let Some(options) = self.options {
            ok &= self.io.write(0x07, 0x0b);
            ok &= self.io.write(0x28, options);
        }
        if let Some(ldn) = self.ldn {
            ok &= self.io.write(0x07, ldn);
        }
        ok &= self.exit_mode();
        self.finished = ok;
        ok
    }
}
impl Drop for Config<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.finish();
        }
    }
}

struct Chip {
    module: Module,
    port: u16,
    base: u16,
    name: &'static str,
    fans: usize,
    seen: u8,
    strix_x670e: bool,
}

struct Readings {
    fans: Vec<Option<f32>>,
    metrics: Vec<BoardMetric>,
}

#[derive(Default)]
pub(super) struct Board {
    chip: Option<Chip>,
    attempted: bool,
    failed_at: Option<Instant>,
}
impl Board {
    pub fn sample(&mut self, frame: &mut CpuSensors) {
        // Detection is recorded on disk (`guard`) before the bus is waited
        // for; without the record it is not tried in this process.
        if !self.attempted && !guard::admit(Probe::SuperIo) {
            self.attempted = true;
        }
        let Some(_isa) = IsaGuard::acquire() else {
            return;
        };
        if self.chip.is_none() && !self.attempted {
            // The record was cleared if the bus was waited for too long:
            // recorded again with the next sample.
            if !guard::begin(Probe::SuperIo) {
                return;
            }
            self.attempted = true;
            self.chip = detect();
        }
        if self
            .failed_at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(30))
        {
            return;
        }
        let Some(chip) = &mut self.chip else { return };
        let Some(mut config) = Config::enter(&chip.module, chip.port) else {
            return;
        };
        if config.unlock().is_none() || !config.exit_mode() {
            return;
        }
        let readings = chip.read();
        if !config.finish() || readings.is_none() {
            self.failed_at = Some(Instant::now());
            return;
        }
        frame.board_sensor = Some(chip.name.into());
        let readings = readings.unwrap();
        frame.board_metrics = readings.metrics;
        for (index, rpm) in readings.fans.into_iter().enumerate() {
            let Some(rpm) = rpm else { continue };
            if rpm > 0.0 {
                chip.seen |= 1 << index;
            }
            if chip.seen & (1 << index) != 0 {
                frame.board_fans.push(CpuFanReading {
                    channel: index as u8,
                    rpm,
                });
            }
        }
        self.failed_at = None;
    }
}

fn detect() -> Option<Chip> {
    for (slot, port) in [(0, 0x2e), (1, 0x4e)] {
        let module = Module::open(BLOB).ok()?;
        if !module.call(b"ioctl_select_slot", &[slot], &mut []) {
            continue;
        }
        // An ITE chip already answering in configuration mode is attached
        // without a key and left in configuration mode; only Nuvoton profiles
        // are supported here, so it never gets an enter or exit sequence.
        if let Some((base, name, fans)) = detect_nuvoton(&module, port) {
            return Some(Chip {
                module,
                port,
                base,
                name,
                fans,
                seen: 0,
                strix_x670e: name == "NCT6799D" && board_profile(),
            });
        }
    }
    None
}

/// The monitoring base, name and fan count of a supported Nuvoton chip on
/// `port`. As Linux `it87` does, the ID is read before any key: a chip that
/// already answers is attached and stays in configuration mode; only one that
/// does not answer is sent the key and leaves configuration mode again.
fn detect_nuvoton(io: &dyn ConfigIo, port: u16) -> Option<(u16, &'static str, usize)> {
    let mut config = if left_in_configuration(io) {
        Config::attach(io, port)?
    } else {
        Config::enter(io, port)?
    };
    let result = (|| {
        let id = io.word(0x20)?;
        let (name, fans) = chip_profile(id)?;
        if !io.find_bars() || !io.write(0x07, 0x0b) {
            return None;
        }
        Some((base_address(io)?, name, fans))
    })();
    let restored = config.finish();
    drop(config);
    result.filter(|_| restored)
}

/// A monitoring base address read twice from configuration space: aligned to
/// its 8-port window and clear of the fixed and PCI configuration ports.
fn base_address(io: &dyn ConfigIo) -> Option<u16> {
    let base = io.word(0x60)?;
    let confirm = io.word(0x60)?;
    (base == confirm
        && (0x100..=0xfff0).contains(&base)
        && base & 7 == 0
        && !(0xcf8..=0xcff).contains(&base))
    .then_some(base)
}

fn chip_profile(id: u16) -> Option<(&'static str, usize)> {
    Some(match id {
        0xc560..=0xc56f => ("NCT6779D", 5),
        0xc803 => ("NCT6791D", 6),
        0xc911 => ("NCT6792D", 6),
        0xc913 => ("NCT6792DA", 6),
        0xd121 => ("NCT6793D", 6),
        0xd352 => ("NCT6795D", 6),
        0xd423 => ("NCT6796D", 6),
        0xd42a => ("NCT6796DR", 7),
        0xd451 => ("NCT6797D", 7),
        0xd42b => ("NCT6798D", 7),
        0xd802 => ("NCT6799D", 7),
        _ => return None,
    })
}

impl Chip {
    fn byte(&self, register: u16) -> Option<u8> {
        if !write_port(&self.module, self.base + 5, 0x4e)
            || !write_port(&self.module, self.base + 6, (register >> 8) as u8)
            || !write_port(&self.module, self.base + 5, register as u8)
        {
            return None;
        }
        read_port(&self.module, self.base + 6)
    }
    fn read(&self) -> Option<Readings> {
        // Preserve the bank selector for other cooperating monitor programs.
        if !write_port(&self.module, self.base + 5, 0x4e) {
            return None;
        }
        let bank = read_port(&self.module, self.base + 6)?;
        let result = (|| {
            if u16::from_be_bytes([self.byte(0x804f)?, self.byte(0x004f)?]) != 0x5ca3 {
                return None;
            }
            let mut fans = Vec::with_capacity(self.fans);
            for &register in &FAN_REGISTERS[..self.fans] {
                let high = self.byte(register)?;
                let low = self.byte(register + 1)?;
                fans.push(fan_rpm(high, low));
            }
            let metrics = if self.strix_x670e {
                board_metrics(|r| self.byte(r))
            } else {
                Vec::new()
            };
            Some(Readings { fans, metrics })
        })();
        if !write_port(&self.module, self.base + 5, 0x4e)
            || !write_port(&self.module, self.base + 6, bank)
        {
            return None;
        }
        result
    }
}

fn board_profile() -> bool {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let read = |name: PCWSTR| -> Option<String> {
        let mut data = [0u16; 256];
        let mut bytes = std::mem::size_of_val(&data) as u32;
        unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!(r"HARDWARE\DESCRIPTION\System\BIOS"),
                name,
                RRF_RT_REG_SZ,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        }
        .ok()
        .ok()?;
        let end = data.iter().position(|v| *v == 0)?;
        Some(String::from_utf16_lossy(&data[..end]))
    };
    matches_board(
        read(w!("BaseBoardManufacturer")).as_deref(),
        read(w!("BaseBoardProduct")).as_deref(),
    )
}

fn matches_board(vendor: Option<&str>, model: Option<&str>) -> bool {
    vendor.is_some_and(|v| v.trim().eq_ignore_ascii_case("ASUSTeK COMPUTER INC."))
        && model.is_some_and(|m| {
            m.trim()
                .eq_ignore_ascii_case("ROG STRIX X670E-A GAMING WIFI")
        })
}

// This board's divider network and temperature source identities are pinned
// in vendor/cpu-layouts/manifest.json. Vcore and termination are deliberately
// absent: the upstream board profile itself marks those mappings as wrong.
fn board_metrics(read: impl Fn(u16) -> Option<u8>) -> Vec<BoardMetric> {
    let mut values = Vec::new();
    for (kind, channel, factor) in [
        (Kind::Plus5Volts, 1, 5.),
        (Kind::AvccVolts, 2, 2.),
        (Kind::Plus3v3Volts, 3, 2.),
        (Kind::Plus12Volts, 4, 12.),
        (Kind::Standby3v3Volts, 7, 2.),
        (Kind::BatteryVolts, 8, 2.),
    ] {
        if kind == Kind::BatteryVolts && read(0x5d).is_none_or(|v| v & 1 == 0) {
            continue;
        }
        if let Some(raw) = read(0x480 + channel).filter(|v| *v > 0 && *v != 255) {
            values.push(BoardMetric {
                kind,
                value: f32::from(raw) * 0.008 * factor,
            });
        }
    }
    let mut temperatures = [None; 2];
    // Multiplexed temperature registers are identified by their source, never
    // by the slot number. Prefer their half-degree samples over integer fallbacks.
    for (register, half, bit, selector) in [
        (0x73, 0x74, 7, 0x100),
        (0x75, 0x76, 7, 0x200),
        (0x77, 0x78, 7, 0x300),
        (0x79, 0x7a, 7, 0x800),
        (0x7b, 0x7c, 7, 0x900),
        (0x7d, 0x7e, 7, 0xa00),
        (0x4a0, 0x49e, 6, 0xb00),
        (0x4a2, 0x4a1, 7, 0xc00),
    ] {
        let Some(source @ 1..=2) = read(selector).map(|v| v & 31) else {
            continue;
        };
        let value = read(register).zip(read(half)).and_then(|(raw, fraction)| {
            super::valid(
                f64::from(raw as i8) + f64::from((fraction >> bit) & 1) * 0.5,
                1.,
                125.,
            )
        });
        if temperatures[source as usize - 1].is_none() {
            temperatures[source as usize - 1] = value;
        }
    }
    for (index, kind, fallback) in [
        (0, Kind::MotherboardCelsius, 0x490),
        (1, Kind::VrmCelsius, 0x491),
    ] {
        let value = temperatures[index].or_else(|| {
            read(fallback).and_then(|raw| super::valid(f64::from(raw as i8), 1., 125.))
        });
        if let Some(value) = value {
            values.push(BoardMetric { kind, value });
        }
    }
    values
}

fn fan_rpm(high: u8, low: u8) -> Option<f32> {
    let count = (u16::from(high) << 5) | u16::from(low & 31);
    if count == 0 || count == 0x1fff {
        return Some(0.0);
    }
    super::valid(1_350_000.0 / f64::from(count), 0.0, 20000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeConfig {
        ldn: std::cell::Cell<u8>,
        options: std::cell::Cell<u8>,
        fail_options_read: bool,
        last_port: std::cell::Cell<u8>,
    }
    impl ConfigIo for FakeConfig {
        fn read(&self, register: u8) -> Option<u8> {
            match register {
                7 => Some(self.ldn.get()),
                0x28 if !self.fail_options_read => Some(self.options.get()),
                _ => None,
            }
        }
        fn write(&self, register: u8, value: u8) -> bool {
            match register {
                7 => self.ldn.set(value),
                0x28 => self.options.set(value),
                _ => panic!("unexpected config write"),
            }
            true
        }
        fn port(&self, port: u16, value: u8) -> bool {
            assert_eq!(port, 0x2e);
            assert!(matches!(value, 0x87 | 0xaa));
            self.last_port.set(value);
            true
        }
        fn word(&self, _: u8) -> Option<u16> {
            None
        }
        fn find_bars(&self) -> bool {
            true
        }
    }

    /// A Super I/O chip that records every port and configuration write. It
    /// answers in configuration space only in configuration mode, which two
    /// 0x87 bytes open and 0xaa closes.
    struct SuperIo {
        id: u16,
        configuring: std::cell::Cell<bool>,
        pending_87: std::cell::Cell<bool>,
        ldn: std::cell::Cell<u8>,
        log: std::cell::RefCell<Vec<(&'static str, u8, u8)>>,
    }
    impl SuperIo {
        fn new(id: u16, configuring: bool) -> Self {
            Self {
                id,
                configuring: std::cell::Cell::new(configuring),
                pending_87: std::cell::Cell::new(false),
                ldn: std::cell::Cell::new(2),
                log: std::cell::RefCell::default(),
            }
        }
        fn ports(&self) -> Vec<(u8, u8)> {
            self.log
                .borrow()
                .iter()
                .filter(|(kind, ..)| *kind == "port")
                .map(|&(_, port, value)| (port, value))
                .collect()
        }
    }
    impl ConfigIo for SuperIo {
        fn read(&self, register: u8) -> Option<u8> {
            if !self.configuring.get() {
                return Some(0xff);
            }
            match register {
                7 => Some(self.ldn.get()),
                _ => None,
            }
        }
        fn write(&self, register: u8, value: u8) -> bool {
            self.log.borrow_mut().push(("config", register, value));
            if self.configuring.get() && register == 7 {
                self.ldn.set(value);
            }
            true
        }
        fn port(&self, port: u16, value: u8) -> bool {
            self.log.borrow_mut().push(("port", port as u8, value));
            match value {
                0x87 => {
                    if self.pending_87.replace(false) {
                        self.configuring.set(true);
                    } else {
                        self.pending_87.set(true);
                    }
                }
                0xaa => {
                    self.configuring.set(false);
                    self.pending_87.set(false);
                }
                _ => {}
            }
            true
        }
        fn word(&self, register: u8) -> Option<u16> {
            Some(match (self.configuring.get(), register) {
                (true, 0x20) => self.id,
                (true, 0x60) => 0x290,
                _ => 0xffff,
            })
        }
        fn find_bars(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_chip_left_in_configuration_mode_gets_no_key_or_exit() {
        // IT8790E, IT8792E/IT8795E and early IT87952E answer without a key.
        for id in [0x8790, 0x8733, 0x8695] {
            let io = SuperIo::new(id, true);
            assert_eq!(detect_nuvoton(&io, 0x4e), None);
            assert!(io.ports().is_empty(), "{id:#x} {:?}", io.log.borrow());
            assert!(io.configuring.get());
            assert_eq!(io.ldn.get(), 2);
        }
    }

    #[test]
    fn only_ite_ids_count_as_left_in_configuration_mode() {
        for id in [0x8733, 0x8790, 0x8695, 0x8728, 0x8620] {
            assert!(ite_id(id), "{id:#x}");
        }
        for id in [0xffff, 0x0000, 0xd802, 0xc803] {
            assert!(!ite_id(id), "{id:#x}");
        }
    }

    #[test]
    fn a_closed_chip_is_entered_detected_and_left_again() {
        let io = SuperIo::new(0xc560, false);
        assert_eq!(detect_nuvoton(&io, 0x2e), Some((0x290, "NCT6779D", 5)));
        let ports = io.ports();
        assert_eq!(ports[..2], [(0x2e, 0x87), (0x2e, 0x87)]);
        assert_eq!(ports.last(), Some(&(0x2e, 0xaa)));
        assert!(!io.configuring.get());
        assert_eq!(io.ldn.get(), 2);
    }
    #[test]
    fn restores_monitor_access_latch_and_logical_device_on_success_and_failure() {
        for fail in [false, true] {
            let io = FakeConfig {
                ldn: 4.into(),
                options: 0xb5.into(),
                fail_options_read: fail,
                last_port: 0.into(),
            };
            {
                let mut config = Config::enter(&io, 0x2e).unwrap();
                assert_eq!(config.unlock().is_none(), fail);
                if !fail {
                    assert_eq!(io.options.get(), 0xa5);
                    assert!(config.exit_mode());
                }
            }
            assert_eq!(io.ldn.get(), 4);
            assert_eq!(io.options.get(), 0xb5);
            assert_eq!(io.last_port.get(), 0xaa);
        }
    }
    #[test]
    fn nuvoton_fan_counter_and_chip_ids_are_bounded() {
        assert_eq!(chip_profile(0xd802), Some(("NCT6799D", 7)));
        assert_eq!(chip_profile(0xd592), None);
        assert_eq!(fan_rpm((1125 >> 5) as u8, (1125 & 31) as u8), Some(1200.0));
        assert_eq!(fan_rpm(255, 255), Some(0.0));
        assert_eq!(fan_rpm(0, 0), Some(0.0));
        assert_eq!(fan_rpm(0, 1), None);
    }
    #[test]
    fn board_dividers_and_mux_sources_require_the_exact_profile() {
        assert!(matches_board(
            Some("ASUSTeK COMPUTER INC."),
            Some("ROG STRIX X670E-A GAMING WIFI")
        ));
        assert!(!matches_board(
            Some("ASUSTeK COMPUTER INC."),
            Some("ROG STRIX X670E-E GAMING WIFI")
        ));
        assert!(!matches_board(None, Some("ROG STRIX X670E-A GAMING WIFI")));
        let readings = board_metrics(|r| match r {
            0x481 | 0x484 => Some(125),
            0x483 | 0x488 => Some(200),
            0x5d => Some(0), // VBAT disabled must not be enabled as a side effect.
            0x100 => Some(2),
            0x73 => Some(48),
            0x74 => Some(128),
            0x490 => Some(35),
            0x491 => Some(70),
            _ => None,
        });
        let value = |kind| readings.iter().find(|m| m.kind == kind).map(|m| m.value);
        assert_eq!(value(Kind::Plus5Volts), Some(5.));
        assert_eq!(value(Kind::Plus12Volts), Some(12.));
        assert_eq!(value(Kind::BatteryVolts), None);
        assert_eq!(value(Kind::VrmCelsius), Some(48.5));
        assert_eq!(value(Kind::MotherboardCelsius), Some(35.));
        assert!(board_metrics(|_| Some(255)).is_empty());
    }
}
