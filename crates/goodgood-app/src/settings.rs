//! User settings that the native side needs before the UI loads (language,
//! theme, hotkey, close behavior, autostart, process rules, history recording,
//! updates and what a new version shows first, onboarding), persisted as JSON
//! in the app config dir.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use goodgood_core::i18n::Locale;
use goodgood_core::rules::ProcessRule;
use serde::{Deserialize, Serialize};

pub mod backup;
pub mod changed;
pub mod profiles;
pub mod transfer;

pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Escape";
/// Suggested combination for the optional foreground-kill hotkey; off until enabled.
pub const DEFAULT_KILL_HOTKEY: &str = "Ctrl+Alt+F4";
/// Suggested combinations for the optional audio actions; off until enabled.
pub const DEFAULT_MIC_MUTE_HOTKEY: &str = "Ctrl+Alt+KeyM";
pub const DEFAULT_NEXT_PLAYBACK_HOTKEY: &str = "Ctrl+Alt+F9";
pub const DEFAULT_NEXT_RECORDING_HOTKEY: &str = "Ctrl+Alt+F10";
/// The cadences on offer while minimized or in the tray, ms (Settings and the
/// onboarding offer the same list).
pub const BACKGROUND_INTERVALS: [u64; 6] = [500, 1000, 2000, 5000, 10_000, 30_000];
pub const DEFAULT_BACKGROUND_INTERVAL: u64 = 5000;

/// The UI language: a locale, or the Windows display language. Stored as the
/// tag; one this version does not know (from a newer GoodGood) reads as `System`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Language {
    #[default]
    System,
    Locale(Locale),
}

impl Language {
    pub fn resolve(self) -> Locale {
        match self {
            Language::System => Locale::system(),
            Language::Locale(locale) => locale,
        }
    }
}

impl From<String> for Language {
    fn from(tag: String) -> Self {
        Locale::from_tag(&tag).map_or(Language::System, Language::Locale)
    }
}

impl From<Language> for String {
    fn from(language: Language) -> Self {
        match language {
            Language::System => "system".into(),
            Language::Locale(locale) => locale.tag().into(),
        }
    }
}

/// The color theme: light, dark, or the Windows app mode. Stored as its name;
/// one this version does not know reads as `System`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl From<String> for Theme {
    fn from(name: String) -> Self {
        match name.as_str() {
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => Theme::System,
        }
    }
}

impl From<Theme> for String {
    fn from(theme: Theme) -> Self {
        match theme {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
        .into()
    }
}

/// What the tray icon shows: the app's icon, or the CPU load live as the
/// recent samples (`Load`), as the share of a hundred dots, or as a figure.
/// Stored as its name; one this version does not know reads as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TrayIcon {
    #[default]
    Logo,
    Load,
    Share,
    Number,
}

impl From<String> for TrayIcon {
    fn from(name: String) -> Self {
        match name.as_str() {
            "logo" => TrayIcon::Logo,
            "share" => TrayIcon::Share,
            "number" => TrayIcon::Number,
            "load" => TrayIcon::Load,
            _ => TrayIcon::default(),
        }
    }
}

impl From<TrayIcon> for String {
    fn from(icon: TrayIcon) -> Self {
        match icon {
            TrayIcon::Logo => "logo",
            TrayIcon::Load => "load",
            TrayIcon::Share => "share",
            TrayIcon::Number => "number",
        }
        .into()
    }
}

/// The reading a live tray icon shows. Stored as a monitor reading's text;
/// the old names `cpu`, `memory`, `gpu` and `network` read as the readings
/// they named, and one this version does not know reads as the CPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct TrayMetric {
    pub reading: Reading,
}

impl Default for TrayMetric {
    fn default() -> Self {
        Self::CPU
    }
}

impl TrayMetric {
    pub const CPU: Self = Self {
        reading: Reading {
            metric: Metric::Cpu,
            device: None,
            engine: None,
        },
    };
    pub const MEMORY: Self = Self {
        reading: Reading {
            metric: Metric::Memory,
            device: None,
            engine: None,
        },
    };
    pub const GPU: Self = Self {
        reading: Reading {
            metric: Metric::Gpu,
            device: None,
            engine: None,
        },
    };
    pub const NETWORK: Self = Self {
        reading: Reading {
            metric: Metric::Network,
            device: None,
            engine: None,
        },
    };

    pub fn key(&self) -> String {
        self.reading.text()
    }
}

impl From<String> for TrayMetric {
    fn from(name: String) -> Self {
        Reading::parse(&name)
            .map(|reading| Self { reading })
            .unwrap_or_default()
    }
}

impl From<TrayMetric> for String {
    fn from(metric: TrayMetric) -> String {
        metric.key()
    }
}

/// What a right click on the tray icon opens. Stored as its name; one this
/// version does not know reads as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TrayMenu {
    /// The quick panel: readings, the busiest processes and common actions.
    #[default]
    Panel,
    /// The system menu with the common actions only.
    Menu,
}

impl From<String> for TrayMenu {
    fn from(name: String) -> Self {
        match name.as_str() {
            "menu" => TrayMenu::Menu,
            _ => TrayMenu::Panel,
        }
    }
}

impl From<TrayMenu> for String {
    fn from(menu: TrayMenu) -> Self {
        match menu {
            TrayMenu::Panel => "panel",
            TrayMenu::Menu => "menu",
        }
        .into()
    }
}

/// A reading the desktop and taskbar monitors can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Metric {
    /// CPU load, percent.
    Cpu,
    CpuTemperature,
    /// The CPU's clock speed.
    CpuClock,
    /// The CPU package's power, or its cores' where there is no package figure.
    CpuPower,
    /// Memory in use, percent.
    Memory,
    /// Memory in use, bytes.
    MemoryUsed,
    Gpu,
    GpuTemperature,
    /// Dedicated GPU memory in use, percent.
    GpuMemory,
    GpuClock,
    GpuPower,
    GpuFan,
    /// Read and write rates of all disks.
    Disk,
    /// The busiest disk's active time.
    DiskActive,
    /// The hottest disk's temperature.
    DiskTemperature,
    /// Receive and send rates of all adapters.
    Network,
    /// The battery's charge.
    Battery,
    /// Time since Windows started.
    Uptime,
    /// The performance cores' mean load, percent.
    CpuPerformance,
    /// The highest clock among the performance cores, MHz.
    CpuPerformanceClock,
    /// The efficiency cores' mean load, percent.
    CpuEfficiency,
    /// The highest clock among the efficiency cores, MHz.
    CpuEfficiencyClock,
    /// The low-power efficiency cores' mean load, percent.
    CpuLowPower,
    /// The highest clock among the low-power efficiency cores, MHz.
    CpuLowPowerClock,
    /// One named GPU engine's utilization, percent.
    GpuEngine,
    /// The fullest mounted volume's used space, percent.
    VolumeUsage,
}

impl Metric {
    /// Every metric, in the order the components page offers them and the
    /// monitors show them: by device.
    pub const ALL: [Metric; 26] = [
        Metric::Cpu,
        Metric::CpuTemperature,
        Metric::CpuClock,
        Metric::CpuPower,
        Metric::CpuPerformance,
        Metric::CpuPerformanceClock,
        Metric::CpuEfficiency,
        Metric::CpuEfficiencyClock,
        Metric::CpuLowPower,
        Metric::CpuLowPowerClock,
        Metric::Memory,
        Metric::MemoryUsed,
        Metric::Gpu,
        Metric::GpuTemperature,
        Metric::GpuMemory,
        Metric::GpuClock,
        Metric::GpuPower,
        Metric::GpuFan,
        Metric::GpuEngine,
        Metric::Disk,
        Metric::DiskActive,
        Metric::DiskTemperature,
        Metric::VolumeUsage,
        Metric::Network,
        Metric::Battery,
        Metric::Uptime,
    ];
}

impl Metric {
    /// The metric reads one device of several when given one: a GPU, a
    /// disk or a network adapter.
    pub fn per_device(self) -> bool {
        matches!(
            self,
            Metric::Gpu
                | Metric::GpuTemperature
                | Metric::GpuMemory
                | Metric::GpuClock
                | Metric::GpuPower
                | Metric::GpuFan
                | Metric::GpuEngine
                | Metric::Disk
                | Metric::DiskActive
                | Metric::DiskTemperature
                | Metric::VolumeUsage
                | Metric::Network
        )
    }

    /// Its key in the locale catalogs, `cpuTemperature` say.
    pub fn key(self) -> &'static str {
        match self {
            Metric::Cpu => "cpu",
            Metric::CpuTemperature => "cpuTemperature",
            Metric::CpuClock => "cpuClock",
            Metric::CpuPower => "cpuPower",
            Metric::CpuPerformance => "cpuPerformance",
            Metric::CpuPerformanceClock => "cpuPerformanceClock",
            Metric::CpuEfficiency => "cpuEfficiency",
            Metric::CpuEfficiencyClock => "cpuEfficiencyClock",
            Metric::CpuLowPower => "cpuLowPower",
            Metric::CpuLowPowerClock => "cpuLowPowerClock",
            Metric::Memory => "memory",
            Metric::MemoryUsed => "memoryUsed",
            Metric::Gpu => "gpu",
            Metric::GpuTemperature => "gpuTemperature",
            Metric::GpuMemory => "gpuMemory",
            Metric::GpuClock => "gpuClock",
            Metric::GpuPower => "gpuPower",
            Metric::GpuFan => "gpuFan",
            Metric::GpuEngine => "gpuEngine",
            Metric::Disk => "disk",
            Metric::DiskActive => "diskActive",
            Metric::DiskTemperature => "diskTemperature",
            Metric::VolumeUsage => "volumeUsage",
            Metric::Network => "network",
            Metric::Battery => "battery",
            Metric::Uptime => "uptime",
        }
    }

    /// Its saved name, `cpuTemperature` say.
    pub fn name(self) -> String {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::String(name)) => name,
            _ => String::new(),
        }
    }
}

