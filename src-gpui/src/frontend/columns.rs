//! Process column catalog, validated preferences, and the selection dialog.

use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod dialog;

pub(super) const PREFERENCE: &str = "processColumns";
pub(super) const PRESETS_PREFERENCE: &str = "processColumnPresets";
/// The most named column presets kept at once.
pub(super) const MAX_PRESETS: usize = 20;
/// The longest preset name, in characters.
const MAX_NAME_CHARS: usize = 40;

/// A preset name with spacing collapsed, if it is one the list can keep.
pub(super) fn preset_name(value: &str) -> Option<String> {
    let name = value.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty() && name.chars().count() <= MAX_NAME_CHARS).then_some(name)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Name,
    Text,
    Identifier,
    Count,
    Percent,
    Memory,
    AddressSpace,
    Rate,
    Network,
    Duration,
    Timestamp,
    Boolean,
    Signature,
    Ports,
}

#[derive(Clone, Copy)]
pub(super) struct Definition {
    pub key: &'static str,
    pub category: &'static str,
    pub format: Format,
    pub width: f32,
    pub aggregate: bool,
}

const fn column(
    key: &'static str,
    category: &'static str,
    format: Format,
    width: f32,
    aggregate: bool,
) -> Definition {
    Definition {
        key,
        category,
        format,
        width,
        aggregate,
    }
}

pub(super) const CATEGORIES: [&str; 6] = ["general", "cpu", "memory", "io", "network", "gpu"];

use Format::*;
pub(super) const DEFINITIONS: &[Definition] = &[
    column("name", "general", Name, 220., false),
    column("imageName", "general", Text, 180., false),
    column("pid", "general", Identifier, 72., false),
    column("ppid", "general", Identifier, 82., false),
    column("path", "general", Text, 300., false),
    column("description", "general", Text, 220., false),
    column("company", "general", Text, 200., false),
    column("version", "general", Text, 130., false),
    column("signature", "general", Signature, 180., false),
    column("architecture", "general", Text, 110., false),
    column("elevated", "general", Boolean, 90., false),
    column("commandLine", "general", Text, 360., false),
    column("sessionId", "general", Identifier, 80., false),
    column("createTime", "general", Timestamp, 160., false),
    column("threads", "general", Count, 76., true),
    column("handles", "general", Count, 86., true),
    column("suspended", "general", Boolean, 90., false),
    column("efficiency", "general", Boolean, 100., false),
    column("cpu", "cpu", Percent, 70., true),
    column("cpuTime", "cpu", Duration, 100., true),
    column("cpuUserTime", "cpu", Duration, 115., true),
    column("cpuKernelTime", "cpu", Duration, 115., true),
    column("basePriority", "cpu", Identifier, 100., false),
    column("mem", "memory", Memory, 96., true),
    column("workingSet", "memory", Memory, 110., true),
    column("peakWorkingSet", "memory", Memory, 125., false),
    column("commit", "memory", Memory, 110., true),
    column("virtualSize", "memory", AddressSpace, 150., false),
    column("pageFaults", "memory", Count, 110., true),
    column("memoryPriority", "memory", Text, 120., false),
    column("diskRead", "io", Rate, 104., true),
    column("diskWrite", "io", Rate, 104., true),
    column("io", "io", Rate, 92., true),
    column("ioRead", "io", Rate, 110., true),
    column("ioWrite", "io", Rate, 110., true),
    column("ioOther", "io", Rate, 110., true),
    column("ioReadTotal", "io", Memory, 130., true),
    column("ioWriteTotal", "io", Memory, 130., true),
    column("ioOtherTotal", "io", Memory, 130., true),
    column("ioPriority", "io", Text, 110., false),
    column("net", "network", Network, 92., true),
    column("netReceived", "network", Network, 110., true),
    column("netSent", "network", Network, 110., true),
    column("listeningPorts", "network", Ports, 140., false),
    column("gpu", "gpu", Percent, 70., true),
    column("gpuEngine", "gpu", Text, 140., false),
    column("gpuDedicated", "gpu", Memory, 130., true),
    column("gpuShared", "gpu", Memory, 130., true),
];

pub(super) const DEFAULTS: [&str; 11] = [
    "name",
    "pid",
    "cpu",
    "mem",
    "diskRead",
    "diskWrite",
    "io",
    "gpu",
    "net",
    "threads",
    "handles",
];

