//! Environment variable and hosts file editor dialogs.
//!
//! Reads run without elevation through the host commands. Saves validate
//! first, keep the draft local until the Save button is pressed, and let the
//! host ask for UAC only when system variables or hosts require it.

use super::*;
use goodgood_core::editors::env::{self, ValueKind, Variable, VariableIssue};
use goodgood_core::editors::hosts::{self, HostsDocument, LineIssue, Severity};

#[derive(Default)]
pub(in crate::frontend) struct Editors {
    pub(in crate::frontend) env: Option<EnvEditor>,
    pub(in crate::frontend) hosts: Option<HostsEditor>,
}

pub(in crate::frontend) struct EnvEditor {
    pub scope: String,
    pub original: Vec<Variable>,
    pub draft: Vec<Variable>,
    pub selected: Option<usize>,
    pub path_selected: Option<usize>,
    pub issues: Vec<VariableIssue>,
    pub path_issues: Vec<env::PathFinding>,
    pub path_generation: u64,
    pub view: String,
    pub backups: Vec<Value>,
    pub preview: Option<Value>,
    pub loading: bool,
    pub backups_loading: bool,
    pub preview_loading: bool,
    pub busy: bool,
    pub error: Option<Value>,
    pub status: Option<String>,
    pub generation: u64,
}

impl EnvEditor {
    fn base(scope: String, original: Vec<Variable>, draft: Vec<Variable>) -> Self {
        let mut state = Self {
            scope,
            original,
            draft,
            selected: None,
            path_selected: None,
            issues: Vec::new(),
            path_issues: Vec::new(),
            path_generation: 0,
            view: "edit".into(),
            backups: Vec::new(),
            preview: None,
            loading: false,
            backups_loading: false,
            preview_loading: false,
            busy: false,
            error: None,
            status: None,
            generation: 0,
        };
        state.refresh_issues();
        state
    }

    pub(in crate::frontend) fn new(scope: &str) -> Self {
        Self::base(scope.into(), Vec::new(), Vec::new())
    }

    pub(in crate::frontend) fn from_load(scope: String, variables: Vec<Variable>) -> Self {
        Self::base(scope, variables.clone(), variables)
    }

    fn from_mock(mock: &Value) -> Option<Self> {
        let scope = match text(mock, "scope") {
            "system" => "system".to_owned(),
            _ => "user".to_owned(),
        };
        let variables: Vec<Variable> = serde_json::from_value(mock["variables"].clone()).ok()?;
        let original = if mock.get("original").is_some_and(|value| !value.is_null()) {
            serde_json::from_value(mock["original"].clone()).unwrap_or_else(|_| variables.clone())
        } else {
            variables.clone()
        };
        let mut state = Self::base(scope, original, variables);
        if let Some(index) = mock["selected"].as_u64() {
            state.select(index as usize);
        }
        if let Some(entry) = mock["pathSelected"].as_u64() {
            state.path_selected = Some(entry as usize);
        }
        if let Some(view) = mock["view"].as_str() {
            state.view = view.into();
        }
        if let Some(backups) = mock["backups"].as_array() {
            state.backups = backups.clone();
        }
        if let Some(preview) = mock.get("preview").filter(|value| !value.is_null()) {
            state.preview = Some(preview.clone());
        }
        if let Some(error) = mock.get("error").filter(|value| !value.is_null()) {
            state.error = Some(error.clone());
        }
        if let Some(issues) = mock.get("pathIssues")
            && let Ok(findings) = serde_json::from_value::<Vec<env::PathFinding>>(issues.clone())
        {
            state.path_issues = findings;
        }
        Some(state)
    }

    pub(in crate::frontend) fn is_path(variable: &Variable) -> bool {
        variable.name.trim().eq_ignore_ascii_case("PATH")
    }

    pub(in crate::frontend) fn selected_variable(&self) -> Option<&Variable> {
        self.selected.and_then(|index| self.draft.get(index))
    }

    pub(in crate::frontend) fn original_for(&self, variable: &Variable) -> Option<&Variable> {
        let lower = variable.name.to_lowercase();
        self.original
            .iter()
            .find(|original| original.name.to_lowercase() == lower)
    }

    pub(in crate::frontend) fn changed_count(&self) -> usize {
        let mut changed = 0;
        for variable in &self.draft {
            match self.original_for(variable) {
                Some(original)
                    if original.name == variable.name
                        && original.value == variable.value
                        && original.kind == variable.kind => {}
                _ => changed += 1,
            }
        }
        let draft_names: HashSet<String> = self
            .draft
            .iter()
            .map(|variable| variable.name.to_lowercase())
            .collect();
        for original in &self.original {
            if !draft_names.contains(&original.name.to_lowercase()) {
                changed += 1;
            }
        }
        changed
    }

    pub(in crate::frontend) fn dirty(&self) -> bool {
        self.changed_count() > 0
    }

    pub(in crate::frontend) fn refresh_issues(&mut self) {
        self.issues = env::validate_variables(&self.draft);
    }

    pub(in crate::frontend) fn blocking(&self) -> bool {
        !self.issues.is_empty()
    }

    pub(in crate::frontend) fn select(&mut self, index: usize) {
        if index >= self.draft.len() {
            self.selected = None;
            self.path_selected = None;
            return;
        }
        self.selected = Some(index);
        self.path_issues.clear();
        if Self::is_path(&self.draft[index]) {
            let count = env::split_path(&self.draft[index].value).len();
            self.path_selected = (count > 0).then_some(0);
        } else {
            self.path_selected = None;
        }
    }

    pub(in crate::frontend) fn add_variable(&mut self) {
        self.draft.push(Variable::new("", "", ValueKind::String));
        let index = self.draft.len() - 1;
        self.select(index);
        self.refresh_issues();
    }