/// A reading a monitor shows: a metric, of one device or of the default
/// one. Without a device, GPU readings follow the GPU with the most
/// dedicated memory, disk and network rates add up every disk and adapter,
/// and a disk's active time and temperature are the busiest and the hottest
/// disk's. Saved as the metric's name, followed by `@` and the device's key
/// when it has one: `diskTemperature@disk:nvme|Samsung SSD 990 PRO 2TB|2000398934016`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reading {
    pub metric: Metric,
    /// The device's key, as the interface makes it from what the device
    /// reports (its model, its name), so that it outlasts restarts.
    pub device: Option<String>,
    /// The GPU engine a `GpuEngine` reading follows, by its driver name.
    pub engine: Option<String>,
}

impl From<Metric> for Reading {
    fn from(metric: Metric) -> Self {
        Self {
            metric,
            device: None,
            engine: None,
        }
    }
}

impl Reading {
    /// A reading as saved; none for a metric this version does not know. A
    /// device on a metric that reads none is left out. A GPU engine reading
    /// needs its adapter and engine: `gpuEngine@<adapter>|engine=<name>`.
    pub fn parse(text: &str) -> Option<Self> {
        let (name, rest) = match text.split_once('@') {
            Some((name, rest)) => (name, Some(rest)),
            None => (text, None),
        };
        let metric: Metric = serde_json::from_value(serde_json::Value::String(name.into())).ok()?;
        let (device, engine) = match rest {
            Some(rest) if metric == Metric::GpuEngine => match rest.rsplit_once("|engine=") {
                Some((device, engine)) if !device.is_empty() && !engine.is_empty() => {
                    (Some(device), Some(engine))
                }
                Some(_) => return None,
                None => (Some(rest), None),
            },
            Some(rest) => (Some(rest), None),
            None => (None, None),
        };
        let device = device
            .filter(|device| !device.is_empty() && metric.per_device())
            .map(str::to_owned);
        Some(Self {
            metric,
            device,
            engine: engine.map(str::to_owned),
        })
    }

    pub fn gpu_engine(device: impl Into<String>, engine: impl Into<String>) -> Self {
        Self {
            metric: Metric::GpuEngine,
            device: Some(device.into()),
            engine: Some(engine.into()),
        }
    }

    pub fn text(&self) -> String {
        match (&self.device, &self.engine) {
            (Some(device), Some(engine)) => {
                format!("{}@{device}|engine={engine}", self.metric.name())
            }
            (Some(device), None) => format!("{}@{device}", self.metric.name()),
            (None, _) => self.metric.name(),
        }
    }
}

impl Serialize for Reading {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text())
    }
}

impl<'de> Deserialize<'de> for Reading {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Reading::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown reading {text}")))
    }
}

/// A list of readings as saved: ones this version does not know (from a
/// newer GoodGood, or a hand edit) and repeats are left out, keeping the rest.
fn lenient_metrics<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Reading>, D::Error> {
    let mut readings = Vec::new();
    if let serde_json::Value::Array(names) = serde_json::Value::deserialize(d)? {
        for name in names {
            if let Some(reading) = name.as_str().and_then(Reading::parse)
                && !readings.contains(&reading)
            {
                readings.push(reading);
            }
        }
    }
    Ok(readings)
}

/// A colour chosen for one monitor reading; `Auto` keeps its device's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ReadingColor {
    #[default]
    Auto,
    Cpu,
    Memory,
    Gpu,
    Disk,
    Network,
    Battery,
    Plain,
}

impl From<String> for ReadingColor {
    fn from(name: String) -> Self {
        match name.as_str() {
            "cpu" => Self::Cpu,
            "memory" => Self::Memory,
            "gpu" => Self::Gpu,
            "disk" => Self::Disk,
            "network" => Self::Network,
            "battery" => Self::Battery,
            "plain" => Self::Plain,
            _ => Self::Auto,
        }
    }
}

impl From<ReadingColor> for String {
    fn from(color: ReadingColor) -> Self {
        match color {
            ReadingColor::Auto => "auto",
            ReadingColor::Cpu => "cpu",
            ReadingColor::Memory => "memory",
            ReadingColor::Gpu => "gpu",
            ReadingColor::Disk => "disk",
            ReadingColor::Network => "network",
            ReadingColor::Battery => "battery",
            ReadingColor::Plain => "plain",
        }
        .into()
    }
}

/// How a monitor reading's value lines up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ReadingAlign {
    #[default]
    Auto,
    Left,
    Right,
}

impl From<String> for ReadingAlign {
    fn from(name: String) -> Self {
        match name.as_str() {
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Auto,
        }
    }
}

impl From<ReadingAlign> for String {
    fn from(align: ReadingAlign) -> Self {
        match align {
            ReadingAlign::Auto => "auto",
            ReadingAlign::Left => "left",
            ReadingAlign::Right => "right",
        }
        .into()
    }
}

/// What one monitor reading shows beyond its default: a name, colour,
/// decimal places, alignment, used-of-total form and alert colouring.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReadingStyle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<ReadingColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<ReadingAlign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub combined: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert: Option<bool>,
}

impl ReadingStyle {
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.color.is_none()
            && self.decimals.is_none()
            && self.align.is_none()
            && self.combined.is_none()
            && self.alert.is_none()
    }

    /// Drops values this version cannot show (a negative or long name, too
    /// many decimal places, a hand edit), keeping the rest.
    pub fn sanitized(mut self) -> Self {
        if let Some(name) = self.name.take() {
            let name = name
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .collect::<String>();
            let clipped = name.chars().take(24).collect::<String>();
            if !clipped.is_empty() {
                self.name = Some(clipped);
            }
        }
        if self.decimals.is_some_and(|decimals| decimals > 3) {
            self.decimals = None;
        }
        self
    }
}

/// A `#rrggbb` colour as 0x00rrggbb; none for text that is not six
/// hexadecimal digits after `#`.
pub fn parse_hex_color(text: &str) -> Option<u32> {
    let hex = text.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// A colour as saved: lowercase `#rrggbb`, or none when unreadable.
pub fn normalize_hex_color(text: Option<String>) -> Option<String> {
    let color = parse_hex_color(&text?)?;
    Some(format!("#{:06x}", color & 0x00ff_ffff))
}

/// How the taskbar monitor keeps its text readable over the taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TaskbarContrast {
    /// The system taskbar brightness, with automatic outline only where it
    /// cannot be known.
    #[default]
    Auto,
    /// An outline and drop shadow around the text.
    Outline,
    /// A drop shadow under the text.
    Shadow,
    /// A rounded translucent plate behind the whole monitor.
    Scrim,
}

impl From<String> for TaskbarContrast {
    fn from(name: String) -> Self {
        match name.as_str() {
            "outline" => Self::Outline,
            "shadow" => Self::Shadow,
            "scrim" => Self::Scrim,
            _ => Self::Auto,
        }
    }
}

impl From<TaskbarContrast> for String {
    fn from(contrast: TaskbarContrast) -> Self {
        match contrast {
            TaskbarContrast::Auto => "auto",
            TaskbarContrast::Outline => "outline",
            TaskbarContrast::Shadow => "shadow",
            TaskbarContrast::Scrim => "scrim",
        }
        .into()
    }
}

/// The window opacities the desktop monitor offers, percent.
pub const MONITOR_OPACITIES: [u8; 5] = [100, 90, 80, 70, 60];

/// Saved reading styles: entries that no longer read are skipped, values
/// out of range fall back, and at most 64 readings keep a style.
fn lenient_styles<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, ReadingStyle>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let mut styles = BTreeMap::new();
    if let serde_json::Value::Object(map) = value {
        for (key, item) in map.into_iter().take(64) {
            if key.is_empty() || key.len() > 256 {
                continue;
            }
            if let Ok(style) = serde_json::from_value::<ReadingStyle>(item) {
                let style = style.sanitized();
                if !style.is_empty() {
                    styles.insert(key, style);
                }
            }
        }
    }
    Ok(styles)
}

/// The metric that ranks the top processes shown by the desktop monitor and
/// the tray hover card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TopProcessMetric {
    #[default]
    Cpu,
    Memory,
    Gpu,
    Disk,
    Network,
}

impl TopProcessMetric {
    pub const ALL: [Self; 5] = [
        Self::Cpu,
        Self::Memory,
        Self::Gpu,
        Self::Disk,
        Self::Network,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Gpu => "gpu",
            Self::Disk => "disk",
            Self::Network => "network",
        }
    }

    pub fn from_key(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|metric| metric.key() == name)
    }
}

/// Optional top-process summaries in the desktop monitor and the tray hover
/// card. Both share one metric.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TopProcesses {
    /// The desktop monitor lists the top processes.
    pub desktop: bool,
    /// The tray hover card lists the top processes.
    pub tray_card: bool,
    /// What the summaries rank processes by.
    pub metric: TopProcessMetric,
}

impl Default for TopProcesses {
    fn default() -> Self {
        Self {
            desktop: false,
            tray_card: false,
            metric: TopProcessMetric::Cpu,
        }
    }
}

/// The desktop monitor: a small window of live readings that stays on the
/// desktop outside the main window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DesktopMonitor {
    pub enabled: bool,
    /// What it shows, in this order.
    #[serde(deserialize_with = "lenient_metrics")]
    pub metrics: Vec<Reading>,
    /// It stays above other windows.
    pub topmost: bool,
    /// It cannot be dragged.
    pub locked: bool,
    /// Clicks pass through it to the windows below.
    pub click_through: bool,
    /// Hides while a full-screen app runs on the monitor that holds it.
    pub auto_hide_fullscreen: bool,
    /// Percent; one of `MONITOR_OPACITIES`.
    pub opacity: u8,
    /// Its top-left corner on the virtual screen, physical pixels; none
    /// until it was first moved (it then opens at the top right of the
    /// primary display).
    pub position: Option<[i32; 2]>,
    /// Per-reading display settings, keyed by the reading's saved text.
    #[serde(deserialize_with = "lenient_styles")]
    pub styles: BTreeMap<String, ReadingStyle>,
}