/// The local ETW collection state, as the snapshot reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::frontend) enum NetworkStatus {
    #[default]
    Unknown,
    Starting,
    Running,
    AccessDenied,
    NoSlots,
    EventLoss,
    Other,
}

impl NetworkStatus {
    pub(in crate::frontend) fn of(snapshot: &Value) -> Self {
        match text(snapshot, "localNetwork") {
            "starting" | "collecting" => Self::Starting,
            "running" => Self::Running,
            "accessDenied" => Self::AccessDenied,
            "noSlots" | "noSessionSlots" | "systemLoggersFull" | "sessionsFull"
            | "providerLimit" => Self::NoSlots,
            "eventLoss" => Self::EventLoss,
            "other" | "otherFailure" | "stopped" => Self::Other,
            _ => Self::Unknown,
        }
    }

    /// A short reason for the user, when the state needs one.
    pub(in crate::frontend) fn reason_key(self) -> Option<&'static str> {
        Some(match self {
            Self::Starting => "processes.networkStatus.collecting",
            Self::AccessDenied => "processes.networkStatus.accessDenied",
            Self::NoSlots => "processes.networkStatus.noSlots",
            Self::EventLoss => "processes.networkStatus.eventLoss",
            Self::Other => "processes.networkStatus.failed",
            Self::Running | Self::Unknown => return None,
        })
    }
}

/// The optional sources of process columns that the snapshot measures.
/// Selected columns of an unmeasured category stay selected but hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sources {
    /// Per-process network traffic, measured locally or by the service.
    pub network: bool,
    /// Local ETW state behind the network availability message.
    pub network_status: NetworkStatus,
    /// A GPU the performance page lists; without one, the software renderer
    /// of a machine without a GPU is not reported as GPU usage.
    pub gpu: bool,
}

impl Sources {
    pub(super) const ALL: Self = Self {
        network: true,
        network_status: NetworkStatus::Running,
        gpu: true,
    };

    pub(super) fn of(snapshot: &Value) -> Self {
        Self {
            network: boolean(snapshot, "processNetwork"),
            network_status: NetworkStatus::of(snapshot),
            gpu: !values(&snapshot["hardware"]["gpus"]).is_empty(),
        }
    }

    pub(super) fn measures(self, category: &str) -> bool {
        match category {
            "network" => self.network,
            "gpu" => self.gpu,
            _ => true,
        }
    }

    /// Whether a column has a measured source. Listening ports come from the
    /// standard socket tables, not from per-process traffic measurement.
    pub(super) fn shows(self, column: &Definition) -> bool {
        column.key == "listeningPorts" || self.measures(column.category)
    }

    /// The catalog key that says why a category's selected columns are hidden.
    pub(super) fn unavailable_label(self, category: &str) -> String {
        if category == "network"
            && let Some(key) = self.network_status.reason_key()
        {
            key.to_owned()
        } else {
            format!("processes.columns.{category}Unavailable")
        }
    }
}

pub(super) fn definition(key: &str) -> Option<&'static Definition> {
    DEFINITIONS.iter().find(|column| column.key == key)
}

/// A text column's value as the table shows it, which is also what it sorts by.
pub(super) fn shown<'a>(key: &str, value: &'a str) -> std::borrow::Cow<'a, str> {
    match key {
        "architecture" => label(&format!("details.arch.{value}")).into(),
        "ioPriority" | "memoryPriority" => label(&format!("processes.{key}.{value}")).into(),
        _ => value.into(),
    }
}

/// Where a level column's value stands, lowest first; text columns without
/// levels sort by what they show.
pub(super) fn rank(key: &str, value: &str) -> Option<usize> {
    rank_levels(key)?.iter().position(|level| *level == value)
}

/// A level column's levels, lowest first. These are sampled with the process
/// counters, unlike the other text columns.
pub(super) fn rank_levels(key: &str) -> Option<&'static [&'static str]> {
    Some(match key {
        "ioPriority" => &["veryLow", "low", "normal", "high", "critical"],
        "memoryPriority" => &["veryLow", "low", "medium", "belowNormal", "normal"],
        _ => return None,
    })
}

pub(super) fn raw_key(key: &str) -> &str {
    match key {
        "imageName" => "name",
        "mem" => "privateWs",
        other => other,
    }
}

