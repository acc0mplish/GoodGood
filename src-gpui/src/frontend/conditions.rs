//! Quick process conditions and saved search, sort and condition presets.
//!
//! A condition is one rule over a process: elevated, unsigned, using the
//! network, or matching an enabled rule. Active conditions combine with AND.
//! The same conditions either hide processes that do not match or keep them
//! and highlight the rows that do. A saved search remembers the search text,
//! sort and conditions under a name and restores them together.

use super::*;
use goodgood_core::signatures::State as SignatureState;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeSet;
use widgets::Tone;

/// The preference storing active quick conditions.
pub(super) const CONDITIONS_PREFERENCE: &str = "processConditions";
/// The preference storing named search presets.
pub(super) const PRESETS_PREFERENCE: &str = "processSearchPresets";
const MAX_PRESETS: usize = 20;

/// A quick condition over a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::frontend) enum Condition {
    Elevated,
    Unsigned,
    Network,
    RuleMatch,
}

impl Condition {
    pub(in crate::frontend) const ALL: [Self; 4] = [
        Self::Elevated,
        Self::Unsigned,
        Self::Network,
        Self::RuleMatch,
    ];

    pub(in crate::frontend) fn key(self) -> &'static str {
        match self {
            Self::Elevated => "elevated",
            Self::Unsigned => "unsigned",
            Self::Network => "network",
            Self::RuleMatch => "ruleMatch",
        }
    }

    pub(in crate::frontend) fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|condition| condition.key() == value)
    }

    fn label(self) -> String {
        match self {
            Self::Elevated => label("processes.conditions.elevated"),
            Self::Unsigned => label("processes.conditions.unsigned"),
            Self::Network => label("processes.conditions.network"),
            Self::RuleMatch => label("processes.conditions.ruleMatch"),
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Elevated => "ShieldIcon",
            Self::Unsigned => "ShieldAlertIcon",
            Self::Network => "NetworkIcon",
            Self::RuleMatch => "RulesIcon",
        }
    }
}

/// Whether active conditions hide non-matching processes or highlight
/// matching ones in place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::frontend) enum ConditionMode {
    #[default]
    Hide,
    Highlight,
}

impl ConditionMode {
    pub(in crate::frontend) const ALL: [Self; 2] = [Self::Hide, Self::Highlight];

    pub(in crate::frontend) fn key(self) -> &'static str {
        match self {
            Self::Hide => "hide",
            Self::Highlight => "highlight",
        }
    }

    pub(in crate::frontend) fn parse(value: &str) -> Self {
        match value {
            "highlight" => Self::Highlight,
            _ => Self::Hide,
        }
    }

    fn label(self) -> String {
        match self {
            Self::Hide => label("processes.conditions.mode.hide"),
            Self::Highlight => label("processes.conditions.mode.highlight"),
        }
    }
}

/// The active quick conditions and how they apply.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::frontend) struct Conditions {
    pub active: BTreeSet<Condition>,
    pub mode: ConditionMode,
}

impl Serialize for Conditions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        json!({
            "active": self.active.iter().map(|condition| condition.key()).collect::<Vec<_>>(),
            "mode": self.mode.key(),
        })
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Conditions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(Self::parse(&value))
    }
}

impl Conditions {
    pub(in crate::frontend) fn load(prefs: &prefs::Prefs) -> Self {
        Self::parse(&prefs.get(CONDITIONS_PREFERENCE, Value::Null))
    }

    pub(in crate::frontend) fn parse(value: &Value) -> Self {
        let active = value["active"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .filter_map(Condition::parse)
                    .collect()
            })
            .unwrap_or_default();
        let mode = ConditionMode::parse(text(value, "mode"));
        Self { active, mode }
    }
}