    pub(in crate::frontend) fn delete_selected(&mut self) {
        let Some(index) = self.selected.filter(|index| *index < self.draft.len()) else {
            return;
        };
        self.draft.remove(index);
        if self.draft.is_empty() {
            self.selected = None;
            self.path_selected = None;
        } else {
            let next = index.min(self.draft.len() - 1);
            self.select(next);
        }
        self.refresh_issues();
    }

    pub(in crate::frontend) fn set_selected_name(&mut self, name: String) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(variable) = self.draft.get_mut(index) else {
            return;
        };
        if variable.name == name {
            return;
        }
        variable.name = name;
        self.refresh_issues();
    }

    pub(in crate::frontend) fn set_selected_value(&mut self, value: String) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(variable) = self.draft.get(index) else {
            return;
        };
        if variable.value == value {
            return;
        }
        let new_variable = self.original_for(variable).is_none();
        let expandable = env::expand_references(&value, &|_| None).1;
        let variable = &mut self.draft[index];
        variable.value = value;
        if new_variable && expandable {
            variable.kind = ValueKind::ExpandString;
        }
        self.refresh_issues();
    }

    pub(in crate::frontend) fn revert_selected(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(variable) = self.draft.get(index) else {
            return;
        };
        let Some(original) = self.original_for(variable).cloned() else {
            return;
        };
        let changed =
            self.draft[index].value != original.value || self.draft[index].kind != original.kind;
        if changed {
            self.draft[index].value = original.value;
            self.draft[index].kind = original.kind;
            self.refresh_issues();
            self.path_issues.clear();
        }
    }

    pub(in crate::frontend) fn reset_all(&mut self) {
        self.draft = self.original.clone();
        self.selected = None;
        self.path_selected = None;
        self.path_issues.clear();
        self.refresh_issues();
    }

    pub(in crate::frontend) fn path_entries(&self) -> Vec<String> {
        self.selected_variable()
            .map(|variable| env::split_path(&variable.value))
            .unwrap_or_default()
    }

    pub(in crate::frontend) fn set_path_entry(&mut self, entry: usize, text: String) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(variable) = self.draft.get(index) else {
            return;
        };
        let mut entries = env::split_path(&variable.value);
        let Some(slot) = entries.get_mut(entry) else {
            return;
        };
        if *slot == text {
            return;
        }
        *slot = text;
        self.draft[index].value = env::join_path(&entries);
        self.refresh_issues();
    }

    pub(in crate::frontend) fn add_path_entry(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(variable) = self.draft.get(index) else {
            return;
        };
        let mut entries = env::split_path(&variable.value);
        entries.push(String::new());
        self.draft[index].value = env::join_path(&entries);
        self.path_selected = Some(entries.len() - 1);
        self.refresh_issues();
        self.path_issues.clear();
    }

    pub(in crate::frontend) fn remove_path_entry(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(variable) = self.draft.get(index) else {
            return;
        };
        let Some(entry) = self.path_selected else {
            return;
        };
        let mut entries = env::split_path(&variable.value);
        if entry >= entries.len() {
            return;
        }
        entries.remove(entry);
        self.draft[index].value = env::join_path(&entries);
        self.path_selected = if entries.is_empty() {
            None
        } else {
            Some(entry.min(entries.len() - 1))
        };
        self.refresh_issues();
        self.path_issues.clear();
    }

    pub(in crate::frontend) fn set_preview_variables(&self) -> Vec<Variable> {
        self.preview
            .as_ref()
            .and_then(|preview| serde_json::from_value(preview["variables"].clone()).ok())
            .unwrap_or_default()
    }
}

pub(in crate::frontend) struct HostsEditor {
    pub document: HostsDocument,
    pub original_document: HostsDocument,
    pub original_raw_hex: Option<String>,
    pub selected: Option<usize>,
    pub issues: Vec<LineIssue>,
    pub view: String,
    pub backups: Vec<Value>,
    pub preview: Option<Value>,
    pub loading: bool,
    pub backups_loading: bool,
    pub preview_loading: bool,
    pub busy: bool,
    pub conflict: bool,
    pub error: Option<Value>,
    pub status: Option<String>,
    pub generation: u64,
}

impl HostsEditor {
    pub(in crate::frontend) fn new_loading() -> Self {
        let document = hosts::empty_document("");
        Self {
            original_document: document.clone(),
            document,
            original_raw_hex: None,
            selected: None,
            issues: Vec::new(),
            view: "edit".into(),
            backups: Vec::new(),
            preview: None,
            loading: true,
            backups_loading: false,
            preview_loading: false,
            busy: false,
            conflict: false,
            error: None,
            status: None,
            generation: 0,
        }
    }

    pub(in crate::frontend) fn from_load(document: HostsDocument, raw_hex: Option<String>) -> Self {
        let mut state = Self {
            original_document: document.clone(),
            document,
            original_raw_hex: raw_hex,
            selected: None,
            issues: Vec::new(),
            view: "edit".into(),
            backups: Vec::new(),
            preview: None,
            loading: false,
            backups_loading: false,
            preview_loading: false,
            busy: false,
            conflict: false,
            error: None,
            status: None,
            generation: 0,
        };
        state.refresh_issues();
        state
    }