/// The columns of `category` ("all" for every one), or those matching every
/// word of `query` by key, name or description.
pub(super) fn matching(category: &str, query: &str) -> Vec<&'static Definition> {
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    DEFINITIONS
        .iter()
        .filter(|column| {
            if terms.is_empty() {
                return category == "all" || column.category == category;
            }
            let text = format!(
                "{} {} {} {}",
                column.key,
                label(&format!("processes.column.{}.label", column.key)),
                label(&format!("processes.column.{}.title", column.key)),
                if column.key == "virtualSize" {
                    label("processes.columns.virtualAliases")
                } else {
                    String::new()
                }
            )
            .to_lowercase();
            let compact = text
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>();
            terms
                .iter()
                .all(|term| text.contains(term) || compact.contains(term))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Preferences {
    pub selected: Vec<String>,
    /// All known columns retain a position, including temporarily hidden columns.
    pub order: Vec<String>,
    pub auto_width: bool,
    /// The widths the columns keep while automatic widths are off.
    pub widths: BTreeMap<String, f32>,
    /// Columns dragged to a width while automatic widths are on: they keep
    /// it until restored, the others still follow their contents.
    pub overrides: BTreeMap<String, f32>,
    /// The name column stretches over the room the others leave, so the
    /// columns span the table with nothing empty on the right.
    pub full_width: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            selected: DEFAULTS.iter().map(|s| (*s).into()).collect(),
            order: Vec::new(),
            auto_width: true,
            widths: BTreeMap::new(),
            overrides: BTreeMap::new(),
            full_width: false,
        }
    }
}

impl Preferences {
    pub(super) fn load(prefs: &prefs::Prefs) -> Self {
        Self::parse(&prefs.get(PREFERENCE, Value::Null))
    }

    pub(super) fn parse(value: &Value) -> Self {
        let mut preferences = serde_json::from_value::<Self>(value.clone()).unwrap_or_default();
        let mut seen = HashSet::new();
        preferences
            .selected
            .retain(|key| definition(key).is_some() && key != "name" && seen.insert(key.clone()));
        preferences.selected.insert(0, "name".into());
        preferences.normalize_order();
        let valid = |key: &String, width: &mut f32| {
            definition(key).is_some() && width.is_finite() && (48. ..=1200.).contains(width)
        };
        preferences.widths.retain(valid);
        preferences.overrides.retain(valid);
        preferences
    }

    /// The width set by hand that column `key` is drawn at, if any: the
    /// saved width while automatic widths are off, else its override.
    pub(super) fn set_width(&self, key: &str) -> Option<f32> {
        if self.auto_width {
            self.overrides.get(key).copied()
        } else {
            self.widths.get(key).copied()
        }
    }

    /// Whether the signatures of all the programs are shown in a column.
    pub(super) fn shows_signatures(&self) -> bool {
        self.selected.iter().any(|key| key == "signature")
    }

    /// Whether listening ports are shown in a column and therefore collected.
    pub(super) fn shows_listening_ports(&self) -> bool {
        self.selected.iter().any(|key| key == "listeningPorts")
    }

    pub(super) fn visible(&self, sources: Sources) -> Vec<&'static Definition> {
        self.ordered_selected()
            .into_iter()
            .filter_map(|key| definition(key))
            .filter(|column| sources.shows(column))
            .collect()
    }

    pub(super) fn set_selected(&mut self, key: &str, enabled: bool) {
        if key == "name" || definition(key).is_none() {
            return;
        }
        self.normalize_order();
        if enabled {
            if !self.selected.iter().any(|saved| saved == key) {
                self.selected.push(key.into());
            }
        } else {
            self.selected.retain(|saved| saved != key);
        }
        self.normalize_order();
    }

    fn normalize_order(&mut self) {
        let mut seen = HashSet::new();
        self.order
            .retain(|key| key != "name" && definition(key).is_some() && seen.insert(key.clone()));
        self.order.insert(0, "name".into());
        seen.insert("name".into());
        for key in &self.selected {
            if seen.insert(key.clone()) {
                self.order.push(key.clone());
            }
        }
        for column in DEFINITIONS {
            if seen.insert(column.key.into()) {
                self.order.push(column.key.into());
            }
        }
        let selected: HashSet<_> = self.selected.iter().cloned().collect();
        self.selected = self
            .order
            .iter()
            .filter(|key| selected.contains(*key))
            .cloned()
            .collect();
    }

    pub(super) fn ordered_selected(&self) -> Vec<&str> {
        let order = if self.order.is_empty() {
            &self.selected
        } else {
            &self.order
        };
        order
            .iter()
            .filter(|key| self.selected.contains(key))
            .map(String::as_str)
            .collect()
    }

    pub(super) fn move_before(&mut self, key: &str, before: Option<&str>) -> bool {
        if key == "name"
            || !self.selected.iter().any(|value| value == key)
            || before.is_some_and(|target| {
                target == "name" || target == key || definition(target).is_none()
            })
        {
            return false;
        }
        self.normalize_order();
        let previous = self.order.clone();
        self.order.retain(|value| value != key);
        let index = before
            .and_then(|target| self.order.iter().position(|value| value == target))
            .unwrap_or(self.order.len());
        self.order.insert(index, key.into());
        self.normalize_order();
        self.order != previous
    }
}