/// The enabled rule executable names in the settings snapshot.
pub(in crate::frontend) fn rules_from_data(data: &HashMap<String, Value>) -> Vec<String> {
    let settings = data.get("settings").unwrap_or(&Value::Null);
    values(&settings["rules"])
        .iter()
        .filter(|rule| boolean(rule, "enabled"))
        .map(|rule| text(rule, "name").to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Matches processes against the active conditions.
pub(in crate::frontend) struct Matcher {
    active: Vec<Condition>,
    mode: ConditionMode,
    rules: Vec<String>,
}

impl Matcher {
    pub(in crate::frontend) fn new(conditions: &Conditions, rules: Vec<String>) -> Self {
        let active = Condition::ALL
            .into_iter()
            .filter(|condition| conditions.active.contains(condition))
            .collect();
        Self {
            active,
            mode: conditions.mode,
            rules,
        }
    }

    fn active(&self) -> bool {
        !self.active.is_empty()
    }

    /// Whether non-matching processes are hidden.
    pub(in crate::frontend) fn filters(&self) -> bool {
        self.active() && self.mode == ConditionMode::Hide
    }

    /// Whether matching rows are highlighted in place.
    pub(in crate::frontend) fn highlights(&self) -> bool {
        self.active() && self.mode == ConditionMode::Highlight
    }

    /// Whether `process` meets every active condition; true with none.
    pub(in crate::frontend) fn matches(&self, process: &Value) -> bool {
        self.active
            .iter()
            .all(|condition| matches_condition(*condition, process, &self.rules))
    }
}

fn matches_condition(condition: Condition, process: &Value, rules: &[String]) -> bool {
    match condition {
        Condition::Elevated => boolean(process, "elevated"),
        Condition::Unsigned => super::signatures::from_process(process)
            .is_some_and(|info| info.state == SignatureState::Unsigned),
        Condition::Network => {
            model::process_metric(process, "netSent").unwrap_or(0.) > 0.
                || model::process_metric(process, "netReceived").unwrap_or(0.) > 0.
                || !values(&process["listeningPorts"]).is_empty()
        }
        Condition::RuleMatch => {
            let name = text(process, "name");
            !name.is_empty()
                && rules
                    .iter()
                    .any(|rule| model::same_executable_name(name, rule))
        }
    }
}

/// A saved search: text, sort, quick conditions and pinned-only view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(in crate::frontend) struct SearchPreset {
    pub name: String,
    pub query: String,
    pub sort: String,
    pub descending: bool,
    pub conditions: Conditions,
    pub pinned_only: bool,
}

impl Default for SearchPreset {
    fn default() -> Self {
        Self {
            name: String::new(),
            query: String::new(),
            sort: "name".into(),
            descending: false,
            conditions: Conditions::default(),
            pinned_only: false,
        }
    }
}

/// Named search presets kept in preferences across restarts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(in crate::frontend) struct SearchPresets {
    pub items: Vec<SearchPreset>,
}

impl SearchPresets {
    pub(in crate::frontend) fn load(prefs: &prefs::Prefs) -> Self {
        Self::parse(&prefs.get(PRESETS_PREFERENCE, Value::Null))
    }