    fn from_mock(mock: &Value) -> Option<Self> {
        let document: HostsDocument = serde_json::from_value(mock["document"].clone()).ok()?;
        let raw = mock
            .get("rawHex")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut state = Self::from_load(document, raw);
        if let Some(original) = mock
            .get("originalDocument")
            .filter(|value| !value.is_null())
            && let Ok(original) = serde_json::from_value::<HostsDocument>(original.clone())
        {
            state.original_document = original;
        }
        if let Some(index) = mock["selected"].as_u64() {
            state.select(index as usize);
        }
        if let Some(view) = mock["view"].as_str() {
            state.view = view.into();
        }
        if let Some(backups) = mock["backups"].as_array() {
            state.backups = backups.clone();
        }
        if let Some(preview) = mock.get("preview").filter(|value| !value.is_null()) {
            state.preview = Some(preview.clone());
        }
        if let Some(error) = mock.get("error").filter(|value| !value.is_null()) {
            state.error = Some(error.clone());
        }
        if boolean(mock, "conflict") {
            state.conflict = true;
        }
        state.loading = false;
        Some(state)
    }

    pub(in crate::frontend) fn refresh_issues(&mut self) {
        self.issues = hosts::validate(&self.document.lines);
    }

    pub(in crate::frontend) fn blocking(&self) -> bool {
        hosts::has_errors(&self.issues)
    }

    pub(in crate::frontend) fn dirty(&self) -> bool {
        self.document.lines != self.original_document.lines
            || self.document.encoding != self.original_document.encoding
    }

    pub(in crate::frontend) fn select(&mut self, index: usize) {
        if index < self.document.lines.len() {
            self.selected = Some(index);
        } else {
            self.selected = None;
        }
    }

    pub(in crate::frontend) fn set_line_text(&mut self, index: usize, text: String) {
        let Some(line) = self.document.lines.get_mut(index) else {
            return;
        };
        if line.text == text {
            return;
        }
        line.text = text;
        self.refresh_issues();
    }

    pub(in crate::frontend) fn add_line(&mut self) {
        let at = hosts::insert_line(&mut self.document.lines, self.selected);
        self.selected = Some(at);
        self.refresh_issues();
    }

    pub(in crate::frontend) fn delete_selected(&mut self) {
        let Some(index) = self
            .selected
            .filter(|index| *index < self.document.lines.len())
        else {
            return;
        };
        self.document.lines.remove(index);
        self.selected = if self.document.lines.is_empty() {
            None
        } else {
            Some(index.min(self.document.lines.len() - 1))
        };
        self.refresh_issues();
    }

    pub(in crate::frontend) fn reset_all(&mut self) {
        self.document = self.original_document.clone();
        self.conflict = false;
        self.selected = self
            .selected
            .filter(|index| *index < self.document.lines.len());
        self.refresh_issues();
    }

    pub(in crate::frontend) fn issues_for(&self, line: usize) -> Vec<&LineIssue> {
        self.issues
            .iter()
            .filter(|issue| issue.line == line)
            .collect()
    }

    pub(in crate::frontend) fn line_has_error(&self, line: usize) -> bool {
        self.issues
            .iter()
            .any(|issue| issue.line == line && issue.severity == Severity::Error)
    }

    pub(in crate::frontend) fn line_has_warning(&self, line: usize) -> bool {
        self.issues
            .iter()
            .any(|issue| issue.line == line && issue.severity == Severity::Warning)
    }

    pub(in crate::frontend) fn preview_lines(&self) -> Option<Vec<String>> {
        let preview = self.preview.as_ref()?;
        let text = preview["text"].as_str()?;
        Some(
            hosts::split_lines(text)
                .into_iter()
                .map(|line| line.text)
                .collect(),
        )
    }
}

pub(in crate::frontend) fn editor_issue_text(code: &str) -> String {
    let key = format!("editors.issue.{code}");
    let text = label(&key);
    if text == key {
        label("editors.issue.unknown")
    } else {
        text
    }
}

pub(in crate::frontend) fn editor_error_text(error: &Value) -> String {
    if let Some(text) = error.as_str() {
        return text.to_owned();
    }
    let code = error["code"].as_str().unwrap_or("");
    let mut message = if code.is_empty() {
        label("editors.error.generic")
    } else {
        let key = format!("editors.error.{code}");
        let text = label(&key);
        if text == key {
            label("editors.error.generic")
        } else {
            text
        }
    };
    if let Some(os) = error["osCode"].as_u64() {
        let hex = format!("0x{:08X}", os as u32);
        message = goodgood_core::i18n::format(
            "editors.error.withCode",
            &[
                ("message", &message as &dyn std::fmt::Display),
                ("code", &hex),
            ],
        );
    }
    if let Some(rollback) = error["rollbackOsCode"].as_u64() {
        let hex = format!("0x{:08X}", rollback as u32);
        message = goodgood_core::i18n::format(
            "editors.error.rollback",
            &[
                ("message", &message as &dyn std::fmt::Display),
                ("code", &hex),
            ],
        );
    }
    message
}

impl Desktop {
    fn set_form_value(&self, key: &str, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.forms.get(key).cloned()
            && input.read(cx).value().as_ref() != value
        {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    pub(in crate::frontend) fn sync_editor_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut values = Vec::new();
        if let Some(state) = self.ui.editors.env.as_ref() {
            let name = state
                .selected_variable()
                .map(|variable| variable.name.clone())
                .unwrap_or_default();
            let value = state
                .selected_variable()
                .map(|variable| variable.value.clone())
                .unwrap_or_default();
            let path = state
                .selected_variable()
                .filter(|variable| EnvEditor::is_path(variable))
                .zip(state.path_selected)
                .and_then(|(variable, entry)| env::split_path(&variable.value).get(entry).cloned())
                .unwrap_or_default();
            values.push(("envName", name));
            values.push(("envValue", value));
            values.push(("pathEntry", path));
        }
        if let Some(state) = self.ui.editors.hosts.as_ref() {
            let text = state
                .selected
                .and_then(|index| state.document.lines.get(index))
                .map(|line| line.text.clone())
                .unwrap_or_default();
            values.push(("hostsLine", text));
        }
        for (key, value) in values {
            self.set_form_value(key, &value, window, cx);
        }
    }

    fn subscribe_editor_input(
        &mut self,
        key: &'static str,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = initial.to_owned();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        self.forms.insert(key.into(), input.clone());
        self.ui.input_subscriptions.push(cx.subscribe_in(
            &input,
            window,
            move |this, input, event, window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let text = input.read(cx).value().to_string();
                match key {
                    "envName" => this.editor_env_name_changed(text, window, cx),
                    "envValue" => this.editor_env_value_changed(text, window, cx),
                    "pathEntry" => this.editor_path_entry_changed(text, window, cx),
                    "hostsLine" => this.editor_hosts_line_changed(text, window, cx),
                    _ => {}
                }
            },
        ));
    }