/// A named column configuration with the sort it restores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Preset {
    pub name: String,
    pub columns: Preferences,
    pub sort: String,
    pub descending: bool,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            name: String::new(),
            columns: Preferences::default(),
            sort: "name".into(),
            descending: false,
        }
    }
}

/// The named column presets, kept in preferences across restarts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Presets {
    pub items: Vec<Preset>,
}

impl Presets {
    pub(super) fn load(prefs: &prefs::Prefs) -> Self {
        Self::parse(&prefs.get(PRESETS_PREFERENCE, Value::Null))
    }

    pub(super) fn parse(value: &Value) -> Self {
        let raw = serde_json::from_value::<Self>(value.clone()).unwrap_or_default();
        let mut items: Vec<Preset> = Vec::new();
        for mut preset in raw.items {
            let Some(name) = preset_name(&preset.name) else {
                continue;
            };
            preset.name = name;
            preset.columns =
                Preferences::parse(&serde_json::to_value(&preset.columns).unwrap_or(Value::Null));
            if definition(&preset.sort).is_none()
                || !preset
                    .columns
                    .selected
                    .iter()
                    .any(|key| key == &preset.sort)
            {
                preset.sort = "name".into();
                preset.descending = false;
            }
            if let Some(existing) = items
                .iter_mut()
                .find(|item| item.name.eq_ignore_ascii_case(&preset.name))
            {
                *existing = preset;
            } else if items.len() < MAX_PRESETS {
                items.push(preset);
            }
        }
        Self { items }
    }

    pub(super) fn get(&self, name: &str) -> Option<&Preset> {
        let name = preset_name(name)?;
        self.items
            .iter()
            .find(|item| item.name.eq_ignore_ascii_case(&name))
    }