    pub(in crate::frontend) fn parse(value: &Value) -> Self {
        let raw = serde_json::from_value::<Self>(value.clone()).unwrap_or_default();
        let mut items: Vec<SearchPreset> = Vec::new();
        for mut preset in raw.items {
            let Some(name) = columns::preset_name(&preset.name) else {
                continue;
            };
            preset.name = name;
            preset.query = preset.query.trim().to_owned();
            if columns::definition(&preset.sort).is_none() {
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

    pub(in crate::frontend) fn get(&self, name: &str) -> Option<&SearchPreset> {
        let name = columns::preset_name(name)?;
        self.items
            .iter()
            .find(|item| item.name.eq_ignore_ascii_case(&name))
    }

    /// Adds `preset`, replacing one of the same name; false when full.
    pub(in crate::frontend) fn insert(&mut self, mut preset: SearchPreset) -> bool {
        let Some(name) = columns::preset_name(&preset.name) else {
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

    pub(in crate::frontend) fn remove(&mut self, name: &str) -> bool {
        let Some(name) = columns::preset_name(name) else {
            return false;
        };
        let before = self.items.len();
        self.items
            .retain(|item| !item.name.eq_ignore_ascii_case(&name));
        self.items.len() != before
    }
}

impl Desktop {
    fn rebuild_after_conditions(&mut self, cx: &mut Context<Self>) {
        self.rebuild_rows(false, cx);
        cx.notify();
    }

    /// Toggles one quick condition.
    pub(in crate::frontend) fn toggle_process_condition(
        &mut self,
        condition: Condition,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let mut conditions = Conditions::load(&self.prefs);
        if on {
            conditions.active.insert(condition);
        } else {
            conditions.active.remove(&condition);
        }
        self.prefs.set(CONDITIONS_PREFERENCE, conditions);
        self.rebuild_after_conditions(cx);
    }

    /// Chooses whether active conditions hide or highlight.
    pub(in crate::frontend) fn set_process_condition_mode(
        &mut self,
        mode: ConditionMode,
        cx: &mut Context<Self>,
    ) {
        let mut conditions = Conditions::load(&self.prefs);
        conditions.mode = mode;
        self.prefs.set(CONDITIONS_PREFERENCE, conditions);
        self.rebuild_after_conditions(cx);
    }

    /// Clears quick conditions and the pinned-only view.
    pub(in crate::frontend) fn clear_process_conditions(&mut self, cx: &mut Context<Self>) {
        self.prefs.set(CONDITIONS_PREFERENCE, Conditions::default());
        self.prefs.set(pins::PINNED_ONLY, false);
        self.rebuild_after_conditions(cx);
    }

    /// Restores a saved search, its sort, quick conditions and pinned-only view.
    pub(in crate::frontend) fn apply_search_preset(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(preset) = SearchPresets::load(&self.prefs).get(name).cloned() else {
            return;
        };
        self.query = preset.query.clone();
        self.search.update(cx, |search, cx| {
            search.set_value(preset.query.clone(), window, cx)
        });
        self.prefs.set(CONDITIONS_PREFERENCE, preset.conditions);
        self.prefs.set(pins::PINNED_ONLY, preset.pinned_only);
        self.sort_processes(&preset.sort, preset.descending, cx);
    }

    /// Saves the current search, sort, conditions and pinned-only view.
    pub(in crate::frontend) fn save_search_preset(&mut self, name: &str) -> Result<(), String> {
        let Some(name) = columns::preset_name(name) else {
            return Err(label("processes.searchPresets.invalid"));
        };
        let mut presets = SearchPresets::load(&self.prefs);
        let sort = if columns::definition(&self.sort).is_some() {
            self.sort.clone()
        } else {
            "name".into()
        };
        let preset = SearchPreset {
            name,
            query: self.query.trim().to_owned(),
            sort,
            descending: self.descending,
            conditions: Conditions::load(&self.prefs),
            pinned_only: self.pinned_only(),
        };
        if !presets.insert(preset) {
            return Err(label("processes.searchPresets.limit"));
        }
        self.prefs.set(PRESETS_PREFERENCE, presets);
        Ok(())
    }

    /// Deletes the named saved search.
    pub(in crate::frontend) fn delete_search_preset(&mut self, name: &str, cx: &mut Context<Self>) {
        let mut presets = SearchPresets::load(&self.prefs);
        if presets.remove(name) {
            self.prefs.set(PRESETS_PREFERENCE, presets);
            cx.notify();
        }
    }

    /// Opens the saved searches menu: apply, save or delete.
    pub(in crate::frontend) fn open_search_presets_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let presets = SearchPresets::load(&self.prefs);
        let mut items = Vec::new();
        if presets.items.is_empty() {
            items.push(
                MenuItem::new(label("processes.searchPresets.empty"), Action::CloseOverlay)
                    .disabled(true),
            );
        } else {
            for preset in &presets.items {
                items.push(
                    MenuItem::new(
                        preset.name.clone(),
                        Action::Preference("applySearchPreset".into(), json!(preset.name)),
                    )
                    .icon("SearchIcon"),
                );
            }
        }
        items.push(MenuItem::separator());
        items.push(
            MenuItem::new(
                label("processes.searchPresets.save"),
                Action::Dialog("savePreset".into(), json!({"kind": "search"})),
            )
            .icon("PlusIcon"),
        );
        if !presets.items.is_empty() {
            items.push(
                MenuItem::new(
                    label("processes.searchPresets.deleteMenu"),
                    Action::CloseOverlay,
                )
                .icon("TrashIcon")
                .submenu(
                    presets
                        .items
                        .iter()
                        .map(|preset| {
                            MenuItem::new(
                                preset.name.clone(),
                                Action::Preference("deleteSearchPreset".into(), json!(preset.name)),
                            )
                        })
                        .collect(),
                ),
            );
        }
        self.open_popup(items, window, cx);
    }

    /// The process list's quick condition chips, mode switch and saved
    /// searches.
    pub(in crate::frontend) fn conditions_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let conditions = Conditions::load(&self.prefs);
        let mut row = div().flex().items_center().gap(px(6.));
        for condition in Condition::ALL {
            let active = conditions.active.contains(&condition);
            row = row.child(self.filter_chip(
                format!("process-condition-{}", condition.key()),
                condition.label(),
                Some(condition.glyph()),
                active,
                Action::Preference(
                    "processCondition".into(),
                    json!({"condition": condition.key(), "on": !active}),
                ),
                cx,
            ));
        }
        row = row.child(
            self.segments(
                "process-condition-mode",
                ConditionMode::ALL
                    .into_iter()
                    .map(|mode| {
                        (
                            mode.label(),
                            None,
                            Action::Preference("processConditionMode".into(), json!(mode.key())),
                            conditions.mode == mode,
                        )
                    })
                    .collect(),
                cx,
            ),
        );
        row = row
            .child(
                self.btn_small(
                    "process-search-presets",
                    label("processes.searchPresets.menu"),
                    Some("FilterIcon"),
                    Tone::Plain,
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_search_presets_menu(window, cx)),
                ),
            )
            .child(
                self.btn_small(
                    "process-search-save",
                    String::new(),
                    Some("PlusIcon"),
                    Tone::Plain,
                )
                .accessibility_label(label("processes.searchPresets.save"))
                .tooltip(|window, cx| {
                    widgets::tooltip(label("processes.searchPresets.save"), window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_dialog("savePreset", json!({"kind": "search"}), window, cx)
                })),
            );
        if !conditions.active.is_empty() || self.pinned_only() {
            row = row.child(
                self.btn_small(
                    "process-conditions-clear",
                    label("processes.conditions.reset"),
                    Some("ResetIcon"),
                    Tone::Plain,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.preference("clearProcessConditions", json!(null), window, cx)
                })),
            );
        }
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Condition, ConditionMode, Conditions, Matcher, SearchPreset, SearchPresets};
    use serde_json::json;
    use std::collections::BTreeSet;