    pub(in crate::frontend) fn editor_prepare(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self.modal.as_ref() else {
            return;
        };
        let kind = modal.kind.clone();
        let id = modal.id;
        let mock = modal
            .args
            .get("mock")
            .filter(|value| value.is_object())
            .cloned();
        if kind == "envEditor" {
            let mut state = mock
                .as_ref()
                .and_then(EnvEditor::from_mock)
                .unwrap_or_else(|| {
                    let mut state = EnvEditor::new("user");
                    state.loading = true;
                    state
                });
            state.generation = id;
            let scope = state.scope.clone();
            let loading = state.loading;
            let is_path = state.selected_variable().is_some_and(EnvEditor::is_path);
            self.ui.editors.env = Some(state);
            self.subscribe_editor_input("envName", "", window, cx);
            self.subscribe_editor_input("envValue", "", window, cx);
            self.subscribe_editor_input("pathEntry", "", window, cx);
            self.sync_editor_inputs(window, cx);
            if loading {
                self.request(
                    "env_editor_load",
                    json!({"scope": scope, "generation": id}),
                    None,
                    window,
                    cx,
                );
            } else if is_path {
                self.request_env_path_check(window, cx);
            }
        } else if kind == "hostsEditor" {
            let mut state = mock
                .as_ref()
                .and_then(HostsEditor::from_mock)
                .unwrap_or_else(HostsEditor::new_loading);
            state.generation = id;
            let loading = state.loading;
            self.ui.editors.hosts = Some(state);
            self.subscribe_editor_input("hostsLine", "", window, cx);
            self.sync_editor_inputs(window, cx);
            if loading {
                self.request(
                    "hosts_editor_load",
                    json!({"generation": id}),
                    None,
                    window,
                    cx,
                );
            }
        }
    }

    pub(in crate::frontend) fn editor_closed(&mut self, kind: &str) {
        if kind == "envEditor" {
            self.ui.editors.env = None;
        } else if kind == "hostsEditor" {
            self.ui.editors.hosts = None;
        }
    }