impl Default for DesktopMonitor {
    fn default() -> Self {
        Self {
            enabled: false,
            metrics: [
                Metric::Cpu,
                Metric::Memory,
                Metric::Gpu,
                Metric::Disk,
                Metric::Network,
            ]
            .map(Reading::from)
            .to_vec(),
            topmost: true,
            locked: false,
            click_through: false,
            auto_hide_fullscreen: false,
            opacity: 100,
            position: None,
            styles: BTreeMap::new(),
        }
    }
}

/// Where on the taskbar the taskbar monitor sits. Stored as its name; one
/// this version does not know reads as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TaskbarPlace {
    /// Beside the notification area.
    #[default]
    Tray,
    /// At the start of the taskbar; only on Windows 11 with the taskbar's
    /// buttons centred, beside the tray otherwise.
    Start,
}

impl From<String> for TaskbarPlace {
    fn from(name: String) -> Self {
        match name.as_str() {
            "start" => TaskbarPlace::Start,
            _ => TaskbarPlace::Tray,
        }
    }
}

impl From<TaskbarPlace> for String {
    fn from(place: TaskbarPlace) -> Self {
        match place {
            TaskbarPlace::Tray => "tray",
            TaskbarPlace::Start => "start",
        }
        .into()
    }
}

/// How the taskbar monitor shows its readings. Stored as its name; one
/// this version does not know reads as the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TaskbarStyle {
    /// Names and values in two rows.
    #[default]
    Labels,
    /// A tile per reading: its name and value over its recent curve.
    Curves,
    /// A rounded capsule per reading, marked with a dot in its device's
    /// colour, in one row.
    Capsules,
    /// A small name in its device's colour over a large figure.
    Figures,
}

impl From<String> for TaskbarStyle {
    fn from(name: String) -> Self {
        match name.as_str() {
            "curves" => TaskbarStyle::Curves,
            "capsules" => TaskbarStyle::Capsules,
            "figures" => TaskbarStyle::Figures,
            _ => TaskbarStyle::Labels,
        }
    }
}

impl From<TaskbarStyle> for String {
    fn from(style: TaskbarStyle) -> Self {
        match style {
            TaskbarStyle::Labels => "labels",
            TaskbarStyle::Curves => "curves",
            TaskbarStyle::Capsules => "capsules",
            TaskbarStyle::Figures => "figures",
        }
        .into()
    }
}

/// The taskbar monitor: live readings on the taskbar of the chosen display.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskbarMonitor {
    pub enabled: bool,
    /// What it shows, in this order.
    #[serde(deserialize_with = "lenient_metrics")]
    pub metrics: Vec<Reading>,
    pub place: TaskbarPlace,
    pub style: TaskbarStyle,
    /// The display whose taskbar holds it: empty (or `primary`) for the
    /// primary display, or a display device name such as `\\.\DISPLAY2`.
    pub monitor: String,
    /// How it keeps its text readable over the taskbar.
    pub contrast: TaskbarContrast,
    /// Text colour as `#rrggbb`; none uses the taskbar's polarity.
    pub text_color: Option<String>,
    /// Plate colour as `#rrggbb` for the translucent backdrop; none follows
    /// the taskbar's polarity.
    pub background_color: Option<String>,
    /// The plate's opacity, percent (0 disables it).
    pub background_opacity: u8,
    /// Per-reading display settings, keyed by the reading's saved text.
    #[serde(deserialize_with = "lenient_styles")]
    pub styles: BTreeMap<String, ReadingStyle>,
}

impl Default for TaskbarMonitor {
    fn default() -> Self {
        Self {
            enabled: false,
            metrics: [Metric::Cpu, Metric::Memory, Metric::Network]
                .map(Reading::from)
                .to_vec(),
            place: TaskbarPlace::default(),
            style: TaskbarStyle::default(),
            monitor: String::new(),
            contrast: TaskbarContrast::default(),
            text_color: None,
            background_color: None,
            background_opacity: 40,
            styles: BTreeMap::new(),
        }
    }
}

/// A monitor's settings as saved, or its defaults when they do not read
/// (a hand edit), keeping the other settings.
fn lenient_monitor<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

/// Reads the top-process settings field by field, so one hand-edited bad
/// value does not discard the others.
fn lenient_top_processes<'de, D>(d: D) -> Result<TopProcesses, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(d)?;
    let mut top = TopProcesses::default();
    if let Some(object) = value.as_object() {
        if let Some(on) = object.get("desktop").and_then(serde_json::Value::as_bool) {
            top.desktop = on;
        }
        if let Some(on) = object.get("trayCard").and_then(serde_json::Value::as_bool) {
            top.tray_card = on;
        }
        if let Some(metric) = object
            .get("metric")
            .and_then(serde_json::Value::as_str)
            .and_then(TopProcessMetric::from_key)
        {
            top.metric = metric;
        }
    }
    Ok(top)
}

/// Which releases count as updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    /// Prereleases as well as stable releases.
    Beta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub language: Language,
    pub theme: Theme,
    /// The onboarding version last completed or skipped; 0 before the first.
    /// The UI owns the numbering (`onboardingVersion` in resources/desktop.json).
    pub onboarding: u32,
    /// The version whose first start has been dealt with: its changes shown
    /// or announced, or nothing to show (a fresh install). Empty until a
    /// version that records it has run.
    pub seen_version: String,
    /// Closing the window keeps GoodGood running in the tray.
    pub close_to_tray: bool,
    /// What the tray icon shows.
    pub tray_icon: TrayIcon,
    /// The metric a live tray icon shows.
    pub tray_metric: TrayMetric,
    /// Hovering the tray icon shows a card of live readings; off, the
    /// system tooltip shows them.
    pub tray_card: bool,
    /// What a right click on the tray icon opens.
    pub tray_menu: TrayMenu,
    /// How often to sample while the window is minimized, ms; one of
    /// `BACKGROUND_INTERVALS`.
    pub minimized_interval: u64,
    /// How often to sample while GoodGood is in the tray, ms.
    pub tray_interval: u64,
    #[serde(deserialize_with = "lenient_monitor")]
    pub desktop_monitor: DesktopMonitor,
    /// Optional top-process summaries for the desktop monitor and the tray
    /// hover card.
    #[serde(deserialize_with = "lenient_top_processes")]
    pub top_processes: TopProcesses,
    #[serde(deserialize_with = "lenient_monitor")]
    pub taskbar_monitor: TaskbarMonitor,
    /// Sustained resource threshold alerts and their session history.
    #[serde(deserialize_with = "lenient_alerts")]
    pub alerts: goodgood_core::alerts::AlertsSettings,
    /// Caution and danger limits shared by the table heat, the tray icon,
    /// alerts and chart threshold lines.
    #[serde(deserialize_with = "lenient_thresholds")]
    pub thresholds: goodgood_core::thresholds::UsageThresholds,
    /// Global shortcut that shows/hides the window, e.g. `Ctrl+Alt+Escape`
    /// (see hotkey.rs); empty disables it.
    #[serde(deserialize_with = "lenient_hotkey")]
    pub hotkey: String,
    /// Whether `hotkey` is registered; turning it off keeps the combination.
    pub hotkey_enabled: bool,
    /// Optional global shortcut that terminates the foreground app; off by default.
    #[serde(deserialize_with = "lenient_kill_hotkey")]
    pub kill_hotkey: String,
    /// Whether `kill_hotkey` is registered; turning it off keeps the combination.
    pub kill_hotkey_enabled: bool,
    /// Optional global shortcut that mutes or restores every microphone.
    #[serde(deserialize_with = "lenient_mic_mute_hotkey")]
    pub mic_mute_hotkey: String,
    /// Whether `mic_mute_hotkey` is registered.
    pub mic_mute_hotkey_enabled: bool,
    /// Optional global shortcut that cycles the default playback device.
    #[serde(deserialize_with = "lenient_next_playback_hotkey")]
    pub next_playback_hotkey: String,
    /// Whether `next_playback_hotkey` is registered.
    pub next_playback_hotkey_enabled: bool,
    /// Optional global shortcut that cycles the default recording device.
    #[serde(deserialize_with = "lenient_next_recording_hotkey")]
    pub next_recording_hotkey: String,
    /// Whether `next_recording_hotkey` is registered.
    pub next_recording_hotkey_enabled: bool,
    /// Priority and efficiency mode rules, applied as programs start.
    pub rules: Vec<ProcessRule>,
    /// Record history for the history page.
    pub history: bool,
    /// Opt-in CPU sensors; an explicit enable action prepares PawnIO if needed.
    pub kernel_sensors: bool,
    /// Check for updates in the background.
    pub update_check: bool,
    /// Install a downloaded update when GoodGood exits.
    pub update_auto_install: bool,
    pub update_channel: UpdateChannel,
    /// Show what a new version changed on its first start; off, a notice
    /// says it was updated instead.
    pub whats_new: bool,
    /// Draw the interface with the graphics card; off, the system's software
    /// rasterizer draws it on the processor.
    pub hardware_acceleration: bool,
    /// Hosts the traffic diagnosis groups as known services.
    #[serde(deserialize_with = "lenient_string_list")]
    pub traffic_known_services: Vec<String>,
    /// Capture scope: `all` hosts or only the target host list.
    pub traffic_scope_mode: crate::traffic::ScopeMode,
    /// Hosts captured when `traffic_scope_mode` is `targeted`.
    #[serde(deserialize_with = "lenient_string_list")]
    pub traffic_target_hosts: Vec<String>,
    /// Hosts whose TLS is tunneled without decryption (takes precedence over
    /// the target list).
    #[serde(deserialize_with = "lenient_string_list")]
    pub traffic_bypass_hosts: Vec<String>,
    /// Raw traffic diagnosis rules, parsed leniently when a capture is diagnosed.
    #[serde(deserialize_with = "lenient_object_list")]
    pub traffic_rules: Vec<serde_json::Value>,
    /// Raw proxy breakpoint rules, applied when the proxy starts or they are saved.
    #[serde(deserialize_with = "lenient_object_list")]
    pub traffic_breakpoints: Vec<serde_json::Value>,
    /// Raw rewrite rule groups, applied when the proxy starts or they are saved.
    #[serde(deserialize_with = "lenient_object_list")]
    pub traffic_rewrites: Vec<serde_json::Value>,
    /// Accepted p95 increase in milliseconds for baseline comparison.
    pub traffic_baseline_latency_ms: u64,
    /// Accepted p95 increase in percent for baseline comparison.
    pub traffic_baseline_latency_percent: u64,
    /// Accepted error-rate increase in percent for baseline comparison.
    pub traffic_baseline_error_rate_percent: u64,
    /// Number of captured exchanges kept in memory (100–10,000).
    pub traffic_capture_limit: u64,
    /// Clear previous records when the proxy starts.
    pub traffic_clear_on_start: bool,
    /// Named configuration profiles and the built-in presets.
    #[serde(deserialize_with = "profiles::lenient_profiles")]
    pub profiles: Vec<profiles::Profile>,
    /// The profile currently applied to the profile-managed settings.
    pub active_profile: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::default(),
            theme: Theme::default(),
            onboarding: 0,
            seen_version: String::new(),
            close_to_tray: true,
            tray_icon: TrayIcon::default(),
            tray_metric: TrayMetric::default(),
            tray_card: true,
            tray_menu: TrayMenu::default(),
            minimized_interval: DEFAULT_BACKGROUND_INTERVAL,
            tray_interval: DEFAULT_BACKGROUND_INTERVAL,
            desktop_monitor: DesktopMonitor::default(),
            top_processes: TopProcesses::default(),
            taskbar_monitor: TaskbarMonitor::default(),
            alerts: goodgood_core::alerts::AlertsSettings::default(),
            thresholds: goodgood_core::thresholds::UsageThresholds::default(),
            hotkey: DEFAULT_HOTKEY.into(),
            hotkey_enabled: true,
            kill_hotkey: DEFAULT_KILL_HOTKEY.into(),
            kill_hotkey_enabled: false,
            mic_mute_hotkey: DEFAULT_MIC_MUTE_HOTKEY.into(),
            mic_mute_hotkey_enabled: false,
            next_playback_hotkey: DEFAULT_NEXT_PLAYBACK_HOTKEY.into(),
            next_playback_hotkey_enabled: false,
            next_recording_hotkey: DEFAULT_NEXT_RECORDING_HOTKEY.into(),
            next_recording_hotkey_enabled: false,
            rules: Vec::new(),
            history: true,
            kernel_sensors: false,
            update_check: true,
            update_auto_install: true,
            update_channel: UpdateChannel::default(),
            whats_new: true,
            hardware_acceleration: true,
            traffic_known_services: Vec::new(),
            traffic_scope_mode: crate::traffic::ScopeMode::All,
            traffic_target_hosts: Vec::new(),
            traffic_bypass_hosts: Vec::new(),
            traffic_rules: Vec::new(),
            traffic_breakpoints: Vec::new(),
            traffic_rewrites: Vec::new(),
            traffic_baseline_latency_ms: crate::traffic::DEFAULT_LATENCY_MS,
            traffic_baseline_latency_percent: crate::traffic::DEFAULT_LATENCY_PERCENT as u64,
            traffic_baseline_error_rate_percent: (crate::traffic::DEFAULT_ERROR_RATE * 100.).round()
                as u64,
            traffic_capture_limit: crate::traffic::CAPTURE_DEFAULT as u64,
            traffic_clear_on_start: false,
            profiles: profiles::builtin_presets(),
            active_profile: profiles::DEFAULT_ACTIVE.into(),
        }
    }
}