    fn process(value: serde_json::Value) -> serde_json::Value {
        value
    }

    #[test]
    fn conditions_match_elevation_signature_network_and_rules() {
        let rules = vec!["game.exe".to_owned()];
        let elevated = process(json!({"name":"a.exe","elevated":true}));
        let unsigned = process(json!({"name":"b.exe","signature":{"state":"unsigned"}}));
        let network = process(json!({"name":"c.exe","netReceived":1024}));
        let listening = process(json!({
            "name":"d.exe",
            "listeningPorts":[{"protocol":"tcp","address":"0.0.0.0","port":80}]
        }));
        let ruled = process(json!({"name":"GAME.EXE"}));
        let plain = process(json!({"name":"e.exe","elevated":false}));
        let cases = [
            (Condition::Elevated, &elevated, true),
            (Condition::Elevated, &plain, false),
            (Condition::Unsigned, &unsigned, true),
            (Condition::Unsigned, &plain, false),
            (Condition::Network, &network, true),
            (Condition::Network, &listening, true),
            (Condition::Network, &plain, false),
            (Condition::RuleMatch, &ruled, true),
            (Condition::RuleMatch, &plain, false),
        ];
        for (condition, target, expected) in cases {
            let mut conditions = Conditions::default();
            conditions.active.insert(condition);
            let matcher = Matcher::new(&conditions, rules.clone());
            assert_eq!(matcher.matches(target), expected, "{condition:?}");
        }
        // Several active conditions must all match.
        let mut both = Conditions::default();
        both.active.insert(Condition::Elevated);
        both.active.insert(Condition::Network);
        let matcher = Matcher::new(&both, Vec::new());
        assert!(matcher.matches(&process(json!({"elevated":true,"netSent":1}))));
        assert!(!matcher.matches(&elevated));
        // The same conditions hide or highlight by mode.
        let mut highlight = both.clone();
        highlight.mode = ConditionMode::Highlight;
        let matcher = Matcher::new(&highlight, Vec::new());
        assert!(matcher.highlights() && !matcher.filters());
        let plain_conditions = Conditions {
            mode: ConditionMode::Highlight,
            ..Default::default()
        };
        let matcher = Matcher::new(&plain_conditions, Vec::new());
        assert!(!matcher.highlights() && !matcher.filters() && matcher.matches(&plain));
    }