    fn request_env_path_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.options.fixture.is_some() {
            return;
        }
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        let Some(variable) = state.selected_variable().cloned() else {
            state.path_issues.clear();
            return;
        };
        if !EnvEditor::is_path(&variable) {
            state.path_issues.clear();
            return;
        }
        state.path_generation = state.path_generation.wrapping_add(1).max(1);
        let path_generation = state.path_generation;
        let generation = state.generation;
        let entries = env::split_path(&variable.value);
        let variables = serde_json::to_value(&state.draft).unwrap_or(Value::Null);
        self.request(
            "env_editor_path_issues",
            json!({
                "entries": entries,
                "variables": variables,
                "generation": generation,
                "pathGeneration": path_generation,
            }),
            None,
            window,
            cx,
        );
    }

    pub(in crate::frontend) fn editor_env_name_changed(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        let Some(index) = state.selected else {
            return;
        };
        let Some(variable) = state.draft.get(index) else {
            return;
        };
        if variable.name == text {
            return;
        }
        let was_path = EnvEditor::is_path(variable);
        state.set_selected_name(text);
        let now_path = state.draft.get(index).is_some_and(EnvEditor::is_path);
        if was_path && now_path {
            // Keep the selected entry; only the spelling of the name changed.
        } else if now_path {
            let count = state
                .draft
                .get(index)
                .map(|variable| env::split_path(&variable.value).len())
                .unwrap_or(0);
            state.path_selected = (count > 0).then_some(0);
        } else {
            state.path_selected = None;
            state.path_issues.clear();
        }
        self.sync_editor_inputs(window, cx);
        self.request_env_path_check(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_value_changed(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_path = {
            let Some(state) = self.ui.editors.env.as_mut() else {
                return;
            };
            let is_path = state.selected_variable().is_some_and(EnvEditor::is_path);
            state.set_selected_value(text);
            if is_path {
                let count = state
                    .selected_variable()
                    .map(|variable| env::split_path(&variable.value).len())
                    .unwrap_or(0);
                state.path_selected = if count == 0 {
                    None
                } else {
                    Some(state.path_selected.unwrap_or(0).min(count - 1))
                };
                state.path_issues.clear();
            }
            is_path
        };
        if is_path {
            self.request_env_path_check(window, cx);
        }
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_path_entry_changed(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self
            .ui
            .editors
            .env
            .as_ref()
            .and_then(|state| state.path_selected)
        else {
            return;
        };
        if let Some(state) = self.ui.editors.env.as_mut() {
            state.set_path_entry(entry, text);
            state.path_issues.clear();
        }
        self.request_env_path_check(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_line_changed(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.hosts.as_mut() else {
            return;
        };
        let Some(index) = state.selected else {
            return;
        };
        state.set_line_text(index, text);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_scope_clicked(
        &mut self,
        scope: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_ref() else {
            return;
        };
        if state.scope == scope {
            return;
        }
        if state.dirty() {
            let scope = scope.to_owned();
            self.ask(
                label("editors.env.unsavedSwitchTitle"),
                label("editors.env.unsavedSwitchBody"),
                label("editors.env.continue"),
                false,
                move |this, window, cx| this.editor_env_load_scope(&scope, window, cx),
                window,
                cx,
            );
        } else {
            self.editor_env_load_scope(scope, window, cx);
        }
    }

    pub(in crate::frontend) fn editor_env_load_scope(
        &mut self,
        scope: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = {
            let Some(state) = self.ui.editors.env.as_mut() else {
                return;
            };
            state.scope = scope.to_owned();
            state.generation = state.generation.wrapping_add(1).max(1);
            state.loading = true;
            state.error = None;
            state.status = None;
            state.view = "edit".into();
            state.backups.clear();
            state.preview = None;
            state.selected = None;
            state.path_selected = None;
            state.path_issues.clear();
            state.generation
        };
        self.sync_editor_inputs(window, cx);
        self.request(
            "env_editor_load",
            json!({"scope": scope, "generation": generation}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_select(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.select(index);
        self.sync_editor_inputs(window, cx);
        self.request_env_path_check(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_add_variable(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.add_variable();
        self.sync_editor_inputs(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_delete_variable(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.delete_selected();
        self.sync_editor_inputs(window, cx);
        self.request_env_path_check(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_revert_variable(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.revert_selected();
        self.sync_editor_inputs(window, cx);
        self.request_env_path_check(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_reset(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.reset_all();
        state.error = None;
        state.status = None;
        self.sync_editor_inputs(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_path_select(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.path_selected = Some(index);
        self.sync_editor_inputs(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_path_add(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.add_path_entry();
        self.sync_editor_inputs(window, cx);
        self.request_env_path_check(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_path_remove(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.remove_path_entry();
        self.sync_editor_inputs(window, cx);
        self.request_env_path_check(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_save(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        if state.busy || state.blocking() {
            return;
        }
        if !state.dirty() {
            state.status = Some(label("editors.env.unchanged"));
            window.refresh();
            cx.notify();
            return;
        }
        state.busy = true;
        state.error = None;
        state.status = Some(label("editors.env.saving"));
        let scope = state.scope.clone();
        let generation = state.generation;
        let original = serde_json::to_value(&state.original).unwrap_or(Value::Null);
        let draft = serde_json::to_value(&state.draft).unwrap_or(Value::Null);
        self.request(
            "env_editor_save",
            json!({
                "scope": scope,
                "original": original,
                "draft": draft,
                "generation": generation,
            }),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_show_backups(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.view = "backups".into();
        state.backups.clear();
        state.backups_loading = true;
        state.preview = None;
        state.error = None;
        let scope = state.scope.clone();
        let generation = state.generation;
        self.request(
            "env_editor_backups",
            json!({"scope": scope, "generation": generation}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_preview_backup(
        &mut self,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.env.as_mut() else {
            return;
        };
        state.preview = None;
        state.preview_loading = true;
        state.error = None;
        let scope = state.scope.clone();
        let generation = state.generation;
        state.view = "preview".into();
        self.request(
            "env_editor_backup",
            json!({"scope": scope, "file": file, "generation": generation}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_restore(
        &mut self,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (scope, generation) = {
            let Some(state) = self.ui.editors.env.as_mut() else {
                return;
            };
            state.busy = true;
            state.error = None;
            state.status = Some(label("editors.env.restoring"));
            (state.scope.clone(), state.generation)
        };
        self.request(
            "env_editor_restore",
            json!({"scope": scope, "file": file, "generation": generation}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_env_ask_restore(
        &mut self,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(
            label("editors.env.backup.restoreConfirmTitle"),
            label("editors.env.backup.restoreConfirmBody"),
            label("editors.env.backup.restore"),
            false,
            move |this, window, cx| this.editor_env_restore(file.clone(), window, cx),
            window,
            cx,
        );
    }

    pub(in crate::frontend) fn editor_hosts_select(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.hosts.as_mut() else {
            return;
        };
        state.select(index);
        self.sync_editor_inputs(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_add_line(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.hosts.as_mut() else {
            return;
        };
        state.add_line();
        self.sync_editor_inputs(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_delete_line(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.hosts.as_mut() else {
            return;
        };
        state.delete_selected();
        self.sync_editor_inputs(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_reset(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.hosts.as_mut() else {
            return;
        };
        state.reset_all();
        state.error = None;
        state.status = None;
        self.sync_editor_inputs(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_load(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = {
            let Some(state) = self.ui.editors.hosts.as_mut() else {
                return;
            };
            state.generation = state.generation.wrapping_add(1).max(1);
            state.loading = true;
            state.error = None;
            state.conflict = false;
            state.status = None;
            state.view = "edit".into();
            state.backups.clear();
            state.preview = None;
            state.generation
        };
        self.request(
            "hosts_editor_load",
            json!({"generation": generation}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_reload_clicked(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty = self
            .ui
            .editors
            .hosts
            .as_ref()
            .is_some_and(HostsEditor::dirty);
        if dirty {
            self.ask(
                label("editors.hosts.reloadConfirmTitle"),
                label("editors.hosts.reloadConfirmBody"),
                label("editors.hosts.reload"),
                false,
                |this, window, cx| this.editor_hosts_load(window, cx),
                window,
                cx,
            );
        } else {
            self.editor_hosts_load(window, cx);
        }
    }

    pub(in crate::frontend) fn editor_hosts_save(
        &mut self,
        overwrite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.hosts.as_mut() else {
            return;
        };
        if state.busy || state.blocking() {
            return;
        }
        if !overwrite && !state.dirty() && !state.conflict {
            state.status = Some(label("editors.hosts.unchanged"));
            window.refresh();
            cx.notify();
            return;
        }
        state.busy = true;
        state.error = None;
        state.status = Some(label("editors.hosts.saving"));
        if overwrite {
            state.conflict = false;
        }
        let generation = state.generation;
        let document = serde_json::to_value(&state.document).unwrap_or(Value::Null);
        let expected = state.original_raw_hex.clone();
        self.request(
            "hosts_editor_save",
            json!({
                "document": document,
                "expectedRawHex": expected,
                "overwrite": overwrite,
                "generation": generation,
            }),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_show_backups(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.hosts.as_mut() else {
            return;
        };
        state.view = "backups".into();
        state.backups.clear();
        state.backups_loading = true;
        state.preview = None;
        state.error = None;
        let generation = state.generation;
        self.request(
            "hosts_editor_backups",
            json!({"generation": generation}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_preview_backup(
        &mut self,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.ui.editors.hosts.as_mut() else {
            return;
        };
        state.preview = None;
        state.preview_loading = true;
        state.error = None;
        state.view = "preview".into();
        let generation = state.generation;
        self.request(
            "hosts_editor_backup",
            json!({"file": file, "generation": generation}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_restore(
        &mut self,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = {
            let Some(state) = self.ui.editors.hosts.as_mut() else {
                return;
            };
            state.busy = true;
            state.error = None;
            state.status = Some(label("editors.hosts.restoring"));
            state.generation
        };
        self.request(
            "hosts_editor_restore",
            json!({"file": file, "generation": generation}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(in crate::frontend) fn editor_hosts_ask_restore(
        &mut self,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(
            label("editors.hosts.backup.restoreConfirmTitle"),
            label("editors.hosts.backup.restoreConfirmBody"),
            label("editors.hosts.backup.restore"),
            false,
            move |this, window, cx| this.editor_hosts_restore(file.clone(), window, cx),
            window,
            cx,
        );
    }

    pub(in crate::frontend) fn editor_command_completed(
        &mut self,
        command: &str,
        args: &Value,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = args["generation"].as_u64();
        match command {
            "env_editor_load" => {
                let accepted = self.ui.editors.env.as_ref().is_some_and(|state| {
                    generation == Some(state.generation)
                        && args["scope"].as_str() == Some(state.scope.as_str())
                });
                if !accepted {
                    return;
                }
                match result {
                    Ok(value) => {
                        let variables: Vec<Variable> =
                            serde_json::from_value(value["variables"].clone()).unwrap_or_default();
                        let (scope, status, view, generation) = {
                            let state = self.ui.editors.env.as_ref().unwrap();
                            (
                                state.scope.clone(),
                                state.status.clone(),
                                state.view.clone(),
                                state.generation,
                            )
                        };
                        let mut next = EnvEditor::from_load(scope, variables);
                        next.status = status;
                        next.view = view;
                        next.generation = generation;
                        self.ui.editors.env = Some(next);
                        self.sync_editor_inputs(window, cx);
                    }
                    Err(error) => {
                        if let Some(state) = self.ui.editors.env.as_mut() {
                            state.loading = false;
                            state.error = Some(error);
                        }
                    }
                }
            }
            "env_editor_save" => {
                let Some(state) = self.ui.editors.env.as_mut() else {
                    return;
                };
                if generation != Some(state.generation) {
                    return;
                }
                state.busy = false;
                match result {
                    Ok(value) => {
                        if boolean(&value, "changed") {
                            state.original = state.draft.clone();
                            state.status = Some(label("editors.env.saved"));
                            state.refresh_issues();
                            state.error = None;
                        } else {
                            state.status = Some(label("editors.env.unchanged"));
                            state.error = None;
                        }
                    }
                    Err(error) => {
                        state.status = None;
                        state.error = Some(error);
                    }
                }
            }
            "env_editor_restore" => {
                let Some(state) = self.ui.editors.env.as_mut() else {
                    return;
                };
                if generation != Some(state.generation) {
                    return;
                }
                state.busy = false;
                match result {
                    Ok(value) => {
                        state.status = Some(label(if boolean(&value, "changed") {
                            "editors.env.restored"
                        } else {
                            "editors.env.unchanged"
                        }));
                        state.error = None;
                        state.view = "edit".into();
                        state.loading = true;
                        let scope = state.scope.clone();
                        let generation = state.generation;
                        self.request(
                            "env_editor_load",
                            json!({"scope": scope, "generation": generation}),
                            None,
                            window,
                            cx,
                        );
                    }
                    Err(error) => {
                        state.busy = false;
                        state.status = None;
                        state.error = Some(error);
                    }
                }
            }
            "env_editor_backups" => {
                let Some(state) = self.ui.editors.env.as_mut() else {
                    return;
                };
                if generation != Some(state.generation) {
                    return;
                }
                state.backups_loading = false;
                match result {
                    Ok(value) => {
                        state.backups = value.as_array().cloned().unwrap_or_default();
                        state.error = None;
                    }
                    Err(error) => {
                        state.error = Some(error);
                    }
                }
            }
            "env_editor_backup" => {
                let Some(state) = self.ui.editors.env.as_mut() else {
                    return;
                };
                if generation != Some(state.generation) {
                    return;
                }
                state.preview_loading = false;
                match result {
                    Ok(value) => {
                        state.preview = Some(value);
                        state.error = None;
                    }
                    Err(error) => {
                        state.error = Some(error);
                    }
                }
            }
            "env_editor_path_issues" => {
                let Some(state) = self.ui.editors.env.as_mut() else {
                    return;
                };
                if generation != Some(state.generation)
                    || args["pathGeneration"].as_u64() != Some(state.path_generation)
                {
                    return;
                }
                match result {
                    Ok(value) => {
                        state.path_issues = serde_json::from_value::<Vec<env::PathFinding>>(value)
                            .unwrap_or_default();
                    }
                    Err(_) => {
                        state.path_issues.clear();
                    }
                }
            }
            "hosts_editor_load" => {
                let accepted = self
                    .ui
                    .editors
                    .hosts
                    .as_ref()
                    .is_some_and(|state| generation == Some(state.generation));
                if !accepted {
                    return;
                }
                match result {
                    Ok(value) => {
                        let Ok(document) =
                            serde_json::from_value::<HostsDocument>(value["document"].clone())
                        else {
                            if let Some(state) = self.ui.editors.hosts.as_mut() {
                                state.loading = false;
                                state.error = Some(json!({"code": "invalidRequest"}));
                            }
                            return;
                        };
                        let raw_hex = value["rawHex"].as_str().map(str::to_owned);
                        let (status, generation) = {
                            let state = self.ui.editors.hosts.as_ref().unwrap();
                            (state.status.clone(), state.generation)
                        };
                        let mut next = HostsEditor::from_load(document, raw_hex);
                        next.status = status;
                        next.generation = generation;
                        self.ui.editors.hosts = Some(next);
                        self.sync_editor_inputs(window, cx);
                    }
                    Err(error) => {
                        if let Some(state) = self.ui.editors.hosts.as_mut() {
                            state.loading = false;
                            state.error = Some(error);
                        }
                    }
                }
            }
            "hosts_editor_save" => {
                let Some(state) = self.ui.editors.hosts.as_mut() else {
                    return;
                };
                if generation != Some(state.generation) {
                    return;
                }
                state.busy = false;
                match result {
                    Ok(value) => {
                        if boolean(&value, "changed") {
                            state.original_document = state.document.clone();
                            state.document.exists = true;
                            state.original_raw_hex = hosts::encode(&state.document)
                                .ok()
                                .map(|bytes| goodgood_core::editors::encode_hex(&bytes));
                            state.status = Some(label("editors.hosts.saved"));
                            state.conflict = false;
                            state.error = None;
                            state.refresh_issues();
                        } else {
                            state.status = Some(label("editors.hosts.unchanged"));
                            state.conflict = false;
                            state.error = None;
                        }
                    }
                    Err(error) => {
                        if error["code"].as_str() == Some("conflict") {
                            state.conflict = true;
                            state.status = None;
                            state.error = None;
                        } else {
                            state.status = None;
                            state.error = Some(error);
                        }
                    }
                }
            }
            "hosts_editor_restore" => {
                let Some(state) = self.ui.editors.hosts.as_mut() else {
                    return;
                };
                if generation != Some(state.generation) {
                    return;
                }
                state.busy = false;
                match result {
                    Ok(value) => {
                        state.status = Some(label(if boolean(&value, "changed") {
                            "editors.hosts.restored"
                        } else {
                            "editors.hosts.unchanged"
                        }));
                        state.error = None;
                        state.view = "edit".into();
                        state.loading = true;
                        let generation = state.generation;
                        self.request(
                            "hosts_editor_load",
                            json!({"generation": generation}),
                            None,
                            window,
                            cx,
                        );
                    }
                    Err(error) => {
                        state.status = None;
                        state.error = Some(error);
                    }
                }
            }
            "hosts_editor_backups" => {
                let Some(state) = self.ui.editors.hosts.as_mut() else {
                    return;
                };
                if generation != Some(state.generation) {
                    return;
                }
                state.backups_loading = false;
                match result {
                    Ok(value) => {
                        state.backups = value.as_array().cloned().unwrap_or_default();
                        state.error = None;
                    }
                    Err(error) => {
                        state.error = Some(error);
                    }
                }
            }
            "hosts_editor_backup" => {
                let Some(state) = self.ui.editors.hosts.as_mut() else {
                    return;
                };
                if generation != Some(state.generation) {
                    return;
                }
                state.preview_loading = false;
                match result {
                    Ok(value) => {
                        state.preview = Some(value);
                        state.error = None;
                    }
                    Err(error) => {
                        state.error = Some(error);
                    }
                }
            }
            _ => return,
        }
        window.refresh();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{EnvEditor, HostsEditor};
    use goodgood_core::editors::env::{self, ValueKind, Variable};
    use goodgood_core::editors::hosts::{self, Encoding, HostsDocument, HostsLine};
    use serde_json::json;

    fn variable(name: &str, value: &str, kind: ValueKind) -> Variable {
        Variable::new(name, value, kind)
    }

    fn document(lines: &[(&str, &str)]) -> HostsDocument {
        HostsDocument {
            path: r"C:\Windows\System32\drivers\etc\hosts".into(),
            exists: true,
            encoding: Encoding::Utf8,
            lines: lines
                .iter()
                .map(|(text, ending)| HostsLine {
                    text: (*text).into(),
                    ending: (*ending).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn env_editor_edits_the_draft_and_keeps_the_original_for_revert() {
        let original = vec![
            variable("Path", r"C:\Windows", ValueKind::ExpandString),
            variable("TEMP", r"C:\Temp", ValueKind::String),
        ];
        let mut editor = EnvEditor::from_load("user".into(), original.clone());
        assert!(!editor.dirty());
        editor.select(0);
        assert_eq!(editor.path_entries(), vec![r"C:\Windows".to_owned()]);
        editor.add_path_entry();
        assert_eq!(
            editor.path_entries(),
            vec![r"C:\Windows".to_owned(), String::new()]
        );
        assert_eq!(editor.path_selected, Some(1));
        editor.set_path_entry(1, r"C:\Tools".into());
        assert_eq!(editor.draft[0].value, r"C:\Windows;C:\Tools");
        assert_eq!(editor.draft[0].kind, ValueKind::ExpandString);
        assert!(editor.dirty());
        assert_eq!(editor.changed_count(), 1);
        // The original snapshot is untouched until Save.
        assert_eq!(editor.original[0].value, r"C:\Windows");
        editor.revert_selected();
        assert_eq!(editor.draft[0].value, r"C:\Windows");
        assert!(!editor.dirty());
        editor.reset_all();
        assert_eq!(editor.original, original);
    }

    #[test]
    fn env_editor_blocks_bad_names_and_duplicates_but_not_path_warnings() {
        let mut editor = EnvEditor::from_load("user".into(), Vec::new());
        editor.add_variable();
        editor.set_selected_name("A=B".into());
        assert!(editor.blocking());
        assert!(editor.dirty());
        editor.set_selected_name("GOOD".into());
        assert!(!editor.blocking());
        editor.add_variable();
        editor.set_selected_name("good".into());
        assert!(editor.blocking());
        assert!(
            editor
                .issues
                .iter()
                .any(|issue| issue.code == "nameDuplicate")
        );
        // Deleting the second variable clears the duplicate.
        editor.delete_selected();
        assert!(!editor.blocking());
        // PATH findings are warnings and never set blocking issues.
        editor.reset_all();
        editor.draft = vec![variable(
            "PATH",
            r"C:\Windows;;C:\Windows",
            ValueKind::ExpandString,
        )];
        editor.select(0);
        editor.refresh_issues();
        assert!(!editor.blocking());
    }

    #[test]
    fn env_editor_new_values_with_references_use_expandable_strings() {
        let mut editor = EnvEditor::from_load("user".into(), Vec::new());
        editor.add_variable();
        editor.set_selected_name("NEW".into());
        editor.set_selected_value("%USERPROFILE%\\bin".into());
        assert_eq!(editor.draft[0].kind, ValueKind::ExpandString);
        // Existing variables keep their registry type even when edited.
        let mut existing = EnvEditor::from_load(
            "user".into(),
            vec![variable("PLAIN", "one", ValueKind::String)],
        );
        existing.select(0);
        existing.set_selected_value("%PLAIN%\\x".into());
        assert_eq!(existing.draft[0].kind, ValueKind::String);
        let mut expandable = EnvEditor::from_load(
            "user".into(),
            vec![variable("REF", "%A%", ValueKind::ExpandString)],
        );
        expandable.select(0);
        expandable.set_selected_value("plain".into());
        assert_eq!(expandable.draft[0].kind, ValueKind::ExpandString);
        assert_eq!(env::split_path(""), Vec::<String>::new());
    }

    #[test]
    fn hosts_editor_edits_lines_and_keeps_their_endings() {
        let loaded = document(&[("# hosts", "\r\n"), ("127.0.0.1 localhost", "")]);
        let mut editor = HostsEditor::from_load(loaded.clone(), Some("00".into()));
        assert!(!editor.dirty());
        editor.select(1);
        editor.add_line();
        assert_eq!(editor.selected, Some(2));
        assert_eq!(editor.document.lines.len(), 3);
        assert_eq!(editor.document.lines[1].ending, "\r\n");
        assert_eq!(editor.document.lines[2].ending, "");
        editor.set_line_text(2, "10.0.0.2 intranet.example".into());
        assert!(editor.dirty());
        assert!(editor.issues.is_empty());
        assert_eq!(editor.original_document, loaded);
        editor.delete_selected();
        assert_eq!(editor.document.lines.len(), 2);
        editor.reset_all();
        assert_eq!(editor.document, loaded);
        assert!(!editor.dirty());
    }

    #[test]
    fn hosts_editor_blocks_invalid_lines_and_warns_on_duplicates() {
        let mut editor = HostsEditor::from_load(
            document(&[("127.0.0.1 localhost", "\r\n"), ("bad line", "\r\n")]),
            None,
        );
        assert!(editor.blocking());
        assert!(editor.line_has_error(1));
        editor.set_line_text(1, "::1 localhost".into());
        assert!(!editor.blocking());
        assert!(editor.line_has_warning(1));
        assert!(!editor.line_has_error(1));
        // Long lines are errors.
        editor.set_line_text(1, "x".repeat(hosts::MAX_LINE_CHARS + 1));
        assert!(editor.blocking());
    }

    #[test]
    fn mock_states_carry_conflict_backups_and_backup_previews() {
        let env_mock = json!({
            "scope": "system",
            "variables": [
                {"name": "PATH", "value": "C:\\Windows", "kind": "expandString"}
            ],
            "view": "preview",
            "backups": [{"file": "env-1.json", "createdAt": 1700000000000u64, "count": 1}],
            "preview": {
                "file": "env-1.json",
                "createdAt": 1700000000000u64,
                "variables": [{"name": "A", "value": "1", "kind": "string"}]
            },
            "pathIssues": [{"index": 0, "code": "pathMissing"}],
            "selected": 0
        });
        let env = EnvEditor::from_mock(&env_mock).expect("env mock");
        assert_eq!(env.scope, "system");
        assert_eq!(env.view, "preview");
        assert_eq!(env.backups.len(), 1);
        assert_eq!(env.set_preview_variables().len(), 1);
        assert_eq!(env.path_issues[0].code, "pathMissing");
        assert!(env.selected_variable().is_some());

        let doc = document(&[("127.0.0.1 localhost", "\n")]);
        let hosts_mock = json!({
            "document": doc,
            "conflict": true,
            "view": "preview",
            "preview": {
                "file": "hosts-1.json",
                "createdAt": 1700000000000u64,
                "existed": true,
                "text": "# old\n127.0.0.1 localhost"
            }
        });
        let hosts = HostsEditor::from_mock(&hosts_mock).expect("hosts mock");
        assert!(hosts.conflict);
        assert_eq!(hosts.view, "preview");
        assert_eq!(
            hosts.preview_lines(),
            Some(vec!["# old".to_owned(), "127.0.0.1 localhost".to_owned()])
        );
    }
}