impl Settings {
    /// Brings settings saved by an older version up to date, in memory; they
    /// are written back with the next change.
    pub(super) fn migrate(&mut self) {
        // The hotkey used to be turned off by clearing it.
        if self.hotkey.is_empty() {
            self.hotkey = DEFAULT_HOTKEY.into();
            self.hotkey_enabled = false;
        }
        if self.kill_hotkey.is_empty() {
            self.kill_hotkey = DEFAULT_KILL_HOTKEY.into();
            self.kill_hotkey_enabled = false;
        }
        for (hotkey, default, enabled) in [
            (
                &mut self.mic_mute_hotkey,
                DEFAULT_MIC_MUTE_HOTKEY,
                &mut self.mic_mute_hotkey_enabled,
            ),
            (
                &mut self.next_playback_hotkey,
                DEFAULT_NEXT_PLAYBACK_HOTKEY,
                &mut self.next_playback_hotkey_enabled,
            ),
            (
                &mut self.next_recording_hotkey,
                DEFAULT_NEXT_RECORDING_HOTKEY,
                &mut self.next_recording_hotkey_enabled,
            ),
        ] {
            if hotkey.is_empty() {
                *hotkey = default.into();
                *enabled = false;
            }
        }
        // A hand edit to an interval on offer nowhere.
        for ms in [&mut self.minimized_interval, &mut self.tray_interval] {
            if !BACKGROUND_INTERVALS.contains(ms) {
                *ms = DEFAULT_BACKGROUND_INTERVAL;
            }
        }
        if !MONITOR_OPACITIES.contains(&self.desktop_monitor.opacity) {
            self.desktop_monitor.opacity = 100;
        }
        for monitor in [
            &mut self.desktop_monitor.styles,
            &mut self.taskbar_monitor.styles,
        ] {
            for style in monitor.values_mut() {
                let sanitized = std::mem::take(style).sanitized();
                *style = sanitized;
            }
            monitor.retain(|_, style| !style.is_empty());
        }
        self.taskbar_monitor.text_color =
            normalize_hex_color(self.taskbar_monitor.text_color.take());
        self.taskbar_monitor.background_color =
            normalize_hex_color(self.taskbar_monitor.background_color.take());
        self.taskbar_monitor.background_opacity = self.taskbar_monitor.background_opacity.min(100);
        self.alerts = std::mem::take(&mut self.alerts).sanitized();
        self.thresholds = std::mem::take(&mut self.thresholds).sanitized();
        // Settings written before the shared thresholds keep a custom usage
        // alert threshold by carrying it into the new limit.
        let defaults = goodgood_core::thresholds::UsageThresholds::default();
        for (metric, resource) in goodgood_core::alerts::usage_bindings() {
            let default_limit = defaults.limits(resource).danger;
            let current_limit = self.thresholds.limits(resource).danger;
            if let Some(rule) = self.alerts.rule(metric)
                && (current_limit - default_limit).abs() < 1e-9
                && (rule.threshold - current_limit).abs() > 1e-9
            {
                let threshold = rule.threshold;
                self.thresholds.limits_mut(resource).danger = threshold;
            }
        }
        self.thresholds = std::mem::take(&mut self.thresholds).sanitized();
        self.thresholds.apply_to_alerts(&mut self.alerts);
        let mut seen = std::collections::BTreeSet::new();
        self.traffic_known_services = self
            .traffic_known_services
            .drain(..)
            .filter_map(|host| {
                let host = host.trim().to_ascii_lowercase();
                (!host.is_empty() && host.len() <= 253 && seen.insert(host.clone())).then_some(host)
            })
            .take(200)
            .collect();
        self.traffic_target_hosts =
            crate::traffic::scope::normalize_hosts(self.traffic_target_hosts.drain(..));
        self.traffic_bypass_hosts =
            crate::traffic::scope::normalize_hosts(self.traffic_bypass_hosts.drain(..));
        self.traffic_rules.truncate(crate::traffic::MAX_RULES);
        self.traffic_breakpoints
            .truncate(crate::traffic::MAX_BREAKPOINT_RULES);
        self.traffic_rewrites
            .truncate(crate::traffic::MAX_REWRITE_GROUPS);
        self.traffic_baseline_latency_ms = self.traffic_baseline_latency_ms.min(600_000);
        self.traffic_baseline_latency_percent = self.traffic_baseline_latency_percent.min(10_000);
        self.traffic_baseline_error_rate_percent =
            self.traffic_baseline_error_rate_percent.min(100);
        self.traffic_capture_limit = self.traffic_capture_limit.clamp(
            crate::traffic::CAPTURE_MIN as u64,
            crate::traffic::CAPTURE_MAX as u64,
        );
        profiles::migrate_profiles(self);
    }

    /// The sampler's cadences while minimized and while in the tray.
    pub fn background_intervals(&self) -> crate::sampler::Control {
        crate::sampler::Control::SetBackgroundIntervals {
            minimized: Duration::from_millis(self.minimized_interval),
            tray: Duration::from_millis(self.tray_interval),
        }
    }
}

/// A hotkey that is not text (a hand edit) reads as the default instead of
/// sending every other setting back to its default too.
fn lenient_hotkey<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(hotkey) => hotkey,
        _ => DEFAULT_HOTKEY.into(),
    })
}

fn lenient_kill_hotkey<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(hotkey) => hotkey,
        _ => DEFAULT_KILL_HOTKEY.into(),
    })
}

fn lenient_extra_hotkey<'de, D: serde::Deserializer<'de>>(
    d: D,
    default: &'static str,
) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(hotkey) => hotkey,
        _ => default.into(),
    })
}

fn lenient_mic_mute_hotkey<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    lenient_extra_hotkey(d, DEFAULT_MIC_MUTE_HOTKEY)
}

fn lenient_next_playback_hotkey<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<String, D::Error> {
    lenient_extra_hotkey(d, DEFAULT_NEXT_PLAYBACK_HOTKEY)
}

fn lenient_next_recording_hotkey<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<String, D::Error> {
    lenient_extra_hotkey(d, DEFAULT_NEXT_RECORDING_HOTKEY)
}