    #[test]
    fn condition_preferences_ignore_unknown_names_and_keep_known_ones() {
        let parsed = Conditions::parse(&json!({
            "active": ["unsigned", "unknown", "network", 3],
            "mode": "highlight"
        }));
        assert_eq!(
            parsed.active,
            BTreeSet::from([Condition::Unsigned, Condition::Network])
        );
        assert_eq!(parsed.mode, ConditionMode::Highlight);
        assert_eq!(
            Conditions::parse(&json!({"mode":"other"})).mode,
            ConditionMode::Hide
        );
        assert!(Conditions::parse(&json!(null)).active.is_empty());
    }

    #[test]
    fn search_presets_round_trip_and_restore_conditions_and_sort() {
        let mut conditions = Conditions::default();
        conditions.active.insert(Condition::RuleMatch);
        conditions.mode = ConditionMode::Highlight;
        let preset = SearchPreset {
            name: "  Tuning  ".into(),
            query: "  cpu>10 ".into(),
            sort: "cpu".into(),
            descending: true,
            conditions: conditions.clone(),
            pinned_only: true,
        };
        let mut presets = SearchPresets::default();
        assert!(presets.insert(preset));
        let serialized = serde_json::to_value(&presets).unwrap();
        let restored = SearchPresets::parse(&serialized);
        let found = restored.get("tuning").expect("restored");
        assert_eq!(found.name, "Tuning");
        assert_eq!(found.query, "cpu>10");
        assert_eq!(found.sort, "cpu");
        assert!(found.descending);
        assert!(found.pinned_only);
        assert_eq!(found.conditions, conditions);
        // Invalid entries and hidden sorts fall back safely.
        let mut parsed = SearchPresets::parse(&json!({"items":[
            {"name":"","query":"x"},
            {"name":"Odd","query":"y","sort":"missing","descending":true,
             "conditions":{"active":["elevated","bad"],"mode":"hide"}},
            {"name":"Odd","query":"z","sort":"mem","descending":false}
        ]}));
        assert_eq!(parsed.items.len(), 1);
        assert_eq!(parsed.get("Odd").unwrap().query, "z");
        assert_eq!(parsed.get("Odd").unwrap().sort, "mem");
        assert!(parsed.remove("odd"));
        assert!(parsed.get("odd").is_none());
    }
}