    /// Adds `preset`, replacing one of the same name; false when the list is full.
    pub(super) fn insert(&mut self, mut preset: Preset) -> bool {
        let Some(name) = preset_name(&preset.name) else {
            return false;
        };
        preset.name = name;
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|item| item.name.eq_ignore_ascii_case(&preset.name))
        {
            *existing = preset;
            true
        } else if self.items.len() < MAX_PRESETS {
            self.items.push(preset);
            true
        } else {
            false
        }
    }

    pub(super) fn remove(&mut self, name: &str) -> bool {
        let Some(name) = preset_name(name) else {
            return false;
        };
        let before = self.items.len();
        self.items
            .retain(|item| !item.name.eq_ignore_ascii_case(&name));
        self.items.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULTS, DEFINITIONS, MAX_PRESETS, Preferences, Presets, Sources};
    use serde_json::json;
    use std::collections::HashSet;

    const WITHOUT_NETWORK: Sources = Sources {
        network: false,
        network_status: super::NetworkStatus::Unknown,
        gpu: true,
    };

    #[test]
    fn selection_keeps_name_and_rejects_unknown_duplicate_and_invalid_widths() {
        let mut preferences = Preferences::parse(
            &json!({"selected":["gpu","unknown","pid","gpu","name"],"autoWidth":false,"widths":{"gpu":98,"pid":-1,"unknown":150,"name":2000},
                "overrides":{"cpu":90,"name":20}}),
        );
        assert_eq!(preferences.selected, ["name", "gpu", "pid"]);
        assert!(!preferences.auto_width);
        assert!(!preferences.shows_signatures());
        preferences.set_selected("signature", true);
        assert!(preferences.shows_signatures());
        assert_eq!(preferences.widths.len(), 1);
        assert_eq!(preferences.widths["gpu"], 98.);
        // Automatic widths off: the saved widths apply, not the overrides.
        assert_eq!(preferences.set_width("gpu"), Some(98.));
        assert_eq!(preferences.set_width("cpu"), None);
        let auto = Preferences::parse(&json!({"overrides":{"cpu":90,"name":20}}));
        assert_eq!(auto.set_width("cpu"), Some(90.));
        assert_eq!(auto.set_width("name"), None);
        assert_eq!(auto.set_width("gpu"), None);
        assert_eq!(
            Preferences::parse(&json!({"selected":[]})).selected,
            ["name"]
        );
    }

    #[test]
    fn unavailable_network_columns_remain_selected_for_recovery() {
        let preferences = Preferences::default();
        assert!(preferences.auto_width);
        assert_eq!(preferences.visible(Sources::ALL).len(), DEFAULTS.len());
        assert_eq!(
            preferences.visible(WITHOUT_NETWORK).len(),
            DEFAULTS.len() - 1
        );
        assert!(preferences.selected.iter().any(|key| key == "net"));
        assert_eq!(
            DEFINITIONS
                .iter()
                .map(|c| c.key)
                .collect::<HashSet<_>>()
                .len(),
            DEFINITIONS.len()
        );
    }

    #[test]
    fn listening_ports_are_an_optional_network_column_shown_without_traffic_data() {
        let mut preferences = Preferences::default();
        assert!(!preferences.shows_listening_ports());
        preferences.set_selected("listeningPorts", true);
        assert!(preferences.shows_listening_ports());
        let shown = preferences
            .visible(WITHOUT_NETWORK)
            .iter()
            .map(|column| column.key)
            .collect::<Vec<_>>();
        assert!(shown.contains(&"listeningPorts"));
        assert!(!shown.contains(&"net"));
    }

    #[test]
    fn order_migrates_and_survives_hiding_a_column_and_restart() {
        let mut prefs = Preferences::parse(&json!({"selected":["name","gpu","cpu","net","mem"]}));
        assert_eq!(
            prefs.ordered_selected(),
            ["name", "gpu", "cpu", "net", "mem"]
        );
        assert!(prefs.move_before("mem", Some("gpu")));
        assert_eq!(
            prefs.ordered_selected(),
            ["name", "mem", "gpu", "cpu", "net"]
        );
        prefs.set_selected("gpu", false);
        prefs.set_selected("gpu", true);
        let reloaded = Preferences::parse(&serde_json::to_value(&prefs).unwrap());
        assert_eq!(
            reloaded.ordered_selected(),
            ["name", "mem", "gpu", "cpu", "net"]
        );
        assert!(!prefs.move_before("name", None));
        assert!(!prefs.move_before("cpu", Some("name")));
        assert_eq!(
            prefs
                .visible(WITHOUT_NETWORK)
                .iter()
                .map(|field| field.key)
                .collect::<Vec<_>>(),
            ["name", "mem", "gpu", "cpu"]
        );
    }

    #[test]
    fn gpu_columns_hide_without_a_gpu_and_stay_selected() {
        let mut prefs = Preferences::default();
        for key in ["gpuEngine", "gpuDedicated", "gpuShared"] {
            prefs.set_selected(key, true);
        }
        // The software renderer is all a machine without a GPU has.
        let snapshot = json!({"processNetwork":true,"hardware":{"gpus":[]}});
        assert_eq!(
            Sources::of(&snapshot),
            Sources {
                network: true,
                network_status: super::NetworkStatus::Unknown,
                gpu: false
            }
        );
        let shown = prefs
            .visible(Sources::of(&snapshot))
            .iter()
            .map(|column| column.key)
            .collect::<Vec<_>>();
        assert!(shown.contains(&"net"));
        assert!(!shown.iter().any(|key| key.starts_with("gpu")));
        assert!(prefs.selected.iter().any(|key| key == "gpuShared"));
        let snapshot = json!({"processNetwork":false,"hardware":{"gpus":[{"info":{"id":"1"}}]}});
        let shown = prefs
            .visible(Sources::of(&snapshot))
            .iter()
            .map(|column| column.key)
            .collect::<Vec<_>>();
        assert!(!shown.contains(&"net"));
        for key in ["gpu", "gpuEngine", "gpuDedicated", "gpuShared"] {
            assert!(shown.contains(&key));
        }
    }

    #[test]
    fn full_tracing_slots_explain_the_hidden_network_columns() {
        use super::NetworkStatus;
        let unavailable = Sources::of(&json!({"processNetwork":false}));
        assert_eq!(
            unavailable.unavailable_label("network"),
            "processes.columns.networkUnavailable"
        );
        for (state, key) in [
            ("accessDenied", "processes.networkStatus.accessDenied"),
            ("noSlots", "processes.networkStatus.noSlots"),
            ("systemLoggersFull", "processes.networkStatus.noSlots"),
            ("sessionsFull", "processes.networkStatus.noSlots"),
            ("providerLimit", "processes.networkStatus.noSlots"),
            ("eventLoss", "processes.networkStatus.eventLoss"),
            ("other", "processes.networkStatus.failed"),
        ] {
            let sources = Sources::of(&json!({"localNetwork": state}));
            assert_eq!(sources.network_status.reason_key(), Some(key), "{state}");
            assert_eq!(sources.unavailable_label("network"), key, "{state}");
            assert_eq!(
                sources.unavailable_label("gpu"),
                "processes.columns.gpuUnavailable"
            );
        }
        let running = Sources::of(&json!({"processNetwork":true,"localNetwork":"running"}));
        assert_eq!(running.network_status, NetworkStatus::Running);
        assert_eq!(running.network_status.reason_key(), None);
    }

    #[test]
    fn every_selectable_column_has_entries_in_every_locale() {
        for locale in goodgood_core::i18n::Locale::ALL {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../locales")
                .join(locale.tag())
                .join("processes.json");
            let text = std::fs::read_to_string(path).unwrap();
            let catalog: serde_json::Value = serde_json::from_str(&text).unwrap();
            for column in DEFINITIONS {
                for key in ["label", "title"] {
                    assert!(
                        catalog["column"][column.key][key]
                            .as_str()
                            .is_some_and(|s| !s.is_empty()),
                        "{} {key}",
                        column.key
                    );
                }
            }
        }
    }

    #[test]
    fn column_presets_survive_a_restart_and_reject_invalid_names_and_sorts() {
        let mut columns = Preferences::default();
        columns.set_selected("signature", true);
        columns.auto_width = false;
        columns.widths.insert("name".into(), 260.);
        let mut presets = Presets::default();
        assert!(presets.insert(super::Preset {
            name: "  Network   view ".into(),
            columns: columns.clone(),
            sort: "net".into(),
            descending: true,
        }));
        assert_eq!(presets.items[0].name, "Network view");
        assert!(presets.get("network view").is_some());
        let serialized = serde_json::to_value(&presets).unwrap();
        let restored = Presets::parse(&serialized);
        assert_eq!(restored, presets);
        assert_eq!(restored.get("Network view").unwrap().sort, "net");
        assert_eq!(
            restored.get("Network view").unwrap().columns.widths["name"],
            260.
        );
        // A hidden sort column falls back to the name order.
        let mut hidden = columns.clone();
        hidden.set_selected("net", false);
        let parsed = Presets::parse(&json!({"items":[
            {"name":"","columns":{}},
            {"name":"Tuning","columns":hidden,"sort":"net","descending":true},
            {"name":"Unknown","columns":{},"sort":"missing","descending":true},
            {"name":"Tuning","columns":{},"sort":"cpu","descending":true}
        ]}));
        assert_eq!(parsed.items.len(), 2);
        assert_eq!(parsed.get("Tuning").unwrap().sort, "cpu");
        assert!(parsed.get("Tuning").unwrap().descending);
        assert_eq!(parsed.get("Unknown").unwrap().sort, "name");
        assert!(!parsed.get("Unknown").unwrap().descending);
        let mut full = Presets::default();
        for index in 0..MAX_PRESETS {
            assert!(full.insert(super::Preset {
                name: format!("preset {index}"),
                ..Default::default()
            }));
        }
        assert!(!full.insert(super::Preset {
            name: "extra".into(),
            ..Default::default()
        }));
        assert!(full.insert(super::Preset {
            name: "PRESET 0".into(),
            descending: true,
            ..Default::default()
        }));
        assert!(full.get("preset 0").unwrap().descending);
        assert!(full.remove("preset 0"));
        assert!(full.get("preset 0").is_none());
    }
}