fn lenient_alerts<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<goodgood_core::alerts::AlertsSettings, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(goodgood_core::alerts::AlertsSettings::from_value(value))
}

fn lenient_string_list<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Array(values) => values
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    })
}

fn lenient_object_list<'de, D>(d: D) -> Result<Vec<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Array(values) => values
            .into_iter()
            .filter(|value| value.is_object())
            .collect(),
        _ => Vec::new(),
    })
}

fn lenient_thresholds<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<goodgood_core::thresholds::UsageThresholds, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(goodgood_core::thresholds::UsageThresholds::from_value(
        value,
    ))
}

/// What the settings page shows: stored settings plus live state.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView<E> {
    #[serde(flatten)]
    pub settings: Settings,
    pub autostart: bool,
    /// The Explorer file menu entry is registered for this user.
    pub explorer_menu: bool,
    /// This OS is a Windows 10/11 client where the entry can be registered.
    pub explorer_menu_supported: bool,
    /// Why the hotkey is not active (e.g. taken by another app).
    pub hotkey_error: Option<E>,
    pub default_hotkey: &'static str,
    pub kill_hotkey_error: Option<E>,
    pub default_kill_hotkey: &'static str,
    pub mic_mute_hotkey_error: Option<E>,
    pub default_mic_mute_hotkey: &'static str,
    pub next_playback_hotkey_error: Option<E>,
    pub default_next_playback_hotkey: &'static str,
    pub next_recording_hotkey_error: Option<E>,
    pub default_next_recording_hotkey: &'static str,
}

pub struct SettingsStore {
    path: PathBuf,
    pub current: Mutex<Settings>,
}

impl SettingsStore {
    pub fn load(path: PathBuf) -> Self {
        Self::load_with(path, true)
    }

    /// Reads settings without moving a damaged file aside, for callers that
    /// only read the configuration.
    pub fn load_read_only(path: PathBuf) -> Self {
        Self::load_with(path, false)
    }

    fn load_with(path: PathBuf, preserve_invalid: bool) -> Self {
        let mut current = read(&path, preserve_invalid).unwrap_or_default();
        current.migrate();
        Self {
            path,
            current: Mutex::new(current),
        }
    }

    pub fn get(&self) -> Settings {
        self.current.lock().unwrap().clone()
    }

    pub fn update(&self, f: impl FnOnce(&mut Settings)) -> std::io::Result<Settings> {
        let mut s = self.current.lock().unwrap();
        let mut next = s.clone();
        f(&mut next);
        next.sync_active_profile();
        write(&self.path, &serde_json::to_vec_pretty(&next)?)?;
        *s = next;
        Ok(s.clone())
    }
}

/// The saved settings; None means defaults. Whatever stands in the way is
/// logged by kind, never by content: settings lost across a restart can then
/// be told apart (no file, an empty or zeroed one, one that does not parse).
/// When `preserve_invalid` is set, a file that does not parse is kept as
/// `settings.json.bad`, since the next change would overwrite it.
fn read(path: &Path, preserve_invalid: bool) -> Option<Settings> {
    let mut retries = 3;
    let bytes = loop {
        match std::fs::read(path) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                log::info!("settings: none saved, using defaults");
                return None;
            }
            // Another program (a virus scanner, say) may hold it for a moment;
            // defaults now would overwrite it with the next change.
            Err(_) if retries > 0 => {
                retries -= 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                log::warn!(
                    "settings: not read ({}), path={}, using defaults",
                    goodgood_core::diagnostics::io(&e),
                    goodgood_core::diagnostics::path(path)
                );
                return None;
            }
        }
    };
    match serde_json::from_slice::<Settings>(&bytes) {
        Ok(settings) => {
            log::info!("settings: loaded (onboarding {})", settings.onboarding);
            Some(settings)
        }
        Err(e) => {
            let kind = if bytes.is_empty() {
                "empty"
            } else if bytes.iter().all(|&b| b == 0) {
                "all zero bytes"
            } else {
                "not valid"
            };
            log::warn!(
                "settings: {} bytes, {kind} ({:?} error at line {}, column {}), path={}, using defaults",
                bytes.len(),
                e.classify(),
                e.line(),
                e.column(),
                goodgood_core::diagnostics::path(path)
            );
            if preserve_invalid
                && let Err(error) = std::fs::rename(path, path.with_extension("json.bad"))
            {
                goodgood_core::diagnostics::warn(
                    "preserve invalid settings",
                    format!(
                        "{}; source={}; destination={}",
                        goodgood_core::diagnostics::io(&error),
                        goodgood_core::diagnostics::path(path),
                        goodgood_core::diagnostics::path(&path.with_extension("json.bad"))
                    ),
                );
            }
            None
        }
    }
}

/// Writes through a temporary file that reaches the disk before it replaces
/// the old one, so a crash, a forced restart or a power cut leaves the old
/// settings or the new ones, never an empty or cut-off file.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut stage = "create settings directory";
    let result = write_with_stage(path, bytes, &mut stage);
    if let Err(error) = &result {
        goodgood_core::diagnostics::warn(
            stage,
            format!(
                "{}; path={}",
                goodgood_core::diagnostics::io(error),
                goodgood_core::diagnostics::path(path)
            ),
        );
    }
    result
}

fn write_with_stage(path: &Path, bytes: &[u8], stage: &mut &'static str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension("json.partial");
    *stage = "create temporary settings file";
    let result = std::fs::File::create(&partial)
        .and_then(|mut file| {
            *stage = "write temporary settings file";
            file.write_all(bytes)?;
            *stage = "flush settings file";
            file.sync_all()
        })
        .and_then(|_| {
            *stage = "replace settings file";
            std::fs::rename(&partial, path)
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Card descriptions stay short enough for one line in their cells; the
    /// extra details live in tooltips.
    #[test]
    fn settings_card_descriptions_fit_their_limits() {
        use serde_json::Value;
        const CATALOGS: [(&str, &str, usize); 7] = [
            (
                "ko-KR",
                include_str!("../../../locales/ko-KR/settings.json"),
                45,
            ),
            (
                "en-US",
                include_str!("../../../locales/en-US/settings.json"),
                90,
            ),
            (
                "es-ES",
                include_str!("../../../locales/es-ES/settings.json"),
                110,
            ),
            (
                "de-DE",
                include_str!("../../../locales/de-DE/settings.json"),
                110,
            ),
            (
                "ja-JP",
                include_str!("../../../locales/ja-JP/settings.json"),
                110,
            ),
            (
                "fr-FR",
                include_str!("../../../locales/fr-FR/settings.json"),
                110,
            ),
            (
                "ru-RU",
                include_str!("../../../locales/ru-RU/settings.json"),
                110,
            ),
        ];
        const CARD_KEYS: [&str; 47] = [
            "vitals.desc",
            "visibility.desc",
            "userGroups.desc",
            "holdOrder.desc",
            "containers.desc",
            "audit.desc",
            "logs.desc",
            "language.desc",
            "theme.desc",
            "navigation.desc",
            "startup.autostart.desc",
            "startup.startPage.desc",
            "startup.trayPage.desc",
            "startup.closeToTray.desc",
            "explorerMenu.desc",
            "shortcuts.desc",
            "hotkey.desc",
            "hotkey.micMute.desc",
            "hotkey.nextPlayback.desc",
            "hotkey.nextRecording.desc",
            "privilege.desc",
            "privilege.statusDesc",
            "taskManager.desc",
            "motion.window.desc",
            "motion.ui.desc",
            "motion.chart.desc",
            "motion.acceleration.desc",
            "data.intervalDesc",
            "data.minimized.desc",
            "data.tray.desc",
            "data.releaseHidden.desc",
            "data.netUnit.desc",
            "data.history.on",
            "data.history.off",
            "rules.desc",
            "rules.dialog.desc",
            "rules.preview.desc",
            "rules.events.desc",
            "update.auto.desc",
            "update.whatsNew.desc",
            "update.channel.desc",
            "update.star.desc",
            "sensors.desc",
            "administrator.desc",
            "appearance.scaleDesc",
            "appearance.fontDesc",
            "importExport.desc",
        ];
        let value_at = |node: &Value, path: &str| -> Option<Value> {
            let mut current = node;
            for part in path.split('.') {
                current = current.get(part)?;
            }
            Some(current.clone())
        };
        let mut errors = vec![];
        for (locale, source, cap) in CATALOGS {
            let data: Value = serde_json::from_str(source).unwrap();
            for key in CARD_KEYS {
                let Some(Value::String(text)) = value_at(&data, key) else {
                    errors.push(format!("{locale} {key} missing"));
                    continue;
                };
                if text.chars().count() > cap {
                    errors.push(format!(
                        "{locale} {key}: {} chars > {cap}",
                        text.chars().count()
                    ));
                }
            }
            if !matches!(value_at(&data, "info"), Some(Value::String(_))) {
                errors.push(format!("{locale} info missing"));
            }
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    #[test]
    fn failed_save_does_not_enable_kernel_sensors_in_memory() {
        let id = unsafe { windows::Win32::System::Com::CoCreateGuid() }.unwrap();
        let directory = std::env::temp_dir().join(format!("goodgood-settings-{id:?}"));
        std::fs::create_dir(&directory).unwrap();
        let store = SettingsStore {
            path: directory.clone(),
            current: Mutex::new(Settings::default()),
        };
        assert!(
            store
                .update(|settings| settings.kernel_sensors = true)
                .is_err()
        );
        assert!(!store.get().kernel_sensors);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn removed_proxy_settings_are_ignored_on_load() {
        let settings: Settings = serde_json::from_str(
            r#"{"updateRoute": "proxy", "updateProxy": "https://gh-proxy.com/", "updateCheck": false, "updateChannel": "beta"}"#,
        )
        .unwrap();
        assert!(!settings.update_check);
        assert_eq!(settings.update_channel, UpdateChannel::Beta);
        let saved = serde_json::to_value(&settings).unwrap();
        assert!(saved.get("updateRoute").is_none());
        assert!(saved.get("updateProxy").is_none());
    }

    #[test]
    fn a_cleared_hotkey_reads_as_turned_off() {
        let mut settings: Settings = serde_json::from_str(r#"{"hotkey": ""}"#).unwrap();
        settings.migrate();
        assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
        assert!(!settings.hotkey_enabled);

        let mut settings: Settings =
            serde_json::from_str(r#"{"hotkey": "Ctrl+Alt+KeyK"}"#).unwrap();
        settings.migrate();
        assert_eq!(settings.hotkey, "Ctrl+Alt+KeyK");
        assert!(settings.hotkey_enabled);
    }

    #[test]
    fn tray_choices_round_trip_and_unknown_names_read_as_defaults() {
        // Settings saved before the tray choices existed.
        let settings: Settings = serde_json::from_str(r#"{"closeToTray": false}"#).unwrap();
        assert_eq!(settings.tray_icon, TrayIcon::default());
        assert_eq!(settings.tray_metric, TrayMetric::CPU);
        assert!(settings.tray_card);
        assert_eq!(settings.tray_menu, TrayMenu::Panel);
        // Names from a newer version keep the other settings.
        let settings: Settings = serde_json::from_str(
            r#"{"trayIcon": "sparkline", "trayMenu": "wheel", "closeToTray": false}"#,
        )
        .unwrap();
        assert_eq!(settings.tray_icon, TrayIcon::default());
        assert_eq!(settings.tray_menu, TrayMenu::Panel);
        assert!(!settings.close_to_tray);
        for icon in [
            TrayIcon::Logo,
            TrayIcon::Load,
            TrayIcon::Share,
            TrayIcon::Number,
        ] {
            for metric in [
                TrayMetric::CPU,
                TrayMetric::MEMORY,
                TrayMetric::GPU,
                TrayMetric::NETWORK,
            ] {
                for menu in [TrayMenu::Panel, TrayMenu::Menu] {
                    let saved = Settings {
                        tray_icon: icon,
                        tray_metric: metric.clone(),
                        tray_card: false,
                        tray_menu: menu,
                        ..Settings::default()
                    };
                    let read: Settings =
                        serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
                    assert_eq!(
                        (
                            read.tray_icon,
                            read.tray_metric,
                            read.tray_card,
                            read.tray_menu
                        ),
                        (icon, metric.clone(), false, menu)
                    );
                }
            }
        }
    }

    #[test]
    fn monitors_start_off_and_keep_what_they_know() {
        // Settings saved before the monitors existed.
        let old: Settings = serde_json::from_str(r#"{"closeToTray": false}"#).unwrap();
        assert_eq!(old.desktop_monitor, DesktopMonitor::default());
        assert_eq!(old.taskbar_monitor, TaskbarMonitor::default());
        assert!(!old.desktop_monitor.enabled && !old.taskbar_monitor.enabled);
        // Unknown and repeated metrics drop out; an unknown place reads as
        // the tray; the rest of the monitor stays.
        let newer: Settings = serde_json::from_str(
            r#"{"desktopMonitor": {"enabled": true, "metrics": ["fps", "network", "cpu", "network"], "position": [-1200, 40]},
                "taskbarMonitor": {"enabled": true, "metrics": [], "place": "middle"}}"#,
        )
        .unwrap();
        assert!(newer.desktop_monitor.enabled);
        assert_eq!(
            newer.desktop_monitor.metrics,
            [Metric::Network, Metric::Cpu].map(Reading::from)
        );
        assert_eq!(newer.desktop_monitor.position, Some([-1200, 40]));
        assert!(newer.desktop_monitor.topmost);
        assert!(newer.taskbar_monitor.enabled);
        assert!(newer.taskbar_monitor.metrics.is_empty());
        assert_eq!(newer.taskbar_monitor.place, TaskbarPlace::Tray);
        assert_eq!(newer.taskbar_monitor.style, TaskbarStyle::Labels);
        let styled: Settings =
            serde_json::from_str(r#"{"taskbarMonitor": {"style": "figures"}}"#).unwrap();
        assert_eq!(styled.taskbar_monitor.style, TaskbarStyle::Figures);
        let capsules: Settings =
            serde_json::from_str(r#"{"taskbarMonitor": {"style": "capsules"}}"#).unwrap();
        assert_eq!(capsules.taskbar_monitor.style, TaskbarStyle::Capsules);
        let unknown: Settings =
            serde_json::from_str(r#"{"taskbarMonitor": {"style": "neon"}}"#).unwrap();
        assert_eq!(unknown.taskbar_monitor.style, TaskbarStyle::Labels);
        // A monitor that does not read at all keeps the other settings.
        let mut edited: Settings = serde_json::from_str(
            r#"{"desktopMonitor": {"opacity": "half"}, "taskbarMonitor": 3, "closeToTray": false}"#,
        )
        .unwrap();
        edited.migrate();
        assert_eq!(edited.desktop_monitor, DesktopMonitor::default());
        assert_eq!(edited.taskbar_monitor, TaskbarMonitor::default());
        assert!(!edited.close_to_tray);
        // An opacity on offer nowhere reads as opaque.
        let mut odd: Settings =
            serde_json::from_str(r#"{"desktopMonitor": {"opacity": 55, "locked": true}}"#).unwrap();
        odd.migrate();
        assert_eq!(odd.desktop_monitor.opacity, 100);
        assert!(odd.desktop_monitor.locked);
        // Everything round-trips.
        let saved = Settings {
            desktop_monitor: DesktopMonitor {
                enabled: true,
                metrics: Metric::ALL.map(Reading::from).to_vec(),
                topmost: false,
                locked: true,
                click_through: true,
                auto_hide_fullscreen: true,
                opacity: 70,
                position: Some([10, 20]),
                styles: Default::default(),
            },
            taskbar_monitor: TaskbarMonitor {
                enabled: true,
                metrics: vec![
                    Reading::from(Metric::GpuTemperature),
                    Reading::parse(
                        "diskTemperature@disk:nvme|Samsung SSD 990 PRO 2TB|2000398934016#1",
                    )
                    .unwrap(),
                ],
                place: TaskbarPlace::Start,
                style: TaskbarStyle::Curves,
                ..TaskbarMonitor::default()
            },
            ..Settings::default()
        };
        let read: Settings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(read.desktop_monitor, saved.desktop_monitor);
        assert_eq!(read.taskbar_monitor, saved.taskbar_monitor);
    }

    #[test]
    fn readings_name_a_device_only_where_a_metric_reads_one() {
        let keyed = Reading::parse("network@nic:Intel(R) Wi-Fi 6E AX211|WLAN").unwrap();
        assert_eq!(keyed.metric, Metric::Network);
        assert_eq!(
            keyed.device.as_deref(),
            Some("nic:Intel(R) Wi-Fi 6E AX211|WLAN")
        );
        assert_eq!(keyed.text(), "network@nic:Intel(R) Wi-Fi 6E AX211|WLAN");
        // A key may hold the separator itself: only the first one counts.
        assert_eq!(
            Reading::parse("gpu@gpu:A@B").unwrap().device.as_deref(),
            Some("gpu:A@B")
        );
        // The CPU and the rest read no device; an empty one is none.
        assert_eq!(Reading::parse("cpu@x"), Some(Reading::from(Metric::Cpu)));
        assert_eq!(Reading::parse("disk@"), Some(Reading::from(Metric::Disk)));
        assert_eq!(Reading::parse("fps@x"), None);
        // Saved lists keep a device's readings apart from the default's.
        let saved: Settings = serde_json::from_str(
            r#"{"taskbarMonitor": {"metrics": ["disk", "disk@disk:sata|WD|4", "disk", "cpu@gpu:x", 7]}}"#,
        )
        .unwrap();
        assert_eq!(
            saved.taskbar_monitor.metrics,
            [
                Reading::from(Metric::Disk),
                Reading::parse("disk@disk:sata|WD|4").unwrap(),
                Reading::from(Metric::Cpu),
            ]
        );
    }

    #[test]
    fn alerts_start_off_and_read_partial_or_broken_values_leniently() {
        let old: Settings = serde_json::from_str(r#"{"closeToTray": false}"#).unwrap();
        assert!(!old.alerts.enabled);
        assert!(!old.alerts.history);
        assert_eq!(
            old.alerts.rules.len(),
            goodgood_core::alerts::AlertMetric::ALL.len()
        );
        let partial: Settings = serde_json::from_str(
            r#"{"alerts": {"enabled": true, "rules": [{"metric": "cpuUsage", "threshold": 75, "minDurationSecs": 20}]}, "closeToTray": false}"#,
        )
        .unwrap();
        assert!(partial.alerts.enabled);
        assert!(!partial.alerts.history);
        assert_eq!(
            partial
                .alerts
                .rule(goodgood_core::alerts::AlertMetric::CpuUsage)
                .unwrap()
                .threshold,
            75.
        );
        assert_eq!(
            partial
                .alerts
                .rule(goodgood_core::alerts::AlertMetric::CpuUsage)
                .unwrap()
                .min_duration_secs,
            20
        );
        assert_eq!(
            partial.alerts.rules.len(),
            goodgood_core::alerts::AlertMetric::ALL.len()
        );
        let broken: Settings =
            serde_json::from_str(r#"{"alerts": 5, "closeToTray": false}"#).unwrap();
        assert_eq!(
            broken.alerts,
            goodgood_core::alerts::AlertsSettings::default()
        );
        assert!(!broken.close_to_tray);
        let saved = Settings {
            alerts: goodgood_core::alerts::AlertsSettings {
                enabled: true,
                history: true,
                ..Default::default()
            },
            ..Settings::default()
        };
        let read: Settings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(read.alerts, saved.alerts);

        let mut custom = Settings::default();
        custom.alerts.rules.iter_mut().for_each(|rule| {
            if rule.metric == goodgood_core::alerts::AlertMetric::CpuUsage {
                rule.threshold = 75.;
            }
        });
        custom.migrate();
        assert_eq!(custom.thresholds.cpu.danger, 75.);
        assert_eq!(
            custom
                .alerts
                .rule(goodgood_core::alerts::AlertMetric::CpuUsage)
                .unwrap()
                .threshold,
            75.
        );
    }

    #[test]
    fn traffic_capture_settings_default_clamp_and_round_trip() {
        let defaults = Settings::default();
        assert_eq!(
            defaults.traffic_capture_limit,
            crate::traffic::CAPTURE_DEFAULT as u64
        );
        assert!(!defaults.traffic_clear_on_start);
        let mut low: Settings =
            serde_json::from_str(r#"{"trafficCaptureLimit": 5, "trafficClearOnStart": true}"#)
                .unwrap();
        low.migrate();
        assert_eq!(low.traffic_capture_limit, 100);
        assert!(low.traffic_clear_on_start);
        let mut high: Settings = serde_json::from_str(r#"{"trafficCaptureLimit": 99999}"#).unwrap();
        high.migrate();
        assert_eq!(high.traffic_capture_limit, 10_000);
        let read: Settings = serde_json::from_str(&serde_json::to_string(&low).unwrap()).unwrap();
        assert_eq!(read.traffic_capture_limit, 100);
        assert!(read.traffic_clear_on_start);
    }

    #[test]
    fn thresholds_round_trip_and_sanitize_hand_edits() {
        let mut settings: Settings = serde_json::from_str(
            r#"{"thresholds": {"cpu": {"caution": 40, "danger": 60}, "heat": "subtle", "heatRamp": {"percentFull": 30}}}"#,
        )
        .unwrap();
        assert_eq!(settings.thresholds.cpu.caution, 40.);
        assert_eq!(settings.thresholds.cpu.danger, 60.);
        assert_eq!(
            settings.thresholds.heat,
            goodgood_core::thresholds::HeatEmphasis::Subtle
        );
        assert_eq!(settings.thresholds.heat_ramp.percent_full, 30.);
        settings.thresholds.disk.caution = f64::NAN;
        settings.migrate();
        assert_eq!(
            settings.thresholds.disk.caution,
            goodgood_core::thresholds::UsageResource::Disk
                .default_limits()
                .caution
        );
        let read: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(read.thresholds, settings.thresholds);
    }

    #[test]
    fn a_hotkey_that_is_not_text_keeps_the_other_settings() {
        let settings: Settings =
            serde_json::from_str(r#"{"hotkey": 5, "closeToTray": false}"#).unwrap();
        assert_eq!(settings.hotkey, DEFAULT_HOTKEY);
        assert!(!settings.close_to_tray);
    }

    #[test]
    fn kill_hotkey_is_off_by_default_and_round_trips() {
        let settings = Settings::default();
        assert_eq!(settings.kill_hotkey, DEFAULT_KILL_HOTKEY);
        assert!(!settings.kill_hotkey_enabled);
        let old: Settings = serde_json::from_str(r#"{"closeToTray": false}"#).unwrap();
        assert_eq!(old.kill_hotkey, DEFAULT_KILL_HOTKEY);
        assert!(!old.kill_hotkey_enabled);
        let saved = Settings {
            kill_hotkey: "Ctrl+Alt+KeyK".into(),
            kill_hotkey_enabled: true,
            ..Settings::default()
        };
        let read: Settings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(read.kill_hotkey, "Ctrl+Alt+KeyK");
        assert!(read.kill_hotkey_enabled);
        let weird: Settings =
            serde_json::from_str(r#"{"killHotkey": 5, "closeToTray": false}"#).unwrap();
        assert_eq!(weird.kill_hotkey, DEFAULT_KILL_HOTKEY);
        assert!(!weird.close_to_tray);
        let mut cleared: Settings = serde_json::from_str(r#"{"killHotkey": ""}"#).unwrap();
        cleared.migrate();
        assert_eq!(cleared.kill_hotkey, DEFAULT_KILL_HOTKEY);
        assert!(!cleared.kill_hotkey_enabled);
    }

    #[test]
    fn audio_hotkeys_are_off_by_default_and_round_trip() {
        let settings = Settings::default();
        assert_eq!(settings.mic_mute_hotkey, DEFAULT_MIC_MUTE_HOTKEY);
        assert_eq!(settings.next_playback_hotkey, DEFAULT_NEXT_PLAYBACK_HOTKEY);
        assert_eq!(
            settings.next_recording_hotkey,
            DEFAULT_NEXT_RECORDING_HOTKEY
        );
        assert!(!settings.mic_mute_hotkey_enabled);
        assert!(!settings.next_playback_hotkey_enabled);
        assert!(!settings.next_recording_hotkey_enabled);
        let old: Settings = serde_json::from_str(r#"{"closeToTray": false}"#).unwrap();
        assert_eq!(old.mic_mute_hotkey, DEFAULT_MIC_MUTE_HOTKEY);
        assert!(!old.next_playback_hotkey_enabled);
        let saved = Settings {
            mic_mute_hotkey: "Ctrl+Alt+KeyM".into(),
            mic_mute_hotkey_enabled: true,
            next_playback_hotkey: "Ctrl+Alt+F9".into(),
            next_playback_hotkey_enabled: true,
            next_recording_hotkey: "Ctrl+Alt+F10".into(),
            next_recording_hotkey_enabled: true,
            ..Settings::default()
        };
        let read: Settings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(read.mic_mute_hotkey, "Ctrl+Alt+KeyM");
        assert!(read.mic_mute_hotkey_enabled);
        assert_eq!(read.next_playback_hotkey, "Ctrl+Alt+F9");
        assert!(read.next_playback_hotkey_enabled);
        assert_eq!(read.next_recording_hotkey, "Ctrl+Alt+F10");
        assert!(read.next_recording_hotkey_enabled);
        let weird: Settings = serde_json::from_str(
            r#"{"micMuteHotkey": 5, "nextPlaybackHotkey": false, "closeToTray": false}"#,
        )
        .unwrap();
        assert_eq!(weird.mic_mute_hotkey, DEFAULT_MIC_MUTE_HOTKEY);
        assert_eq!(weird.next_playback_hotkey, DEFAULT_NEXT_PLAYBACK_HOTKEY);
        assert!(!weird.close_to_tray);
        let mut cleared: Settings =
            serde_json::from_str(r#"{"micMuteHotkey": "", "nextRecordingHotkey": ""}"#).unwrap();
        cleared.migrate();
        assert_eq!(cleared.mic_mute_hotkey, DEFAULT_MIC_MUTE_HOTKEY);
        assert!(!cleared.mic_mute_hotkey_enabled);
        assert_eq!(cleared.next_recording_hotkey, DEFAULT_NEXT_RECORDING_HOTKEY);
        assert!(!cleared.next_recording_hotkey_enabled);
    }

    #[test]
    fn background_intervals_default_to_5_s_and_drop_odd_values() {
        // Settings from before these existed.
        let mut old: Settings = serde_json::from_str(r#"{"closeToTray": true}"#).unwrap();
        old.migrate();
        assert_eq!((old.minimized_interval, old.tray_interval), (5000, 5000));
        let mut edited: Settings =
            serde_json::from_str(r#"{"minimizedInterval": 3000, "trayInterval": 30000}"#).unwrap();
        edited.migrate();
        assert_eq!(
            (edited.minimized_interval, edited.tray_interval),
            (5000, 30_000)
        );
    }

    #[test]
    fn what_changed_shows_by_default_and_old_settings_have_seen_no_version() {
        let old: Settings =
            serde_json::from_str(r#"{"closeToTray": true, "onboarding": 1}"#).unwrap();
        assert!(old.whats_new);
        assert_eq!(old.seen_version, "");
        let saved: Settings =
            serde_json::from_str(r#"{"whatsNew": false, "seenVersion": "0.2.0"}"#).unwrap();
        assert!(!saved.whats_new);
        assert_eq!(saved.seen_version, "0.2.0");
    }

    #[test]
    fn hardware_acceleration_is_on_until_turned_off() {
        // Settings saved before the choice existed.
        let old: Settings = serde_json::from_str(r#"{"closeToTray": true}"#).unwrap();
        assert!(old.hardware_acceleration);
        let saved = Settings {
            hardware_acceleration: false,
            ..Settings::default()
        };
        let read: Settings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert!(!read.hardware_acceleration);
    }

    fn scratch() -> PathBuf {
        let id = unsafe { windows::Win32::System::Com::CoCreateGuid() }.unwrap();
        let directory = std::env::temp_dir().join(format!("goodgood-settings-{id:?}"));
        std::fs::create_dir(&directory).unwrap();
        directory
    }

    #[test]
    fn saved_settings_come_back_and_leave_no_temporary_file() {
        let directory = scratch();
        let path = directory.join("settings.json");
        let store = SettingsStore::load(path.clone());
        store.update(|s| s.onboarding = 1).unwrap();
        store
            .update(|s| s.language = Language::Locale(Locale::EnUs))
            .unwrap();
        let again = SettingsStore::load(path).get();
        assert_eq!(again.onboarding, 1);
        assert_eq!(again.language, Language::Locale(Locale::EnUs));
        let names: Vec<String> = std::fs::read_dir(&directory)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["settings.json"]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_damaged_file_reads_as_defaults_and_is_kept_aside() {
        let directory = scratch();
        let path = directory.join("settings.json");
        let cut_off = b"{\"onboarding\": 1, \"lang";
        for damaged in [&b""[..], &[0; 300][..], &cut_off[..]] {
            std::fs::write(&path, damaged).unwrap();
            let store = SettingsStore::load(path.clone());
            assert_eq!(store.get().onboarding, 0);
            assert!(!path.exists());
            assert_eq!(
                std::fs::read(directory.join("settings.json.bad")).unwrap(),
                damaged
            );
            // The next change starts a new file and leaves the damaged one be.
            store.update(|s| s.onboarding = 1).unwrap();
            assert_eq!(SettingsStore::load(path.clone()).get().onboarding, 1);
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_damaged_file_stays_in_place_when_read_only() {
        let directory = scratch();
        let path = directory.join("settings.json");
        let damaged = b"{\"onboarding\": 1, \"lang";
        std::fs::write(&path, damaged).unwrap();
        let store = SettingsStore::load_read_only(path.clone());
        assert_eq!(store.get().onboarding, 0);
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        assert!(!directory.join("settings.json.bad").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_bad_processor_field_empties_only_that_field() {
        let directory = scratch();
        let path = directory.join("settings.json");
        std::fs::write(
            &path,
            r#"{"onboarding": 2, "rules": [
                {"id":"a","name":"a.exe","enabled":true,"priority":"idle","efficiency":null,
                 "affinity":{"kind":"turbo"},"reserve":"yes"},
                {"id":"b","name":"b.exe","enabled":true,"priority":null,"efficiency":true}
            ]}"#,
        )
        .unwrap();
        let loaded = SettingsStore::load(path.clone()).get();
        assert_eq!(loaded.onboarding, 2);
        assert_eq!(loaded.rules.len(), 2);
        assert_eq!(
            loaded.rules[0].priority,
            Some(goodgood_core::actions::Priority::Idle)
        );
        assert_eq!(loaded.rules[0].affinity, None);
        assert!(!loaded.rules[0].reserve);
        assert_eq!(loaded.rules[1].efficiency, Some(true));
        assert!(path.exists());
        assert!(!directory.join("settings.json.bad").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn processor_rules_survive_a_save_and_a_reload() {
        let directory = scratch();
        let path = directory.join("settings.json");
        let store = SettingsStore::load(path.clone());
        store
            .update(|s| {
                s.rules = vec![goodgood_core::rules::ProcessRule {
                    id: "c".into(),
                    name: "c.exe".into(),
                    enabled: true,
                    affinity: Some(goodgood_core::rules::AffinityRule::Processors {
                        group: 0,
                        processors: vec![1, 3],
                    }),
                    reserve: true,
                    ..Default::default()
                }];
            })
            .unwrap();
        let again = SettingsStore::load(path).get();
        assert_eq!(again.rules.len(), 1);
        assert_eq!(again.rules[0].affinity, store.get().rules[0].affinity);
        assert!(again.rules[0].reserve);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_bad_power_field_empties_only_that_field() {
        let directory = scratch();
        let path = directory.join("settings.json");
        std::fs::write(
            &path,
            r#"{"onboarding": 3, "rules": [
                {"id":"a","name":"a.exe","enabled":true,"priority":null,"efficiency":null,
                 "powerPlan":5,"keepAwake":"turbo"},
                {"id":"b","name":"b.exe","enabled":true,"priority":"high","efficiency":null,
                 "powerPlan":"8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c","keepAwake":"display"}
            ]}"#,
        )
        .unwrap();
        let loaded = SettingsStore::load(path.clone()).get();
        assert_eq!(loaded.onboarding, 3);
        assert_eq!(loaded.rules.len(), 2);
        assert_eq!(loaded.rules[0].power_plan, None);
        assert_eq!(loaded.rules[0].keep_awake, None);
        assert_eq!(
            loaded.rules[1].power_plan.as_deref(),
            Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c")
        );
        assert_eq!(
            loaded.rules[1].keep_awake,
            Some(goodgood_core::power::KeepAwake::Display)
        );
        assert!(path.exists());
        assert!(!directory.join("settings.json.bad").exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn power_rules_survive_a_save_and_a_reload() {
        let directory = scratch();
        let path = directory.join("settings.json");
        let store = SettingsStore::load(path.clone());
        store
            .update(|s| {
                s.rules = vec![goodgood_core::rules::ProcessRule {
                    id: "p".into(),
                    name: "game.exe".into(),
                    enabled: true,
                    power_plan: Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".into()),
                    keep_awake: Some(goodgood_core::power::KeepAwake::System),
                    ..Default::default()
                }];
            })
            .unwrap();
        let again = SettingsStore::load(path).get();
        assert_eq!(again.rules, store.get().rules);
        assert_eq!(
            again.rules[0].keep_awake,
            Some(goodgood_core::power::KeepAwake::System)
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn engine_readings_styles_and_contrast_round_trip_safely() {
        let engine = Reading::gpu_engine("gpu:RTX 4060", "Video Decode");
        assert_eq!(engine.text(), "gpuEngine@gpu:RTX 4060|engine=Video Decode");
        assert_eq!(Reading::parse(&engine.text()), Some(engine));
        let generic = Reading::parse("gpuEngine@broken").unwrap();
        assert_eq!(generic.device.as_deref(), Some("broken"));
        assert_eq!(generic.engine, None);
        let mut style = ReadingStyle {
            name: Some("  long name  ".into()),
            decimals: Some(9),
            color: Some(ReadingColor::Gpu),
            ..Default::default()
        };
        style = style.sanitized();
        assert_eq!(style.name.as_deref(), Some("long name"));
        assert_eq!(style.decimals, None);
        let saved = Settings {
            taskbar_monitor: TaskbarMonitor {
                monitor: "\\\\.\\DISPLAY2".into(),
                contrast: TaskbarContrast::Scrim,
                text_color: Some("#FFFFFF".into()),
                background_color: Some("bad".into()),
                background_opacity: 250,
                styles: BTreeMap::from([(
                    "cpu".to_owned(),
                    ReadingStyle {
                        name: Some("work".into()),
                        align: Some(ReadingAlign::Left),
                        combined: Some(true),
                        alert: Some(false),
                        ..Default::default()
                    },
                )]),
                ..TaskbarMonitor::default()
            },
            ..Settings::default()
        };
        let mut read: Settings =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        read.migrate();
        assert_eq!(read.taskbar_monitor.monitor, "\\\\.\\DISPLAY2");
        assert_eq!(read.taskbar_monitor.contrast, TaskbarContrast::Scrim);
        assert_eq!(read.taskbar_monitor.text_color.as_deref(), Some("#ffffff"));
        assert_eq!(read.taskbar_monitor.background_color, None);
        assert_eq!(read.taskbar_monitor.background_opacity, 100);
        assert_eq!(
            read.taskbar_monitor
                .styles
                .get("cpu")
                .map(|style| style.align),
            Some(Some(ReadingAlign::Left))
        );
        // A hand-edited style map skips bad entries and keeps good ones.
        let partial: Settings = serde_json::from_str(
            r#"{"taskbarMonitor":{"contrast":"unknown","styles":{"cpu":{"name":"ok","decimals":9},"":[1],"bad":7}}}"#,
        )
        .unwrap();
        assert_eq!(partial.taskbar_monitor.contrast, TaskbarContrast::Auto);
        assert_eq!(partial.taskbar_monitor.styles.len(), 1);
        assert_eq!(
            partial.taskbar_monitor.styles["cpu"].name.as_deref(),
            Some("ok")
        );
    }

    #[test]
    fn top_process_settings_start_off_and_read_bad_fields_leniently() {
        let defaults = Settings::default();
        assert!(!defaults.top_processes.desktop);
        assert!(!defaults.top_processes.tray_card);
        assert_eq!(defaults.top_processes.metric, TopProcessMetric::Cpu);
        let saved = Settings {
            top_processes: TopProcesses {
                desktop: true,
                tray_card: true,
                metric: TopProcessMetric::Gpu,
            },
            ..Settings::default()
        };
        let text = serde_json::to_string(&saved).unwrap();
        assert!(
            text.contains(
                "\"topProcesses\":{\"desktop\":true,\"trayCard\":true,\"metric\":\"gpu\"}"
            )
        );
        let read: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(read.top_processes, saved.top_processes);
        let partial: Settings = serde_json::from_str(
            r#"{"topProcesses":{"desktop":true,"metric":"nonsense","trayCard":"yes"}}"#,
        )
        .unwrap();
        assert!(partial.top_processes.desktop);
        assert!(!partial.top_processes.tray_card);
        assert_eq!(partial.top_processes.metric, TopProcessMetric::Cpu);
        for metric in TopProcessMetric::ALL {
            assert_eq!(TopProcessMetric::from_key(metric.key()), Some(metric));
        }
    }

    #[test]
    fn capture_scope_settings_round_trip_and_normalize_hosts() {
        let saved = Settings {
            traffic_scope_mode: crate::traffic::ScopeMode::Targeted,
            traffic_target_hosts: vec!["API.Example.com".into(), "*.app.test".into()],
            traffic_bypass_hosts: vec!["Auth.App.Test".into()],
            ..Settings::default()
        };
        let text = serde_json::to_string(&saved).unwrap();
        assert!(text.contains("\"trafficScopeMode\":\"targeted\""));
        let mut read: Settings = serde_json::from_str(&text).unwrap();
        read.migrate();
        assert_eq!(read.traffic_scope_mode, crate::traffic::ScopeMode::Targeted);
        assert_eq!(
            read.traffic_target_hosts,
            vec!["api.example.com", "*.app.test"]
        );
        assert_eq!(read.traffic_bypass_hosts, vec!["auth.app.test"]);
        let dirty: Settings = serde_json::from_str(
            r#"{"trafficScopeMode":"targeted","trafficTargetHosts":["Bad Host","a.test","A.TEST"],"trafficBypassHosts":["https://b.test","*.c.test"]}"#,
        )
        .unwrap();
        let mut dirty = dirty;
        dirty.migrate();
        assert_eq!(dirty.traffic_target_hosts, vec!["a.test"]);
        assert_eq!(dirty.traffic_bypass_hosts, vec!["*.c.test"]);
        let older: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(older.traffic_scope_mode, crate::traffic::ScopeMode::All);
        assert!(older.traffic_target_hosts.is_empty());
        assert!(older.traffic_bypass_hosts.is_empty());
    }
}
