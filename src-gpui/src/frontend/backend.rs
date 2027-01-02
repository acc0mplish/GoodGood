use super::*;
use widgets::ToastKind;
/// Set in `data` while the host refuses the automatic read of a disk until
/// it is read by hand (the last read may not have finished).
pub(in crate::frontend) fn disk_paused_key(index: u64) -> String {
    format!("diskPaused.{index}")
}
impl Desktop {
    pub(in crate::frontend) fn request(
        &mut self,
        command: &str,
        args: Value,
        cache: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cache.is_some_and(|key| {
            self.pending
                .values()
                .any(|p| p.cache.as_deref() == Some(key) && (key != "services" || p.args == args))
        }) {
            return;
        }
        if self.options.fixture.is_some() {
            if let Some(key) = cache
                && self.data.contains_key(key)
                && !command.starts_with("set_")
            {
                return;
            }
            if !matches!(
                command,
                "get_settings"
                    | "app_info"
                    | "set_interval"
                    | "set_paused"
                    | "update_status"
                    | "set_theme"
                    | "set_language"
                    | "set_hardware_acceleration"
                    | "set_desktop_monitor"
                    | "set_taskbar_monitor"
                    | "set_monitor_style"
                    | "set_profile_active"
                    | "set_profile_create"
                    | "set_profile_duplicate"
                    | "set_profile_rename"
                    | "set_profile_delete"
                    | "set_profile_reset"
                    | "reset_settings"
                    | "list_settings_backups"
                    | "create_settings_backup"
                    | "delete_settings_backup"
                    | "restore_settings_backup"
                    | "taskbar_monitors"
                    | "taskbar_monitor_status"
            ) {
                // Kept for the tests to read (`inspectLayout.skippedRequest`):
                // what a control asked for, in place of doing it.
                self.data.insert(
                    "skippedRequest".into(),
                    json!({"command": command, "args": args}),
                );
                return;
            }
        }
        self.next_request += 1;
        let id = self.next_request;
        self.pending.insert(
            id,
            Pending {
                command: command.into(),
                cache: cache.map(str::to_owned),
                args: args.clone(),
            },
        );
        let main = matches!(
            command,
            "get_settings"
                | "app_info"
                | "set_theme"
                | "set_language"
                | "set_interval"
                | "set_paused"
                | "set_hotkey"
                | "set_hotkey_enabled"
                | "set_kill_hotkey"
                | "set_kill_hotkey_enabled"
                | "set_mic_mute_hotkey"
                | "set_mic_mute_hotkey_enabled"
                | "set_next_playback_hotkey"
                | "set_next_playback_hotkey_enabled"
                | "set_next_recording_hotkey"
                | "set_next_recording_hotkey_enabled"
                // In order with the check started after it.
                | "audit_forget"
                | "suspend_hotkey"
                | "resume_hotkey"
                | "suspend_kill_hotkey"
                | "resume_kill_hotkey"
                | "suspend_mic_mute_hotkey"
                | "resume_mic_mute_hotkey"
                | "suspend_next_playback_hotkey"
                | "resume_next_playback_hotkey"
                | "suspend_next_recording_hotkey"
                | "resume_next_recording_hotkey"
                | "quit"
                | "task_manager_ready"
                | "ai_action_decide"
                | "apply_settings_import"
                | "reset_settings"
                | "restore_settings_backup"
        );
        if main {
            let result = crate::dispatch::invoke(&self.host, command, args);
            self.complete(id, result, window, cx);
        } else {
            let host = self.host.clone();
            let command = command.to_owned();
            std::thread::spawn(move || {
                let result = crate::dispatch::invoke(&host, &command, args);
                let _ = host.emit(
                    "command-response",
                    json!({"id":id,"ok":result.is_ok(),"value":result.unwrap_or_else(|e|e)}),
                );
            });
        }
    }
    /// Seeds the capture scope editor fields from the saved settings.
    fn sync_scope_forms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.data.get("settings").cloned().unwrap_or(Value::Null);
        let scope = super::traffic_scope::saved_scope(Some(&settings));
        self.traffic_scope_mode = scope.mode.key().to_owned();
        for (key, value) in [
            (
                "trafficTargetHosts",
                super::traffic_scope::join_hosts(&scope.target_hosts),
            ),
            (
                "trafficBypassHosts",
                super::traffic_scope::join_hosts(&scope.bypass_hosts),
            ),
        ] {
            if let Some(input) = self.forms.get(key) {
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            } else {
                let text = value.clone();
                let input = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(text, window, cx);
                    state
                });
                self.forms.insert(key.into(), input);
            }
        }
    }

    pub(in crate::frontend) fn complete(
        &mut self,
        id: u64,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending.remove(&id) else {
            return;
        };
        if pending.command.starts_with("env_editor_")
            || pending.command.starts_with("hosts_editor_")
        {
            self.editor_command_completed(&pending.command, &pending.args, result, window, cx);
            return;
        }
        if self.traffic_debug_complete(&pending.command, &pending.args, &result, window, cx) {
            return;
        }
        if pending.command == "start_folder_usage" {
            if let Err(error) = result {
                self.folder_usage_start_failed(&pending.args, &error, window, cx);
            }
            return;
        }
        if pending.command == "folder_usage_children" {
            self.folder_usage_listing_arrived(&pending.args, result, window, cx);
            return;
        }
        if pending.command == "watch_process"
            && pending.args["generation"].as_u64().unwrap_or(0)
                != self
                    .data
                    .get("watchGeneration")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
        {
            return;
        }
        // An answer for another range or moment is dropped. One history query of each
        // kind is in flight at a time, so the one for what is shown now may have been
        // held back while this one was read: forget it was sent and ask again.
        if pending.command == "history_series" {
            let query = self
                .data
                .get("historyQuery")
                .cloned()
                .unwrap_or(Value::Null);
            let stale = pending.args["range"] != self.history_range
                || pending.args["from"] != query["from"]
                || pending.args["to"] != query["to"]
                || pending.args["buckets"] != query["buckets"];
            if stale {
                self.data.remove("historyQuery");
                self.load_history(window, cx);
                return;
            }
        }
        if pending.command == "history_moment"
            && (pending.args["cursor"] != json!(self.history_cursor)
                || self.data.get("historyMomentAt") != Some(&pending.args["ts"]))
        {
            self.data.remove("historyMomentAt");
            self.load_history(window, cx);
            return;
        }
        if pending.command == "history_memory_trends" {
            let loaded = self
                .data
                .get("historyWindow")
                .cloned()
                .unwrap_or(Value::Null);
            if loaded["from"] != pending.args["from"] || loaded["to"] != pending.args["to"] {
                return;
            }
        }
        // A late acceptance of a proposal that had already expired is told to
        // the user; an ordinary answer or rejection needs no notice.
        if pending.command == "ai_action_decide" {
            if let Ok(value) = &result
                && let Some(outcome) = value.as_str()
                && matches!(outcome, "expired" | "missing")
            {
                let accepted = boolean(&pending.args, "accepted");
                let text = if accepted {
                    label("aiAccess.action.expiredAccept")
                } else {
                    label("aiAccess.action.expired")
                };
                self.notify_toast(ToastKind::Info, text);
                cx.notify();
            }
            return;
        }
        // A retry of the AI access status read carries no cache key so it is
        // never merged with a poll in flight; its answer is put where the
        // status card reads it.
        if pending.command == "ai_access_status" && pending.cache.is_none() {
            self.ui.busy.remove("aiAccessRetry");
            if self.page == "settings" && self.ai_access_enabled() {
                match result {
                    Ok(value) => {
                        self.data.insert("aiAccess".into(), value);
                        self.ui.errors.remove("aiAccessStatus");
                    }
                    Err(error) => {
                        let message = error.as_str().map(str::to_owned).unwrap_or_else(|| {
                            self.action_error(&pending.command, &pending.args, &error)
                        });
                        self.ui.errors.insert("aiAccessStatus".into(), message);
                    }
                }
                cx.notify();
            }
            return;
        }
        // A read that was in flight when the page was left or turned off is
        // dropped: the names in it are not kept.
        if pending.command == "list_containers"
            && (self.page != "containers" || !self.containers_enabled())
        {
            return;
        }
        if pending.command == "list_services"
            && pending.args["drivers"].as_bool().unwrap_or(false) != self.services_show_drivers()
        {
            return;
        }
        // A status read answered after the switch turned off or the page was
        // left is dropped: the folded cards keep nothing to copy.
        if pending.command == "ai_access_status"
            && (self.page != "settings" || !self.ai_access_enabled())
        {
            return;
        }
        if pending.command == "run_audit" {
            self.audit_arrived(result, window, cx);
            return;
        }
        if pending.command == "list_devices" {
            self.devices_arrived(result, window, cx);
            return;
        }
        // The reports are dropped by now; nothing is left to show.
        if pending.command == "audit_forget" {
            return;
        }
        // Chosen paths and where the evidence went are not kept with the other
        // data.
        if matches!(
            pending.command.as_str(),
            "audit_attach_pick" | "audit_capture" | "audit_evidence" | "audit_evidence_folder"
        ) || pending.cache.as_deref() == Some(audit::BEFORE_PICK)
        {
            self.audit_evidence_arrived(&pending.command, result, window, cx);
            return;
        }
        #[cfg(feature = "remediation")]
        if matches!(
            pending.command.as_str(),
            "audit_plan" | "audit_apply" | "audit_rollback"
        ) {
            self.audit_remedy_arrived(&pending.command, &pending.args, result, window, cx);
            return;
        }
        // The rows of an inspection are built off the UI thread from the reply
        // and kept by the dialog; the reply is not kept with the other data.
        if pending.command == "inspect_process" {
            if boolean(&pending.args, "details") {
                self.details_threads_arrived(&pending.args, result, cx);
            } else {
                self.inspect_arrived(&pending.args, result, cx);
            }
            return;
        }
        if pending.command == "audio_sessions" {
            self.audio_arrived(result, cx);
            return;
        }
        if matches!(
            pending.command.as_str(),
            "audio_set_muted" | "audio_set_volume"
        ) {
            // The next poll reflects the host's answer; a failure leaves the
            // optimistic state until then.
            cx.notify();
            return;
        }
        if pending.command == "file_hash" {
            let key = text(&pending.args, "key").to_owned();
            if self.file_hash_busy.as_deref() == Some(key.as_str()) {
                self.file_hash_busy = None;
            }
            let value = match result {
                Ok(value) => value,
                Err(error) => json!({"error": error.as_str().unwrap_or("unreadable")}),
            };
            if !key.is_empty() {
                self.file_hash.insert(key, value);
            }
            cx.notify();
            return;
        }
        if pending.command == "traffic_snapshot" {
            if let Ok(value) = result {
                self.traffic_arrived(value, window, cx);
            }
            return;
        }
        if pending.command == "capture_state_snapshot" {
            self.snapshot_captured(&pending.args, result, window, cx);
            return;
        }
        if pending.command == "compare_state_snapshots" {
            self.snapshot_compared(result, cx);
            return;
        }
        if pending.command == "save_state_snapshot" {
            self.snapshot_saved(result, cx);
            return;
        }
        if pending.command == "load_state_snapshot" {
            self.snapshot_loaded(result, cx);
            return;
        }
        if pending.command == "open_traffic_browser" {
            self.traffic_error = result.err().map(|error| {
                error
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| "browserUnavailable".into())
            });
            cx.notify();
            return;
        }
        if pending.command == "open_traffic_app" {
            self.traffic_error = result.err().and_then(|error| {
                let code = error
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| "launchFailed".into());
                (code != "cancelled").then_some(code)
            });
            cx.notify();
            return;
        }
        if pending.command == "check_traffic_ca" {
            match result {
                Ok(value) => {
                    self.traffic_error = None;
                    self.traffic_status = value;
                }
                Err(error) => {
                    self.traffic_error = Some(error.as_str().unwrap_or("checkFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "export_traffic_ca" {
            match result {
                Ok(value) => {
                    if value.as_bool() == Some(true) {
                        self.traffic_error = None;
                        self.notify_toast(
                            widgets::ToastKind::Success,
                            label("connections.traffic.ca.exported"),
                        );
                    }
                }
                Err(error) => {
                    self.traffic_error = Some(error.as_str().unwrap_or("exportFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "open_traffic_ca_folder" {
            match result {
                Ok(_) => self.traffic_error = None,
                Err(error) => {
                    self.traffic_error = Some(error.as_str().unwrap_or("folderFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "traffic_detail" {
            let id = pending.args["id"].as_u64();
            self.traffic_detail_loading = false;
            if id.is_some()
                && id == self.traffic_selected
                && let Ok(value) = result
            {
                let focus = self
                    .traffic_focus
                    .filter(|(focus_id, _)| Some(*focus_id) == id);
                if value.is_null() {
                    self.traffic_detail = None;
                    self.traffic_detail_id = None;
                    if focus.is_some() {
                        self.traffic_focus = None;
                        self.traffic_selected = None;
                        self.notify_toast(
                            widgets::ToastKind::Error,
                            label("aiAccess.traffic.flowMissing"),
                        );
                    }
                } else if focus
                    .and_then(|(_, time)| time)
                    .is_some_and(|time| value["summary"]["time"].as_u64() != Some(time))
                {
                    self.traffic_detail = None;
                    self.traffic_detail_id = None;
                    self.traffic_focus = None;
                    self.traffic_selected = None;
                    self.notify_toast(
                        widgets::ToastKind::Error,
                        label("aiAccess.traffic.flowMissing"),
                    );
                } else {
                    if self.traffic_tab == "frames"
                        && value["frames"]
                            .as_array()
                            .is_none_or(|frames| frames.is_empty())
                    {
                        self.traffic_tab = "request".into();
                    }
                    if self.traffic_tab == "sse" && !value["sse"].is_object() {
                        self.traffic_tab = "request".into();
                    }
                    self.traffic_detail = Some(value);
                    self.traffic_detail_id = id;
                    if self.traffic_ws_anchor.is_none()
                        && let Some(frames) = self.traffic_detail.as_ref().and_then(|detail| {
                            detail["frames"]
                                .as_array()
                                .filter(|frames| !frames.is_empty())
                        })
                    {
                        let dropped = self
                            .traffic_detail
                            .as_ref()
                            .and_then(|detail| detail["frameStats"]["dropped"].as_u64())
                            .unwrap_or(0);
                        let direction = self.traffic_ws_direction.clone();
                        self.traffic_ws_anchor = Some(super::pages::traffic::ws::latest_anchor(
                            frames,
                            dropped,
                            &direction,
                            super::pages::traffic::ws::PAGE_SIZE,
                        ));
                    }
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "export_traffic_har" {
            match result {
                Ok(value) if value.as_bool() == Some(true) => {
                    self.traffic_error = None;
                    self.notify_toast(
                        widgets::ToastKind::Success,
                        label("connections.traffic.harSaved"),
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    self.traffic_error =
                        Some(error.as_str().unwrap_or("harWriteFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "export_traffic_har_redacted" {
            match result {
                Ok(value) if value.as_bool() == Some(true) => {
                    self.traffic_error = None;
                    self.notify_toast(
                        widgets::ToastKind::Success,
                        label("connections.traffic.harSaved"),
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    self.traffic_error =
                        Some(error.as_str().unwrap_or("harWriteFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "export_traffic_diagnosis" {
            match result {
                Ok(value) if value.as_bool() == Some(true) => {
                    self.traffic_error = None;
                    self.notify_toast(
                        widgets::ToastKind::Success,
                        label("connections.traffic.diagnosisSaved"),
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    self.traffic_error =
                        Some(error.as_str().unwrap_or("diagnosisWriteFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "save_traffic_baseline" {
            match result {
                Ok(value) if value.as_bool() == Some(true) => {
                    self.traffic_error = None;
                    self.notify_toast(
                        widgets::ToastKind::Success,
                        label("connections.traffic.baselineSaved"),
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    self.traffic_error =
                        Some(error.as_str().unwrap_or("baselineWriteFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "compare_traffic_baseline" {
            match result {
                Ok(value) if value.is_object() => {
                    self.traffic_error = None;
                    self.traffic_baseline = Some(value);
                }
                Ok(_) => {}
                Err(error) => {
                    self.traffic_error =
                        Some(error.as_str().unwrap_or("baselineReadFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "set_traffic_known_services" {
            match result {
                Ok(value) => {
                    self.traffic_error = None;
                    if let Some(settings) =
                        self.data.get_mut("settings").and_then(Value::as_object_mut)
                    {
                        settings.insert("trafficKnownServices".into(), value);
                    }
                    if self.page == "network" && self.network_view != "connections" {
                        self.request(
                            "traffic_snapshot",
                            json!({"revision": self.traffic_revision}),
                            Some("traffic"),
                            window,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    self.traffic_error = Some(error.as_str().unwrap_or("failed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "set_traffic_capture_scope" {
            match result {
                Ok(value) => {
                    self.traffic_error = None;
                    self.traffic_scope_open = false;
                    if let Some(settings) =
                        self.data.get_mut("settings").and_then(Value::as_object_mut)
                    {
                        settings.insert("trafficScopeMode".into(), value["mode"].clone());
                        settings.insert("trafficTargetHosts".into(), value["targetHosts"].clone());
                        settings.insert("trafficBypassHosts".into(), value["bypassHosts"].clone());
                    }
                    self.sync_scope_forms(window, cx);
                }
                Err(error) => {
                    self.traffic_error = Some(error.as_str().unwrap_or("failed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "set_traffic_rules" {
            match result {
                Ok(value) => {
                    self.traffic_rules_error = None;
                    self.traffic_rules_errors = values(&value).to_vec();
                    if let Some(settings) =
                        self.data.get_mut("settings").and_then(Value::as_object_mut)
                    {
                        let rules = pending
                            .args
                            .get("rules")
                            .map(|rules| rules.as_array().cloned().unwrap_or_default())
                            .unwrap_or_default();
                        let stored: Vec<Value> = rules
                            .into_iter()
                            .filter(Value::is_object)
                            .take(goodgood_app::traffic::MAX_RULES)
                            .collect();
                        settings.insert("trafficRules".into(), Value::Array(stored));
                    }
                    if self.page == "network" && self.network_view != "connections" {
                        self.request(
                            "traffic_snapshot",
                            json!({"revision": self.traffic_revision}),
                            Some("traffic"),
                            window,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    self.traffic_rules_error =
                        Some(error.as_str().unwrap_or("invalidRules").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "set_traffic_baseline_limits" {
            match result {
                Ok(_) => {
                    self.traffic_error = None;
                    self.traffic_limits_open = false;
                    if let Some(settings) =
                        self.data.get_mut("settings").and_then(Value::as_object_mut)
                    {
                        for (argument, key) in [
                            ("latencyMs", "trafficBaselineLatencyMs"),
                            ("latencyPercent", "trafficBaselineLatencyPercent"),
                            ("errorRatePercent", "trafficBaselineErrorRatePercent"),
                        ] {
                            if let Some(value) = pending.args.get(argument).cloned() {
                                settings.insert(key.into(), value);
                            }
                        }
                    }
                }
                Err(error) => {
                    self.traffic_error = Some(error.as_str().unwrap_or("failed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "set_traffic_capture" {
            match result {
                Ok(value) => {
                    self.traffic_error = None;
                    self.traffic_capture_open = false;
                    if let Some(settings) =
                        self.data.get_mut("settings").and_then(Value::as_object_mut)
                    {
                        for (argument, key) in [
                            ("limit", "trafficCaptureLimit"),
                            ("clearOnStart", "trafficClearOnStart"),
                        ] {
                            if let Some(value) = pending.args.get(argument).cloned() {
                                settings.insert(key.into(), value);
                            }
                        }
                    }
                    if value.is_object() {
                        self.traffic_status = value;
                    }
                    if self.page == "network" && self.network_view == "traffic" {
                        self.request(
                            "traffic_snapshot",
                            json!({"revision": self.traffic_revision}),
                            Some("traffic"),
                            window,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    self.traffic_error =
                        Some(error.as_str().unwrap_or("invalidCaptureLimit").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "save_traffic_body" || pending.command == "save_traffic_frame" {
            match result {
                Ok(value) if value.as_bool() == Some(true) => {
                    self.traffic_error = None;
                    self.notify_toast(
                        widgets::ToastKind::Success,
                        label("connections.traffic.downloaded"),
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    self.traffic_error =
                        Some(error.as_str().unwrap_or("bodyWriteFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "import_traffic_har" {
            self.traffic_replaying = false;
            match result {
                Ok(value) => {
                    if let Some(count) = value.as_u64() {
                        self.traffic_error = None;
                        self.traffic_selected = None;
                        self.traffic_detail = None;
                        self.traffic_detail_id = None;
                        self.traffic_detail_loading = false;
                        self.traffic_compare = None;
                        self.traffic_diff = None;
                        self.traffic_collapsed.clear();
                        self.traffic_ws_anchor = None;
                        self.traffic_scroll = UniformListScrollHandle::new();
                        self.notify_toast(
                            widgets::ToastKind::Success,
                            tr!("connections.traffic.harImported", count = count),
                        );
                        if self.page == "network" && self.network_view != "connections" {
                            self.request(
                                "traffic_snapshot",
                                json!({"revision": self.traffic_revision}),
                                Some("traffic"),
                                window,
                                cx,
                            );
                        }
                    }
                }
                Err(error) => {
                    self.traffic_error = Some(error.as_str().unwrap_or("harReadFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "replay_traffic" {
            self.traffic_replaying = false;
            match result {
                Ok(value) => {
                    if let Some(id) = value.as_u64() {
                        self.traffic_error = None;
                        self.traffic_diff = None;
                        self.notify_toast(
                            widgets::ToastKind::Success,
                            label("connections.traffic.replayDone"),
                        );
                        if self.page == "network" && self.network_view != "connections" {
                            self.request(
                                "traffic_snapshot",
                                json!({"revision": self.traffic_revision}),
                                Some("traffic"),
                                window,
                                cx,
                            );
                        }
                        self.act(
                            Action::Traffic("select".into(), json!({"id": id})),
                            window,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    self.traffic_error = Some(error.as_str().unwrap_or("replayFailed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "diff_traffic" {
            match result {
                Ok(value) => {
                    self.traffic_error = None;
                    self.traffic_diff = Some(value);
                }
                Err(error) => {
                    self.traffic_diff = None;
                    self.traffic_error = Some(error.as_str().unwrap_or("failed").to_owned());
                }
            }
            cx.notify();
            return;
        }
        if pending.command == "container_details" {
            if self.page == "containers"
                && self.containers_enabled()
                && let Some(key) = pending.args["id"]
                    .as_str()
                    .map(|id| format!("containerDetail.{id}"))
            {
                let value = match result {
                    Ok(value) => value,
                    Err(error) => {
                        json!({"error": error.as_str().unwrap_or("failed")})
                    }
                };
                self.data.insert(key, value);
            }
            cx.notify();
            return;
        }
        if matches!(
            pending.command.as_str(),
            "start_traffic"
                | "stop_traffic"
                | "clear_traffic"
                | "install_traffic_ca"
                | "set_traffic_paused"
        ) {
            self.traffic_busy = false;
            match result {
                Ok(value) => {
                    self.traffic_error = None;
                    if pending.command == "clear_traffic" {
                        self.traffic_rows = Arc::new(Vec::new());
                        self.traffic_selected = None;
                        self.traffic_detail = None;
                        self.traffic_detail_id = None;
                        self.traffic_compare = None;
                        self.traffic_diff = None;
                        self.traffic_request_scroll = ScrollHandle::new();
                        self.traffic_response_scroll = ScrollHandle::new();
                        self.traffic_collapsed.clear();
                        self.traffic_ws_anchor = None;
                        self.traffic_revision = value["revision"].as_u64().unwrap_or(0);
                    }
                    let started_port = (pending.command == "start_traffic")
                        .then(|| value["port"].as_u64())
                        .flatten()
                        .filter(|port| (1..=65535).contains(port));
                    if let Some(port) = started_port {
                        self.prefs.set("trafficPort", port);
                        if let Some(input) = self.forms.get("trafficPort") {
                            input.update(cx, |input, cx| {
                                input.set_value(port.to_string(), window, cx);
                            });
                        }
                    }
                    self.traffic_status = value;
                    if self.page == "network" && self.network_view != "connections" {
                        self.request(
                            "traffic_snapshot",
                            json!({"revision": self.traffic_revision}),
                            Some("traffic"),
                            window,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    let code = error
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| "failed".into());
                    self.traffic_error = Some(code);
                }
            }
            cx.notify();
            return;
        }
        // The preview and the events belong to their dialogs, not to the data.
        if pending.command == "preview_rules" {
            self.rule_preview_arrived(&pending.args, result, cx);
            return;
        }
        if pending.command == "rule_events" {
            self.rule_events_arrived(&pending.args, result, cx);
            return;
        }
        if pending.command == "pick_window" {
            self.picker_pending = false;
            match result {
                Ok(value) => {
                    match pick_window::resolve(values(&self.snapshot["processes"]), &value) {
                        pick_window::Resolved::Process(process) => {
                            if !self.options.test {
                                crate::shell::show_main(&self.host);
                            }
                            self.reveal(&process, window, cx);
                        }
                        pick_window::Resolved::Cancelled => self
                            .notify_toast(ToastKind::Info, label("processes.pickWindow.cancelled")),
                        pick_window::Resolved::Empty => {
                            self.notify_toast(ToastKind::Info, label("processes.pickWindow.empty"))
                        }
                        pick_window::Resolved::Missing(pid) => self.notify_toast(
                            ToastKind::Error,
                            tr!("processes.pickWindow.missing", pid = pid),
                        ),
                    }
                }
                Err(error) => {
                    let message = error
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| {
                            error
                                .get("message")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .unwrap_or_else(|| label("processes.pickWindow.failed"));
                    self.notify_toast(ToastKind::Error, message);
                }
            }
            cx.notify();
            return;
        }
        match result {
            Ok(value) if pending.command == "list_connections" => {
                // The rows are built off the UI thread from the shared list
                // and installed when ready; an identical read changes nothing.
                if self.set_connections(value) {
                    self.note_new_connections(cx);
                    self.refresh_connections(cx);
                }
                return;
            }
            Ok(value) => {
                // Polling keeps external state current; identical read results do
                // not invalidate the process table or the rest of the desktop.
                if matches!(
                    pending.command.as_str(),
                    "desktop_shell"
                        | "list_services"
                        | "list_startup"
                        | "list_connections"
                        | "list_containers"
                        | "history_usage"
                        | "task_manager_status"
                        | "privileged_service_status"
                        | "ai_access_status"
                        | "update_status"
                        | "rule_stats"
                ) && pending
                    .cache
                    .as_ref()
                    .is_some_and(|key| self.data.get(key) == Some(&value))
                {
                    // A normal answer also clears a status read that failed.
                    if pending.command == "ai_access_status"
                        && self.ui.errors.remove("aiAccessStatus").is_some()
                    {
                        cx.notify();
                    }
                    return;
                }
                if pending.command == "history_series" {
                    self.data.insert(
                        "historyWindow".into(),
                        json!({"from":pending.args["from"],"to":pending.args["to"],"buckets":pending.args["buckets"]}),
                    );
                }
                let settings = pending.cache.as_deref() == Some("settings")
                    || (pending.command.starts_with("set_") && value.get("closeToTray").is_some());
                if pending.command == "disk_details"
                    && let Some(index) = pending.args["index"].as_u64()
                {
                    self.data.remove(&disk_paused_key(index));
                }
                if let Some(key) = pending.cache {
                    self.data.insert(key, value.clone());
                }
                if pending.command == "watch_process" {
                    self.data.remove("watchError");
                    self.data.insert("processWatch".into(), value.clone());
                }
                if pending.command == "history_series" {
                    self.history_answered(&pending.args, window, cx);
                    let loaded = self
                        .data
                        .get("historyWindow")
                        .cloned()
                        .unwrap_or(Value::Null);
                    if let (Some(from), Some(to)) = (loaded["from"].as_i64(), loaded["to"].as_i64())
                    {
                        self.data.remove("historyMemoryTrends");
                        self.request(
                            "history_memory_trends",
                            json!({"from": from, "to": to}),
                            Some("historyMemoryTrends"),
                            window,
                            cx,
                        );
                    }
                }
                if pending.command == "watch_process"
                    && matches!(
                        pending.args["action"]["op"].as_str(),
                        Some("start" | "startProgram")
                    )
                {
                    self.act(Action::Page("history".into()), window, cx);
                }
                if pending.command.starts_with("set_") && value.get("closeToTray").is_some() {
                    self.data.insert("settings".into(), value.clone());
                }
                // The monitors follow their settings wherever those changed,
                // with metrics chosen meanwhile still shown and sent next.
                if settings {
                    self.send_queued_metrics(window, cx);
                    self.sync_monitors(cx);
                }
                self.command_completed(&pending.command, &value, window, cx);
                if self.page == "network" {
                    // Its rows follow the list, its owners and how the page
                    // shows them: rebuilt only when one of those changed.
                    self.refresh_connections(cx);
                } else {
                    self.rebuild_rows(self.holds_order(), cx);
                }
            }
            Err(error) => {
                if pending.command == "disk_details" {
                    match error["code"].as_str() {
                        Some("readPaused") => {
                            if let Some(index) = pending.args["index"].as_u64() {
                                self.data.insert(disk_paused_key(index), json!(true));
                            }
                            cx.notify();
                            return;
                        }
                        Some("guardUnwritable") => {
                            self.notify_toast(
                                ToastKind::Error,
                                label("performance.disk.guardUnwritable"),
                            );
                            cx.notify();
                            return;
                        }
                        _ => {}
                    }
                }
                if pending.cache.as_deref() == Some("settings") {
                    self.send_queued_metrics(window, cx);
                }
                let message = error
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| self.action_error(&pending.command, &pending.args, &error));
                if pending.command == "watch_process" && pending.args["action"]["op"] == "status" {
                    self.data.insert("watchError".into(), json!(message));
                    cx.notify();
                    return;
                }
                self.command_failed(&pending.command, &pending.args, &error, message, window, cx);
            }
        }
        if self.modal.is_some() {
            window.refresh();
        }
        cx.notify();
    }
    pub(in crate::frontend) fn notifications(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for mut event in self.host.drain() {
            let started = Instant::now();
            // What ran, for the frame trace only.
            let what = gpui_kit::gpui::profiler::phase_trace_enabled()
                .then(|| match event.name.as_str() {
                    "command-response" => event.value["id"]
                        .as_u64()
                        .and_then(|id| self.pending.get(&id))
                        .map(|pending| pending.command.clone()),
                    "test-control" => event.value.as_object().map(|control| {
                        control
                            .keys()
                            .filter(|key| *key != "pointerOutside")
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(",")
                    }),
                    _ => None,
                })
                .flatten();
            match event.name.as_str() {
                "command-response" => self.complete(
                    event.value["id"].as_u64().unwrap_or(0),
                    // Taken, not copied: a list read can hold thousands of entries.
                    if event.value["ok"].as_bool().unwrap_or(false) {
                        Ok(event.value["value"].take())
                    } else {
                        Err(event.value["value"].take())
                    },
                    window,
                    cx,
                ),
                "update-status" => {
                    changed |= self.data.get("updates") != Some(&event.value);
                    self.data.insert("updates".into(), event.value);
                    self.refresh_tray(cx);
                }
                "goodgood-theme" => {
                    self.set_theme(event.value.as_bool().unwrap_or(false), window, cx);
                }
                "goodgood-language" => {
                    changed = true;
                    self.restyle_monitors(cx);
                }
                "goodgood-blur" => {
                    self.set_control_paused(false, window, cx);
                    self.hotkey_blur(window, cx);
                }
                "goodgood-restored" => self.restored(&event.value, window, cx),
                "goodgood-hotkey-changed" => self.hotkey_changed(window, cx),
                "goodgood-foreground-kill" => {
                    let outcome = text(&event.value, "outcome").to_owned();
                    let name = text(&event.value, "name").to_owned();
                    let kind = match outcome.as_str() {
                        "killed" => ToastKind::Success,
                        "accessDenied" | "failed" => ToastKind::Error,
                        _ => ToastKind::Info,
                    };
                    let message = match outcome.as_str() {
                        "protected" if name.is_empty() => {
                            label("shell.foregroundKill.protectedUnknown")
                        }
                        "protected" => tr!("shell.foregroundKill.protected", name = name),
                        "killed" => tr!("shell.foregroundKill.killed", name = name),
                        "accessDenied" => tr!("shell.foregroundKill.accessDenied", name = name),
                        "notFound" => tr!("shell.foregroundKill.notFound", name = name),
                        "failed" => tr!("shell.foregroundKill.failed", name = name),
                        _ => label("shell.foregroundKill.noWindow"),
                    };
                    self.notify_toast(kind, message);
                    changed = true;
                }
                "goodgood-show-update" => self.open_dialog("update", json!({}), window, cx),
                "goodgood-alert-notice" => self.open_alert_notice(&event.value, window, cx),
                "goodgood-tray-panel" => {
                    self.tray_flyout(super::tray::Kind::Panel, &event.value, window, cx)
                }
                "goodgood-tray-card" => self.tray_card(&event.value, window, cx),
                // Another window took the foreground from a panel that did not
                // take it (one opened from the hidden icons flyout).
                "goodgood-tray-dismiss" => self.close_tray_panel(cx),
                "goodgood-desktop-monitor" => self.desktop_monitor_event(&event.value, window, cx),
                "goodgood-taskbar-monitor" => self.taskbar_monitor_event(&event.value, window, cx),
                "goodgood-tray-warm" => {
                    self.schedule_tray_warm(event.value["soon"].as_bool() == Some(true), window, cx)
                }
                "goodgood-files-dropped" => {
                    if let Ok(paths) = serde_json::from_value::<Vec<String>>(event.value) {
                        changed = true;
                        self.accept_file_paths(paths, window, cx);
                    }
                }
                "goodgood-find-lockers" => {
                    if let Some(path) = event.value.as_str() {
                        changed = true;
                        self.accept_file_paths(vec![path.to_owned()], window, cx);
                    }
                }
                "goodgood-taskmgr-ready" => {
                    self.request("task_manager_ready", json!({}), None, window, cx)
                }
                "ai-access-proposal" => {
                    self.ai_action_proposal(event.value, window, cx);
                }
                "devices-changed" => self.devices_changed(window, cx),
                "dump-progress" => self.dump_progress(&event.value, window, cx),
                "folder-usage-progress" => self.folder_usage_progress(&event.value, window, cx),
                "folder-usage-done" => self.folder_usage_done(&event.value, window, cx),
                "test-control" => self.test_control(&event.value, window, cx),
                _ => {}
            }
            super::trace_work(&event.name, what.as_deref(), started);
        }
        if self.host.exit_code().is_some() {
            cx.quit();
            return;
        }
        if self.options.fixture.is_none() {
            let latest = self.host.state::<crate::Latest>().0.read().unwrap().clone();
            if let Some(snapshot) = latest
                && snapshot.seq != self.sequence
                && !self.snapshot_pending
            {
                self.snapshot_pending = true;
                let epoch = self.rows_epoch;
                let locale = goodgood_core::i18n::locale();
                let processes = self.page == "processes";
                let exited: Vec<Value> = if processes {
                    self.activity.exited_values().cloned().collect()
                } else {
                    Vec::new()
                };
                // The list the column widths measure, now and then.
                let measure = self.width_source(Some(tables::WIDTH_ROWS_EVERY));
                let pinned = if processes {
                    self.process_pins()
                } else {
                    HashSet::new()
                };
                let pinned_only = processes && self.pinned_only();
                let conditions_state = conditions::Conditions::load(&self.prefs);
                let rules = conditions::rules_from_data(&self.data);
                let options = (
                    self.view.clone(),
                    self.query.clone(),
                    self.sort.clone(),
                    self.descending,
                    self.expanded.clone(),
                    self.tree_expanded.clone(),
                    self.tree_folded.clone(),
                    self.sections.clone(),
                    self.hosted_services(),
                    self.visibility_rules("processes"),
                    self.user_grouping(),
                    self.user_folds.clone(),
                    pinned,
                    pinned_only,
                    conditions_state,
                    rules,
                    model::tree_depth(&self.prefs.get::<String>(model::TREE_DEPTH, "off".into())),
                    self.prefs.get::<bool>(model::TREE_SUBTREE_SUM, true),
                );
                let task = cx.background_executor().spawn(async move {
                    let start = Instant::now();
                    let model = serde_json::to_value(snapshot.as_ref()).expect("snapshot model");
                    let serialize_us = start.elapsed().as_micros() as u64;
                    let start = Instant::now();
                    let users = processes
                        .then(|| {
                            model::UserGroups::grouping(values(&model["sessions"]), options.10)
                        })
                        .flatten();
                    let rows = processes.then(|| {
                        let matcher = conditions::Matcher::new(&options.14, options.15.clone());
                        let options = model::ProcessOptions {
                            mode: &options.0,
                            query: &options.1,
                            sort: &options.2,
                            descending: options.3,
                            expanded: &options.4,
                            tree_expanded: &options.5,
                            tree_folded: &options.6,
                            tree_depth: options.16,
                            subtree_sums: options.17,
                            sections: &options.7,
                            hosted: &options.8,
                            visibility: options.9.as_ref(),
                            users: users.as_ref(),
                            user_folds: &options.11,
                            pinned: &options.12,
                            pinned_only: options.13,
                            conditions: Some(&matcher),
                            open: false,
                        };
                        if exited.is_empty() {
                            model::process_rows(values(&model["processes"]), options)
                        } else {
                            let mut processes = values(&model["processes"]).to_vec();
                            processes.extend(exited);
                            model::process_rows(&processes, options)
                        }
                    });
                    let open = measure.map(|source| source.build(&model));
                    (
                        model,
                        rows,
                        open,
                        serialize_us,
                        start.elapsed().as_micros() as u64,
                    )
                });
                cx.spawn_in(window, async move |this, cx| {
                    let (model, rows, open, serialize_us, group_us) = task.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        let started = Instant::now();
                        this.snapshot_pending = false;
                        this.work.serialize_us += serialize_us;
                        this.work.background_group_us += group_us;
                        let (rows, open) = if epoch == this.rows_epoch
                            && locale == goodgood_core::i18n::locale()
                        {
                            (rows, open)
                        } else {
                            (None, None)
                        };
                        let full = this.snapshot.is_null()
                            || this.snapshot["hardware"]["cpuSensors"]["state"]
                                != model["hardware"]["cpuSensors"]["state"];
                        this.accept_snapshot_prepared(model, rows, open, window, cx);
                        this.refresh_tray(cx);
                        this.refresh_monitors(cx);
                        super::trace_work("snapshot", None, started);
                        // Pick up the newest source sequence without accumulating a UI queue.
                        this.notifications(window, cx);
                        if this.list_page_entering(cx) {
                            // Only the status bar shows the sample there.
                            this.after_entrance(cx);
                        } else {
                            this.notify_snapshot(full, window, cx);
                        }
                    });
                })
                .detach();
            }
        }
        if !self.snapshot.is_null() && !self.first_frame {
            self.first_frame = true;
            self.first_frame_at = Some(Instant::now());
            // An administrator start counts as succeeded once data is on screen.
            crate::admin::painted();
            if self.host.state::<AppState>().task_manager_start {
                crate::commands::task_manager_ready(self.host.clone());
            }
        }
        self.check_welcome(window, cx);
        if self.first_frame {
            self.audit_continue(window, cx);
            if self.page == "logs" && self.logs.messages.is_none() {
                self.logs_open(window, cx);
            }
        }
        if changed {
            cx.notify();
        }
    }
    pub(in crate::frontend) fn accept_snapshot(
        &mut self,
        snapshot: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.accept_snapshot_prepared(snapshot, None, None, window, cx);
        // Fixture samples feed the monitors as live ones do.
        self.refresh_monitors(cx);
    }

    /// List data arrives through its own command/row notifications. A sample
    /// only changes the uncached status bar on these pages. Settings also read
    /// sensor state and live process icons for rules, so the page is drawn
    /// again there, as on the pages that show the sample. Only a change of
    /// sensor state, an open dialog, menu or drag, and a hidden window draw
    /// everything.
    pub(in crate::frontend) fn notify_snapshot(
        &mut self,
        full: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let status_only = matches!(
            self.page.as_str(),
            "services"
                | "startup"
                | "network"
                | "containers"
                | "audit"
                | "devices"
                | "logs"
                | "components"
                | "about"
        ) || (self.page == "settings"
            && values(&self.data["settings"]["rules"]).is_empty());
        let visible = self.host.get_window("main").is_some_and(|window| {
            window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
        });
        let quiet =
            !full && visible && self.modal.is_none() && self.popup.is_none() && self.drag.is_none();
        if quiet && status_only {
            window.request_view_redraw(cx.entity_id());
        } else if quiet && self.has_region(regions::RegionKind::Page) {
            // The sample shows in the page, with the regions inside it, and in
            // the status bar. The toolbar and the navigation read none of it:
            // they replay.
            if self.page == "processes" {
                self.details_threads_tick(window, cx);
                // The page places its regions and draws the list's scrollbar.
                // The list was told when its rows were installed; the cards
                // show every sample, the details pane what it follows.
                self.redraw_region(regions::RegionKind::Page, window);
                self.refresh_region(regions::RegionKind::Vitals, cx);
                if self.details_follow_sample() {
                    self.refresh_region(regions::RegionKind::Details, cx);
                }
            } else {
                self.refresh_region(regions::RegionKind::Page, cx);
            }
            window.request_view_redraw(cx.entity_id());
        } else {
            cx.notify();
        }
    }
    fn accept_snapshot_prepared(
        &mut self,
        snapshot: Value,
        rows: Option<Vec<Row>>,
        open: Option<tables::WidthRows>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chart_clock.borrow_mut().accept(
            number(&snapshot, "timestamp"),
            self.interval as f64,
            Instant::now(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
                * 1000.,
        );
        self.sequence = snapshot["seq"].as_u64().unwrap_or(self.sequence + 1);
        let start = Instant::now();
        self.timeline.push(&snapshot, self.interval as f64);
        self.sensor_layout.observe(&snapshot["hardware"]);
        self.observe_sensor_ranges(&snapshot["hardware"]);
        self.work.timeline_us += start.elapsed().as_micros() as u64;
        let previous = std::mem::replace(&mut self.snapshot, snapshot);
        self.apply_audio_to_snapshot();
        let previous_processes = (!previous.is_null()).then(|| values(&previous["processes"]));
        let enabled = self.prefs.get("processChanges", true);
        let exited_changed = self.activity.observe(
            previous_processes,
            values(&self.snapshot["processes"]),
            Instant::now(),
            enabled,
        );
        let icon_ids = values(&self.snapshot["processes"])
            .iter()
            .chain(self.activity.exited_values())
            .flat_map(|process| {
                [
                    process["icon"].as_u64(),
                    process["webView"]["hostIcon"].as_u64(),
                ]
                .into_iter()
                .flatten()
                .filter_map(|id| u32::try_from(id).ok())
            })
            .collect();
        self.ui
            .icons
            .borrow_mut()
            .synchronize(icon_ids, |id| self.icon_png(id), window, cx);
        let live = |key: &String| {
            self.activity.has_exited(key)
                || values(&self.snapshot["processes"])
                    .iter()
                    .any(|process| model::identity(process) == *key)
        };
        self.tree_expanded.retain(live);
        self.tree_folded.retain(live);
        if !previous.is_null() {
            cx.background_executor()
                .spawn(async move { drop(previous) })
                .detach();
        }
        if self.page == "processes" {
            // The list the column widths measure: built with the rows off
            // the UI thread when it was due, else here with each sample that
            // brought no rows (test samples, or rows dropped as stale).
            match open {
                Some(open) => self.keep_width_rows(open),
                None if rows.is_none() => self.refresh_width_rows(Some(Duration::ZERO), cx),
                None => {}
            }
            if exited_changed {
                self.rebuild_rows(self.holds_order(), cx);
            } else {
                self.rebuild_rows_prepared(self.holds_order(), rows, cx);
            }
        } else if self.page == "network" {
            // Connections take their owners' names and icons from the sample:
            // rebuilt off the UI thread, and only when those changed.
            self.refresh_connections(cx);
        }
        self.evaluate_alerts(window, cx);
    }
    /// The short tint a process row carries for a new or just-exited process.
    pub(in crate::frontend) fn row_emphasis(
        &self,
        row: &Row,
        animated: bool,
    ) -> Option<(activity::Kind, f32)> {
        if row.section.is_some() {
            return None;
        }
        self.activity
            .emphasis(&row.members, Instant::now(), animated)
    }
    /// Whether a connection row was first seen within the highlight window.
    pub(in crate::frontend) fn is_fresh_connection(&self, row: &Row) -> bool {
        if row.section.is_some() {
            return false;
        }
        self.recent_connections
            .get(&super::lists::connection_key(&row.raw))
            .is_some_and(|at| at.elapsed() < super::lists::RECENT_CONNECTION_HIGHLIGHT)
    }
    /// Whether the Containers page is turned on (`containers.page`, off until
    /// then; a stored value of another type reads as off).
    pub(in crate::frontend) fn containers_enabled(&self) -> bool {
        self.prefs.get(CONTAINERS_PREFERENCE, false)
    }
    /// Which of the optional pages are turned on.
    pub(in crate::frontend) fn optional_pages(&self) -> OptionalPages {
        OptionalPages {
            containers: self.containers_enabled(),
            audit: self.audit_enabled(),
            logs: self.logs_enabled(),
            devices: self.devices_enabled(),
        }
    }
    /// How often the visible page re-reads its list.
    pub(in crate::frontend) fn poll_interval(&self) -> Duration {
        Duration::from_millis(match self.page.as_str() {
            "services" | "processes" => 3000,
            "startup" => 10000,
            "network" if self.network_view != "connections" => 400,
            // The engine is asked for every container's statistics each
            // round: slower than the lists that cost one read.
            "containers" => 3000,
            _ => 2000,
        })
    }
    /// Once the window has been hidden or minimized for the chosen minutes
    /// (`memory.releaseHidden`, 0 for never), drops the chart textures and
    /// gives the process memory back. Showing the window rasters the charts
    /// again before its first frame.
    pub(in crate::frontend) fn release_hidden_memory(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (since, released) = *self.hidden_since.get_or_insert((Instant::now(), false));
        let minutes = self.release_hidden_minutes();
        if released || minutes == 0 || since.elapsed() < Duration::from_secs(minutes * 60) {
            return;
        }
        self.hidden_since = Some((since, true));
        charts::release_textures(window, cx);
        // The pointer reaching the tray icon makes it again before a click.
        self.release_tray(cx);
        crate::memory_pressure::release_process_memory();
    }
    /// The chosen `memory.releaseHidden`; a hand edit to a value on offer
    /// nowhere reads as the default.
    pub(in crate::frontend) fn release_hidden_minutes(&self) -> u64 {
        let minutes = self
            .prefs
            .get::<u64>("memory.releaseHidden", DEFAULT_RELEASE_HIDDEN_MINUTES);
        if RELEASE_HIDDEN_MINUTES.contains(&minutes) {
            minutes
        } else {
            DEFAULT_RELEASE_HIDDEN_MINUTES
        }
    }
    /// Reads the lists of the other table pages once, a second after the first
    /// snapshot, so that the first visit shows them at once instead of waiting
    /// for the read (cold, the service list alone took over a second). Each page
    /// still re-reads its list when shown; the process page already reads the
    /// services. The connection rows are built from the read off the UI thread
    /// (`refresh_connections`), so that the first visit does not build them.
    pub(in crate::frontend) fn prefetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prefetched
            || self
                .first_frame_at
                .is_none_or(|at| at.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        self.prefetched = true;
        let drivers = self.services_show_drivers();
        for (command, args, cache) in [
            ("list_services", json!({"drivers": drivers}), "services"),
            ("list_startup", json!({}), "startup"),
            ("list_connections", json!({}), "connections"),
        ] {
            let read = if cache == "connections" {
                self.connections.is_some()
            } else {
                self.data.contains_key(cache)
            };
            if !read {
                self.request(command, args, Some(cache), window, cx);
            }
        }
    }
    pub(in crate::frontend) fn poll_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page.as_str() {
            "processes" => {
                self.request("desktop_shell", json!({}), Some("desktopShell"), window, cx);
                let drivers = self.services_show_drivers();
                self.request(
                    "list_services",
                    json!({"drivers": drivers}),
                    Some("services"),
                    window,
                    cx,
                );
                self.poll_audio(window, cx);
                self.load_watch(window, cx);
            }
            "services" => {
                let drivers = self.services_show_drivers();
                self.request(
                    "list_services",
                    json!({"drivers": drivers}),
                    Some("services"),
                    window,
                    cx,
                );
                if let Some(name) = self.selected.get("services").cloned() {
                    self.request(
                        "service_dependencies",
                        json!({"name": name}),
                        Some("serviceDependencies"),
                        window,
                        cx,
                    );
                }
            }
            "startup" => self.request("list_startup", json!({}), Some("startup"), window, cx),
            "network" if self.network_view != "connections" => self.request(
                "traffic_snapshot",
                json!({"revision": self.traffic_revision}),
                Some("traffic"),
                window,
                cx,
            ),
            "network" => self.request(
                "list_connections",
                json!({}),
                Some("connections"),
                window,
                cx,
            ),
            // Only a page that is turned on and shown asks the engine; a page
            // left, or a window hidden, makes no call (`poll_page` runs only
            // while the window is visible).
            "containers" if self.containers_enabled() => {
                self.request("list_containers", json!({}), Some("containers"), window, cx)
            }
            "settings" => self.poll_settings(window, cx),
            "about" => self.poll_about(window, cx),
            "history" => self.load_history(window, cx),
            _ => {}
        }
    }
    /// The locale key of the search box placeholder on the current page.
    pub(in crate::frontend) fn search_placeholder(&self) -> &'static str {
        match self.page.as_str() {
            "services" => "services.search",
            "startup" => "startup.search",
            "network" if self.network_view != "connections" => "connections.traffic.search",
            "network" => "connections.search",
            "containers" => "containers.search",
            "audit" => "auditPage.search",
            "devices" => "devicesPage.search",
            "logs" => "logs.search",
            _ => "shell.search.processes",
        }
    }
    pub(in crate::frontend) fn action_error(
        &self,
        command: &str,
        args: &Value,
        error: &Value,
    ) -> String {
        let dump_command = matches!(command, "create_dump" | "dump_info");
        if !dump_command && let Some(message) = error["message"].as_str() {
            return message.into();
        }
        let kind = error
            .as_str()
            .or_else(|| error.get("kind").and_then(Value::as_str))
            .unwrap_or("failed");
        if command.contains("hotkey") {
            let shortcut = text(error, "shortcut");
            let issue = text(error, "issue");
            let reason = goodgood_core::i18n::format(
                &format!("settings.hotkey.issue.{issue}"),
                &[("shortcut", &shortcut), ("key", &shortcut)],
            );
            let key = format!("settings.hotkey.error.{kind}");
            let message = goodgood_core::i18n::format(
                &key,
                &[
                    ("shortcut", &shortcut),
                    ("reason", &reason),
                    ("code", &error["code"]),
                ],
            );
            if message != key {
                return message;
            }
        }
        let name = args["pid"]
            .as_u64()
            .and_then(|pid| {
                values(&self.snapshot["processes"])
                    .iter()
                    .find(|p| p["pid"].as_u64() == Some(pid))
                    .map(model::title)
            })
            .unwrap_or_else(|| text(args, "name").into());
        // The general `actions.error` texts are about ending a process;
        // suspending and the priority setters have their own wherever the
        // cause differs.
        let own = match command {
            "set_suspended" => Some("suspend"),
            "set_io_priority" => Some("ioPriority"),
            "set_memory_priority" => Some("memoryPriority"),
            "create_dump" | "dump_info" => Some("dump"),
            _ => None,
        };
        if let Some(action) = own {
            let key = format!("actions.{action}.error.{kind}");
            let reason = error["message"].as_str().unwrap_or_default();
            let result = goodgood_core::i18n::format(&key, &[("name", &name), ("error", &reason)]);
            if result != key {
                return result;
            }
        }
        if matches!(command, "set_startup_enabled" | "delete_startup_item") {
            let group = if command == "delete_startup_item" {
                "startup.delete.error"
            } else {
                "startup.toggle.error"
            };
            let scheduled = goodgood_core::startup::is_task_id(text(args, "id"));
            let elevated = boolean(&self.data["info"], "elevated");
            let told = startup_failure_kind(scheduled, elevated, kind);
            let key = format!("{group}.{told}");
            let result = goodgood_core::i18n::format(&key, &[("name", &name)]);
            if result != key {
                return result;
            }
        }
        let key = format!(
            "{}.{kind}",
            if command == "run_task" {
                "tasks.error"
            } else {
                "actions.error"
            }
        );
        let result = goodgood_core::i18n::format(&key, &[("name", &name)]);
        if result == key {
            error
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| tr!("app.invalidRequest"))
        } else {
            result
        }
    }
    /// The processes of the rows selected together, each once.
    pub(in crate::frontend) fn process_multi_members(&self) -> Vec<Value> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for row in self.rows.iter() {
            if row.section.is_none() && self.process_multi.contains(&row.key) {
                for member in &row.members {
                    if seen.insert(model::instance_key(member)) {
                        out.push(member.clone());
                    }
                }
            }
        }
        out
    }

    fn select_process_multi(
        &mut self,
        key: &str,
        control: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self
            .rows
            .iter()
            .position(|row| row.section.is_none() && row.key == key)
        else {
            return;
        };
        let keys: Vec<String> = self
            .rows
            .iter()
            .filter(|row| row.section.is_none())
            .map(|row| row.key.clone())
            .collect();
        let primary = if shift {
            let anchor = self
                .select_anchor
                .as_ref()
                .and_then(|anchor| keys.iter().position(|key| key == anchor))
                .or_else(|| {
                    self.selected
                        .get("processes")
                        .and_then(|selected| keys.iter().position(|key| key == selected))
                })
                .unwrap_or(target);
            let (low, high) = (anchor.min(target), anchor.max(target));
            self.process_multi = keys[low..=high].iter().cloned().collect();
            key.to_owned()
        } else if control {
            if !self.process_multi.remove(key) {
                self.process_multi.insert(key.to_owned());
            }
            if self.process_multi.is_empty() {
                self.selected.remove("processes");
                self.select_anchor = None;
                self.sync_table_selection(cx);
                self.configure_table(cx);
                cx.notify();
                return;
            }
            if self.selected.get("processes").map(String::as_str) == Some(key) {
                self.process_multi
                    .iter()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| key.to_owned())
            } else {
                key.to_owned()
            }
        } else {
            self.process_multi.clear();
            key.to_owned()
        };
        self.select_anchor = Some(key.to_owned());
        self.audit.revealed = None;
        self.selected.insert("processes".into(), primary.clone());
        self.last_select = Some((primary.clone(), Instant::now()));
        self.details_track(&primary, window, cx);
        self.inspect_follow_selection(window, cx);
        self.configure_table(cx);
        cx.notify();
    }

    fn select_all_processes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys: Vec<String> = self
            .rows
            .iter()
            .filter(|row| row.section.is_none())
            .map(|row| row.key.clone())
            .collect();
        if keys.is_empty() {
            return;
        }
        self.process_multi = keys.into_iter().collect();
        let first = self.rows[0].key.clone();
        self.select_anchor = Some(first.clone());
        self.selected.insert("processes".into(), first.clone());
        self.details_track(&first, window, cx);
        self.inspect_follow_selection(window, cx);
        self.configure_table(cx);
        cx.notify();
    }

    pub(in crate::frontend) fn act(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            Action::Sort(key) => {
                if !tables::sortable(&self.page, &key) {
                    return;
                }
                self.process_multi.clear();
                self.descending = if self.sort == key {
                    !self.descending
                } else {
                    tables::descending_first(&self.page, &key)
                };
                self.sort = key;
                self.sorts
                    .insert(self.page.clone(), (self.sort.clone(), self.descending));
                if let Some((key, value)) =
                    tables::sort_preference(&self.page, &self.sort, self.descending)
                {
                    self.prefs.set(&key, value);
                }
                self.rebuild_rows(false, cx);
            }
            Action::Show(page, query) => {
                self.process_multi.clear();
                if self.page == page {
                    self.query = query.clone();
                    self.search
                        .update(cx, |s, cx| s.set_value(query, window, cx));
                    self.rebuild_rows(false, cx);
                    cx.notify();
                } else if PAGES.iter().any(|p| p.0 == page) && self.optional_pages().shows(&page) {
                    // The page reads its search text back when it is shown.
                    self.queries.insert(page.clone(), query);
                    self.act(Action::Page(page), window, cx);
                }
            }
            Action::Page(page) => {
                if !PAGES.iter().any(|p| p.0 == page) || !self.optional_pages().shows(&page) {
                    return;
                }
                let was_logs = self.page == "logs";
                let was_devices = self.page == "devices";
                if self.page != page {
                    self.process_multi.clear();
                    self.select_anchor = None;
                    self.close_program_picker();
                    self.page_epoch = self.page_epoch.wrapping_add(1);
                    let index = |name: &str| PAGES.iter().position(|p| p.0 == name).unwrap_or(0);
                    self.page_direction = (index(&page) as f32 - index(&self.page) as f32).signum();
                    self.page_switched = Instant::now();
                    self.page_enter_pending = true;
                }
                self.sorts
                    .insert(self.page.clone(), (self.sort.clone(), self.descending));
                self.queries.insert(self.page.clone(), self.query.clone());
                // Names read from the engine are not kept once the page is
                // left; the page reads them again when it is shown.
                if self.page == "containers" && page != "containers" {
                    self.data.remove("containers");
                    self.data
                        .retain(|key, _| !key.starts_with("containerDetail."));
                }
                // Sensitive values are shown only until the page is left.
                self.audit.revealed = None;
                if self.page == "processes" && page != "processes" {
                    self.inspect_leave_page();
                }
                self.page = page;
                if was_logs && self.page != "logs" {
                    self.logs_leave();
                } else if !was_logs && self.page == "logs" {
                    self.logs_open(window, cx);
                }
                if was_devices && self.page != "devices" {
                    self.devices_leave();
                }
                let saved = self.sorts.get(&self.page).cloned().unwrap_or_else(|| {
                    if self.page == "processes" {
                        let sort: Value = self.prefs.get("sort", json!({"key":"cpu","desc":true}));
                        (text(&sort, "key").into(), boolean(&sort, "desc"))
                    } else {
                        tables::saved_sort(&self.page, &self.prefs)
                    }
                });
                self.sort = saved.0;
                self.descending = saved.1;
                self.table = self.tables.get(&self.page).map(|table| table.0.clone());
                self.table_frame = self.tables.get(&self.page).map(|table| table.1.clone());
                self.prefs.set("page", &self.page);
                self.query = self.queries.get(&self.page).cloned().unwrap_or_default();
                self.search
                    .update(cx, |s, cx| s.set_value(self.query.clone(), window, cx));
                self.sync_signature_checks();
                self.horizontal = 0.;
                self.drop_menu(cx);
                if !was_devices && self.page == "devices" {
                    self.devices_open(window, cx);
                }
                // The network page shows its last rows when they were built for
                // how it shows them now, without building thousands of rows
                // while it enters; newer ones replace them after the entrance.
                if !(self.page == "network" && self.show_kept_connections(cx)) {
                    self.rebuild_rows(false, cx);
                }
                self.list.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
                self.last_poll = Instant::now();
                self.poll_page(window, cx);
            }
            Action::View(view) => {
                self.process_multi.clear();
                self.view = view;
                self.prefs.set("view", &self.view);
                self.rebuild_rows(false, cx);
            }
            Action::MultiSelect(key, control, shift) => {
                if self.page == "processes" {
                    self.select_process_multi(&key, control, shift, window, cx);
                } else {
                    self.act(Action::Select(key), window, cx);
                }
            }
            Action::ClearMulti => {
                self.process_multi.clear();
                self.select_anchor = None;
                self.configure_table(cx);
                cx.notify();
            }
            Action::MultiAll => {
                if self.page == "processes" {
                    self.select_all_processes(window, cx);
                }
            }
            Action::Select(key) => {
                self.process_multi.clear();
                if !key.is_empty() {
                    self.select_anchor = Some(key.clone());
                } else {
                    self.select_anchor = None;
                }
                if key.is_empty()
                    || (self.page == "processes"
                        && self.selected.get(&self.page) == Some(&key)
                        && self.last_select.as_ref().is_some_and(|(prev, at)| {
                            prev == &key && at.elapsed() > Duration::from_millis(300)
                        }))
                {
                    self.selected.remove(&self.page);
                    self.last_select = None;
                } else {
                    // Sensitive values are shown for one selection only.
                    if self.selected.get(&self.page) != Some(&key) {
                        self.audit.revealed = None;
                    }
                    self.selected.insert(self.page.clone(), key.clone());
                    if self.page == "devices" {
                        self.devices.ports_open = false;
                    }
                    self.last_select = Some((key.clone(), Instant::now()));
                    if self.page == "processes" {
                        self.details_track(&key, window, cx);
                        self.inspect_follow_selection(window, cx);
                    }
                    if self.page == "containers" {
                        self.container_details_track(&key, window, cx);
                    }
                    if self.page == "services" {
                        self.request(
                            "service_dependencies",
                            json!({"name": key.clone()}),
                            Some("serviceDependencies"),
                            window,
                            cx,
                        );
                    }
                }
                if self.page == "processes" {
                    self.configure_table(cx);
                }
            }
            Action::Fold(key) => {
                if let Some(group) = key.strip_prefix("u:") {
                    // While searching every match shows: headings cannot fold.
                    if !self.query.trim().is_empty() {
                        return;
                    }
                    self.fold_user(group, !self.user_folds.contains(group));
                } else if let Some(section) = key.strip_prefix("s:") {
                    if !self.query.trim().is_empty() {
                        return;
                    }
                    // A category folds in every user's group at once.
                    let section = model::split_scope(section).0;
                    if !self.sections.remove(section) {
                        self.sections.insert(section.into());
                    }
                    self.prefs.set(
                        "collapsedSections",
                        self.sections.iter().collect::<Vec<_>>(),
                    );
                } else if self.page == "network" && self.network_view == "connections" {
                    if self.query.trim().is_empty() {
                        let group = key.strip_prefix("ng:").unwrap_or(&key).to_owned();
                        if !self.network_collapsed.remove(&group) {
                            self.network_collapsed.insert(group);
                        }
                        self.refresh_connections(cx);
                    }
                    return;
                } else if self.page == "containers" {
                    if self.query.trim().is_empty() {
                        let group = key.strip_prefix("cg:").unwrap_or(&key).to_owned();
                        if !self.containers_collapsed.remove(&group) {
                            self.containers_collapsed.insert(group);
                        }
                        self.rebuild_rows(false, cx);
                    }
                    return;
                } else if self.page == "devices" {
                    if self.devices.view == "tree" {
                        self.devices_tree_expand(&key, None, cx);
                    }
                    return;
                } else if self.view == "tree" {
                    if let Some(row) = self
                        .rows
                        .iter()
                        .find(|row| row.key == key && row.expandable)
                    {
                        self.act(Action::TreeExpand(key, !row.expanded), window, cx);
                    }
                    return;
                } else {
                    let set = &mut self.expanded;
                    if !set.remove(&key) {
                        set.insert(key);
                    }
                }
                // Rows unfolded under the pointer join the order it holds.
                self.rebuild_rows(self.holds_order(), cx);
            }
            Action::TreeExpand(key, expand) => {
                if self.page == "devices" {
                    self.devices_tree_expand(&key, Some(expand), cx);
                    return;
                }
                if self.page != "processes"
                    || self.view != "tree"
                    || !self.query.trim().is_empty()
                    || !self.rows.iter().any(|row| row.key == key && row.expandable)
                {
                    return;
                }
                if expand {
                    self.tree_folded.remove(&key);
                    self.tree_expanded.insert(key);
                } else {
                    self.tree_expanded.remove(&key);
                    self.tree_folded.insert(key);
                }
                self.rebuild_rows(self.holds_order(), cx);
            }
            Action::TreeExpandAll(expand) => {
                if self.page != "processes" || self.view != "tree" || !self.query.trim().is_empty()
                {
                    return;
                }
                let parents = model::tree_parents(values(&self.snapshot["processes"]));
                if expand {
                    self.tree_expanded = parents;
                    self.tree_folded.clear();
                } else {
                    self.tree_expanded.clear();
                    self.tree_folded = parents;
                }
                self.rebuild_rows(self.holds_order(), cx);
            }
            Action::Details(mode) => {
                self.set_details_mode(mode.unwrap_or(self.details_mode.next()));
                if self.details_shown()
                    && let Some(key) = self.selected.get("processes").cloned()
                {
                    self.details_track(&key, window, cx);
                }
            }
            Action::Pause => {
                self.paused = !self.paused;
                self.chart_clock
                    .borrow_mut()
                    .set_paused(self.paused || self.control_paused);
                self.request(
                    "set_paused",
                    json!({"paused":self.paused||self.control_paused}),
                    None,
                    window,
                    cx,
                );
            }
            Action::Interval(ms) => {
                self.interval = ms;
                self.prefs.set("interval", ms);
                self.request("set_interval", json!({"ms":ms}), None, window, cx);
            }
            Action::Device(device) => {
                // A device opened while hidden from the list returns to it.
                self.reveal_device(&device);
                self.device = device;
                self.prefs.set("perfDevice", &self.device);
                if self.page != "performance" {
                    self.act(Action::Page("performance".into()), window, cx);
                }
            }
            Action::CpuMode(mode) => {
                if mode == "details" {
                    self.cpu_page = "details".into();
                } else {
                    self.cpu_page = "overview".into();
                    self.cpu_mode = mode;
                    self.prefs.set("cpuMode", &self.cpu_mode);
                }
                self.prefs.set("cpuPage", &self.cpu_page);
            }
            Action::NetworkView(view) => {
                let view = super::pages::debug::normalize_network_view(&view);
                if self.network_view != view {
                    self.network_view = view.into();
                    self.prefs.set("networkView", &self.network_view);
                    self.traffic_error = None;
                    self.traffic_detail_loading = false;
                    if self.network_view != "connections" {
                        self.request(
                            "traffic_snapshot",
                            json!({"revision": self.traffic_revision}),
                            Some("traffic"),
                            window,
                            cx,
                        );
                    } else {
                        self.request(
                            "list_connections",
                            json!({}),
                            Some("connections"),
                            window,
                            cx,
                        );
                    }
                    self.last_poll = Instant::now();
                    cx.notify();
                }
            }
            Action::NetworkGrouped(grouped) => {
                if self.network_grouped != grouped {
                    self.network_grouped = grouped;
                    self.prefs.set("networkGrouped", grouped);
                    self.refresh_connections(cx);
                    cx.notify();
                }
            }
            Action::Connections(key) => match key.as_str() {
                "active" | "closed" => {
                    if self.connection_tab != key {
                        self.connection_tab = key.clone();
                        self.selected.remove("network");
                        self.connections_read = self.connections_read.wrapping_add(1);
                        if key == "closed" {
                            self.sort = "endedAt".into();
                            self.descending = true;
                        } else {
                            let (sort, descending) =
                                super::tables::saved_sort("network", &self.prefs);
                            self.sort = sort;
                            self.descending = descending;
                        }
                        self.refresh_connections(cx);
                    }
                }
                "clearClosed" => {
                    self.connection_history.clear();
                    self.connections_read = self.connections_read.wrapping_add(1);
                    self.refresh_connections(cx);
                }
                "closeAll" => {
                    let rows = self
                        .connections
                        .as_deref()
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let (targets, protected) = super::connection_actions::close_all_targets(rows);
                    if targets.is_empty() {
                        self.notify_toast(
                            widgets::ToastKind::Info,
                            label("connections.closeAll.none"),
                        );
                    } else {
                        let title = label("connections.menu.closeAll");
                        let body = tr!(
                            "connections.closeAll.body",
                            count = targets.len(),
                            protected = protected
                        );
                        let confirm = label("connections.menu.closeAll");
                        self.ask(
                            title,
                            body,
                            confirm,
                            true,
                            move |desktop, window, cx| {
                                desktop.request(
                                    "close_connections",
                                    json!({"targets": targets.clone()}),
                                    None,
                                    window,
                                    cx,
                                );
                            },
                            window,
                            cx,
                        );
                    }
                }
                _ => {}
            },
            Action::ContainerGrouped(grouped) => {
                if self.containers_grouped != grouped {
                    self.containers_grouped = grouped;
                    self.prefs.set("containers.grouped", grouped);
                    self.rebuild_rows(false, cx);
                    cx.notify();
                }
            }
            Action::Traffic(key, value) => match key.as_str() {
                "debugSection" => {
                    let section =
                        super::pages::debug::normalize_debug_section(value.as_str().unwrap_or(""));
                    self.debug_section = section.into();
                    self.prefs.set("apiDebugSection", &self.debug_section);
                }
                "pause" | "resume" => {
                    if self.traffic_busy || !boolean(&self.traffic_status, "running") {
                        return;
                    }
                    self.traffic_busy = true;
                    self.traffic_error = None;
                    self.request(
                        "set_traffic_paused",
                        json!({"paused": key == "pause"}),
                        None,
                        window,
                        cx,
                    );
                }
                "guide" => {
                    self.traffic_guide = !self.traffic_guide;
                    self.prefs.set("trafficGuide", self.traffic_guide);
                }
                "tab" => {
                    if let Some(tab) = value.as_str() {
                        self.traffic_tab = tab.to_owned();
                        self.traffic_detail_scroll = ScrollHandle::new();
                    }
                }
                "pretty" => {
                    self.traffic_pretty = value.as_bool().unwrap_or(!self.traffic_pretty);
                }
                "method" => {
                    self.traffic_method = value
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_ascii_uppercase();
                    self.traffic_scroll = UniformListScrollHandle::new();
                }
                "status" => {
                    self.traffic_status_class = super::pages::traffic::normalize_status_filter(
                        value.as_str().unwrap_or_default(),
                    );
                    self.traffic_scroll = UniformListScrollHandle::new();
                }
                "kind" => {
                    self.traffic_kind = super::pages::traffic_kind::normalize_kind_filter(
                        value.as_str().unwrap_or_default(),
                    );
                    self.traffic_scroll = UniformListScrollHandle::new();
                }
                "clearFilters" => {
                    self.query.clear();
                    self.search
                        .update(cx, |state, cx| state.set_value(String::new(), window, cx));
                    self.traffic_method.clear();
                    self.traffic_status_class.clear();
                    self.traffic_kind.clear();
                    self.traffic_scroll = UniformListScrollHandle::new();
                }
                "grouped" => {
                    self.traffic_grouped = value.as_bool().unwrap_or(!self.traffic_grouped);
                    self.prefs.set("trafficGrouped", self.traffic_grouped);
                    self.traffic_scroll = UniformListScrollHandle::new();
                }
                "group" => {
                    if let Some(host) = value.as_str()
                        && !host.is_empty()
                        && !self.traffic_collapsed.remove(host)
                    {
                        self.traffic_collapsed.insert(host.to_owned());
                    }
                }
                "collapseAll" => {
                    for row in self.traffic_rows.iter() {
                        let host = super::pages::traffic::row_host(row);
                        if !host.is_empty() {
                            self.traffic_collapsed.insert(host);
                        }
                    }
                }
                "expandAll" => {
                    self.traffic_collapsed.clear();
                }
                "copyCurl" => {
                    if let Some(detail) = &self.traffic_detail {
                        let command = super::pages::traffic::traffic_curl(detail);
                        if !command.is_empty() {
                            self.act(Action::Copy(command, "connections.copied.curl"), window, cx);
                        }
                    }
                }
                "exportHar" => {
                    self.traffic_error = None;
                    self.request("export_traffic_har", json!({}), None, window, cx);
                }
                "exportHarRedacted" => {
                    self.traffic_error = None;
                    self.request("export_traffic_har_redacted", json!({}), None, window, cx);
                }
                "exportDiagnosis" => {
                    self.traffic_error = None;
                    self.request("export_traffic_diagnosis", json!({}), None, window, cx);
                }
                "saveBaseline" => {
                    self.traffic_error = None;
                    self.request("save_traffic_baseline", json!({}), None, window, cx);
                }
                "compareBaseline" => {
                    self.traffic_error = None;
                    self.request("compare_traffic_baseline", json!({}), None, window, cx);
                }
                "clearBaseline" => {
                    self.traffic_baseline = None;
                }
                "diagnosisToggle" => {
                    self.traffic_diagnosis_open = !self.traffic_diagnosis_open;
                    self.prefs
                        .set("trafficDiagnosis", self.traffic_diagnosis_open);
                }
                "knownToggle" => {
                    self.traffic_known_open = !self.traffic_known_open;
                }
                "scopeToggle" => {
                    self.traffic_scope_open = !self.traffic_scope_open;
                    self.traffic_error = None;
                    if self.traffic_scope_open {
                        self.sync_scope_forms(window, cx);
                    }
                }
                "scopeMode" => {
                    self.traffic_scope_mode = if value.as_str() == Some("targeted") {
                        "targeted".into()
                    } else {
                        "all".into()
                    };
                }
                "scopeApply" => {
                    let target = self
                        .forms
                        .get("trafficTargetHosts")
                        .map(|input| input.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    let bypass = self
                        .forms
                        .get("trafficBypassHosts")
                        .map(|input| input.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    let scope = super::traffic_scope::draft_scope(
                        &self.traffic_scope_mode,
                        &target,
                        &bypass,
                    );
                    self.traffic_error = None;
                    self.request(
                        "set_traffic_capture_scope",
                        json!({
                            "mode": scope.mode.key(),
                            "targetHosts": scope.target_hosts,
                            "bypassHosts": scope.bypass_hosts,
                        }),
                        None,
                        window,
                        cx,
                    );
                }
                "scopeClose" => {
                    self.traffic_scope_open = false;
                }
                "findingFilter" => {
                    if let Some(query) = value["query"].as_str() {
                        self.query = query.to_owned();
                        self.traffic_method.clear();
                        self.traffic_status_class.clear();
                        self.traffic_kind.clear();
                        self.traffic_scroll = UniformListScrollHandle::new();
                    }
                }
                "hostFilter" => {
                    if let Some(host) = value.as_str()
                        && !host.is_empty()
                    {
                        self.query = format!("host:{host}");
                        self.traffic_method.clear();
                        self.traffic_status_class.clear();
                        self.traffic_kind.clear();
                        self.traffic_scroll = UniformListScrollHandle::new();
                    }
                }
                "hostAll" => {
                    if self.query.trim().starts_with("host:") {
                        self.query.clear();
                        self.traffic_scroll = UniformListScrollHandle::new();
                    }
                }
                "toggleKnown" => {
                    let Some(host) = value.as_str().filter(|host| !host.is_empty()) else {
                        return;
                    };
                    let mut hosts: Vec<String> = self
                        .data
                        .get("settings")
                        .and_then(|settings| settings["trafficKnownServices"].as_array())
                        .map(|list| {
                            list.iter()
                                .filter_map(|value| value.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    let host = host.to_ascii_lowercase();
                    if let Some(index) = hosts.iter().position(|known| known == &host) {
                        hosts.remove(index);
                    } else {
                        hosts.push(host);
                    }
                    self.traffic_error = None;
                    self.request(
                        "set_traffic_known_services",
                        json!({"hosts": hosts}),
                        None,
                        window,
                        cx,
                    );
                }
                "rulesToggle" => {
                    self.traffic_rules_open = !self.traffic_rules_open;
                    self.traffic_rules_error = None;
                    if self.traffic_rules_open && !self.forms.contains_key("trafficRules") {
                        let rules = self
                            .data
                            .get("settings")
                            .and_then(|settings| settings["trafficRules"].as_array().cloned())
                            .unwrap_or_default();
                        let text = serde_json::to_string(&rules).unwrap_or_else(|_| "[]".into());
                        let input = cx.new(|cx| {
                            let mut state = InputState::new(window, cx);
                            state.set_value(text, window, cx);
                            state
                        });
                        self.forms.insert("trafficRules".into(), input);
                    }
                }
                "rulesApply" => {
                    let text = self
                        .forms
                        .get("trafficRules")
                        .map(|input| input.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    self.traffic_rules_error = None;
                    match serde_json::from_str::<Value>(&text) {
                        Ok(rules @ Value::Array(_)) => {
                            self.request(
                                "set_traffic_rules",
                                json!({"rules": rules}),
                                None,
                                window,
                                cx,
                            );
                        }
                        _ => {
                            self.traffic_rules_error = Some("invalidJson".into());
                        }
                    }
                }
                "rulesClose" => {
                    self.traffic_rules_open = false;
                }
                "limitsToggle" => {
                    self.traffic_limits_open = !self.traffic_limits_open;
                    if self.traffic_limits_open {
                        let settings = self.data.get("settings").cloned().unwrap_or(Value::Null);
                        let seed = [
                            (
                                "trafficLimitLatencyMs",
                                settings["trafficBaselineLatencyMs"]
                                    .as_u64()
                                    .unwrap_or(goodgood_app::traffic::DEFAULT_LATENCY_MS)
                                    .to_string(),
                            ),
                            (
                                "trafficLimitLatencyPercent",
                                settings["trafficBaselineLatencyPercent"]
                                    .as_u64()
                                    .unwrap_or(
                                        goodgood_app::traffic::DEFAULT_LATENCY_PERCENT as u64,
                                    )
                                    .to_string(),
                            ),
                            (
                                "trafficLimitErrorPercent",
                                settings["trafficBaselineErrorRatePercent"]
                                    .as_u64()
                                    .unwrap_or(
                                        (goodgood_app::traffic::DEFAULT_ERROR_RATE * 100.).round()
                                            as u64,
                                    )
                                    .to_string(),
                            ),
                        ];
                        for (key, value) in seed {
                            if self.forms.contains_key(key) {
                                continue;
                            }
                            let input = cx.new(|cx| {
                                let mut state = InputState::new(window, cx);
                                state.set_value(value.clone(), window, cx);
                                state
                            });
                            self.forms.insert(key.into(), input);
                        }
                    }
                }
                "limitsApply" => {
                    let read = |this: &Self, key: &str| -> Option<u64> {
                        this.forms
                            .get(key)
                            .and_then(|input| input.read(cx).value().trim().parse::<u64>().ok())
                    };
                    let latency_ms = read(self, "trafficLimitLatencyMs");
                    let latency_percent = read(self, "trafficLimitLatencyPercent");
                    let error_rate_percent = read(self, "trafficLimitErrorPercent");
                    let (Some(latency_ms), Some(latency_percent), Some(error_rate_percent)) =
                        (latency_ms, latency_percent, error_rate_percent)
                    else {
                        self.traffic_error = Some("invalidLimit".into());
                        return;
                    };
                    self.traffic_error = None;
                    self.request(
                        "set_traffic_baseline_limits",
                        json!({
                            "latencyMs": latency_ms,
                            "latencyPercent": latency_percent,
                            "errorRatePercent": error_rate_percent,
                        }),
                        None,
                        window,
                        cx,
                    );
                }
                "limitsClose" => {
                    self.traffic_limits_open = false;
                }
                "download" => {
                    let Some(id) = self
                        .traffic_detail
                        .as_ref()
                        .and_then(|detail| detail["summary"]["id"].as_u64())
                        .or(self.traffic_selected)
                    else {
                        return;
                    };
                    let side = value.as_str().unwrap_or("response");
                    self.traffic_error = None;
                    self.request(
                        "save_traffic_body",
                        json!({"id": id, "side": side}),
                        None,
                        window,
                        cx,
                    );
                }
                "wsDirection" => {
                    self.traffic_ws_direction = super::pages::traffic::ws::normalize_direction(
                        value.as_str().unwrap_or_default(),
                    )
                    .to_owned();
                    self.traffic_ws_anchor = self.traffic_detail.as_ref().and_then(|detail| {
                        let frames = detail["frames"]
                            .as_array()
                            .filter(|frames| !frames.is_empty())?;
                        let dropped = detail["frameStats"]["dropped"].as_u64().unwrap_or(0);
                        Some(super::pages::traffic::ws::latest_anchor(
                            frames,
                            dropped,
                            &self.traffic_ws_direction,
                            super::pages::traffic::ws::PAGE_SIZE,
                        ))
                    });
                }
                "wsMore" => {
                    let Some(detail) = self.traffic_detail.as_ref() else {
                        return;
                    };
                    let frames = detail["frames"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let dropped = detail["frameStats"]["dropped"].as_u64().unwrap_or(0);
                    let direction = self.traffic_ws_direction.clone();
                    let current = self.traffic_ws_anchor.unwrap_or_else(|| {
                        super::pages::traffic::ws::latest_anchor(
                            frames,
                            dropped,
                            &direction,
                            super::pages::traffic::ws::PAGE_SIZE,
                        )
                    });
                    if let Some(earlier) = super::pages::traffic::ws::earlier_anchor(
                        frames,
                        dropped,
                        &direction,
                        current,
                        super::pages::traffic::ws::PAGE_SIZE,
                    ) {
                        self.traffic_ws_anchor = Some(earlier);
                    }
                }
                "saveFrame" => {
                    let Some(id) = self
                        .traffic_detail
                        .as_ref()
                        .and_then(|detail| detail["summary"]["id"].as_u64())
                        .or(self.traffic_selected)
                    else {
                        return;
                    };
                    let Some(index) = value["index"].as_u64() else {
                        return;
                    };
                    self.traffic_error = None;
                    self.request(
                        "save_traffic_frame",
                        json!({"id": id, "index": index}),
                        None,
                        window,
                        cx,
                    );
                }
                "browser" => {
                    if !boolean(&self.traffic_status, "running") || self.traffic_busy {
                        return;
                    }
                    self.traffic_error = None;
                    self.request("open_traffic_browser", json!({}), None, window, cx);
                }
                "app" => {
                    if !boolean(&self.traffic_status, "running") || self.traffic_busy {
                        return;
                    }
                    self.traffic_error = None;
                    self.request("open_traffic_app", json!({}), None, window, cx);
                }
                "toggle" => {
                    if self.traffic_busy {
                        return;
                    }
                    self.traffic_busy = true;
                    self.traffic_error = None;
                    if boolean(&self.traffic_status, "running") {
                        self.request("stop_traffic", json!({}), None, window, cx);
                    } else {
                        let typed = self
                            .forms
                            .get("trafficPort")
                            .map(|input| input.read(cx).value().trim().to_owned())
                            .unwrap_or_default();
                        let saved = self.prefs.get::<Value>("trafficPort", Value::Null);
                        let Some(port) = traffic_start_port_or(&typed, &saved) else {
                            self.traffic_busy = false;
                            self.traffic_error = Some("invalidPort".into());
                            return;
                        };
                        self.prefs.set("trafficPort", u64::from(port));
                        self.request("start_traffic", json!({"port": port}), None, window, cx);
                    }
                }
                "clear" => {
                    if self.traffic_busy {
                        return;
                    }
                    self.traffic_busy = true;
                    self.traffic_error = None;
                    self.request("clear_traffic", json!({}), None, window, cx);
                }
                "captureToggle" => {
                    self.traffic_capture_open = !self.traffic_capture_open;
                    self.traffic_error = None;
                    if self.traffic_capture_open {
                        let settings = self.data.get("settings").cloned().unwrap_or(Value::Null);
                        let limit =
                            super::pages::traffic::capture::capture_limit_from_settings(&settings)
                                .to_string();
                        self.traffic_clear_on_start_draft =
                            super::pages::traffic::capture::clear_on_start_from_settings(&settings);
                        let input = cx.new(|cx| {
                            let mut state = InputState::new(window, cx);
                            state.set_value(limit, window, cx);
                            state
                        });
                        self.forms.insert("trafficCaptureLimit".into(), input);
                    }
                }
                "captureClearOnStart" => {
                    self.traffic_clear_on_start_draft = !self.traffic_clear_on_start_draft;
                }
                "captureApply" => {
                    let text = self
                        .forms
                        .get("trafficCaptureLimit")
                        .map(|input| input.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    let Some(limit) = super::pages::traffic::capture::parse_capture_limit(&text)
                    else {
                        self.traffic_error = Some("invalidCaptureLimit".into());
                        return;
                    };
                    self.traffic_error = None;
                    self.request(
                        "set_traffic_capture",
                        json!({
                            "limit": limit,
                            "clearOnStart": self.traffic_clear_on_start_draft,
                        }),
                        None,
                        window,
                        cx,
                    );
                }
                "captureClose" => {
                    self.traffic_capture_open = false;
                    self.traffic_error = None;
                }
                "ca" => {
                    if self.traffic_busy {
                        return;
                    }
                    self.traffic_busy = true;
                    self.traffic_error = None;
                    self.request("install_traffic_ca", json!({}), None, window, cx);
                }
                "caCheck" => {
                    self.traffic_error = None;
                    self.request("check_traffic_ca", json!({}), None, window, cx);
                }
                "exportCa" => {
                    self.traffic_error = None;
                    self.request("export_traffic_ca", json!({}), None, window, cx);
                }
                "openCaFolder" => {
                    self.traffic_error = None;
                    self.request("open_traffic_ca_folder", json!({}), None, window, cx);
                }
                "select" => {
                    let Some(id) = value["id"].as_u64() else {
                        return;
                    };
                    if self.traffic_selected == Some(id) {
                        return;
                    }
                    self.traffic_focus = None;
                    self.traffic_selected = Some(id);
                    self.traffic_detail = None;
                    self.traffic_detail_id = None;
                    self.traffic_detail_loading = true;
                    self.traffic_diff = None;
                    self.traffic_detail_scroll = ScrollHandle::new();
                    self.traffic_request_scroll = ScrollHandle::new();
                    self.traffic_response_scroll = ScrollHandle::new();
                    self.request(
                        "traffic_detail",
                        json!({"id": id}),
                        Some(&format!("trafficDetail.{id}")),
                        window,
                        cx,
                    );
                }
                "goFlow" => {
                    let Some(id) = value["id"].as_u64() else {
                        return;
                    };
                    let flow_time = value["time"].as_u64();
                    if self.page != "network" {
                        self.act(Action::Page("network".into()), window, cx);
                    }
                    if self.network_view != "traffic" {
                        self.act(Action::NetworkView("traffic".into()), window, cx);
                    }
                    self.traffic_focus = Some((id, flow_time));
                    self.traffic_selected = Some(id);
                    self.traffic_detail = None;
                    if self.traffic_tab == "sse" {
                        self.traffic_tab = "request".into();
                    }
                    self.traffic_ws_direction.clear();
                    self.traffic_ws_anchor = None;
                    self.traffic_detail_id = None;
                    self.traffic_detail_loading = true;
                    self.traffic_diff = None;
                    self.traffic_detail_scroll = ScrollHandle::new();
                    self.traffic_request_scroll = ScrollHandle::new();
                    self.traffic_response_scroll = ScrollHandle::new();
                    self.request(
                        "traffic_detail",
                        json!({"id": id}),
                        Some(&format!("trafficDetail.{id}")),
                        window,
                        cx,
                    );
                }
                "copyUrl" => {
                    if let Some(row) = self
                        .traffic_rows
                        .iter()
                        .find(|row| row["id"].as_u64() == self.traffic_selected)
                    {
                        let url = text(row, "url");
                        if !url.is_empty() {
                            self.act(
                                Action::Copy(url.to_string(), "connections.copied.url"),
                                window,
                                cx,
                            );
                        }
                    }
                }
                "importHar" => {
                    if self.traffic_replaying {
                        return;
                    }
                    self.traffic_replaying = true;
                    self.traffic_error = None;
                    self.request("import_traffic_har", json!({}), None, window, cx);
                }
                "replay" => {
                    let Some(id) = value["id"].as_u64().or(self.traffic_selected) else {
                        return;
                    };
                    if self.traffic_replaying {
                        return;
                    }
                    let row = self
                        .traffic_rows
                        .iter()
                        .find(|row| row["id"].as_u64() == Some(id));
                    let method = value["method"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| row.map(|row| text(row, "method").to_owned()))
                        .unwrap_or_default();
                    let url = value["url"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| row.map(|row| text(row, "url").to_owned()))
                        .unwrap_or_default();
                    if super::pages::traffic::traffic_replay_safe(&method) {
                        self.traffic_error = None;
                        self.traffic_replaying = true;
                        self.request("replay_traffic", json!({"id": id}), None, window, cx);
                    } else {
                        let mut body = tr!(
                            "connections.traffic.replayConfirmBody",
                            method = if method.is_empty() {
                                "GET".to_owned()
                            } else {
                                method.clone()
                            },
                            url = url.clone()
                        );
                        if let Some(detail) = self
                            .traffic_detail
                            .as_ref()
                            .filter(|detail| detail["summary"]["id"].as_u64() == Some(id))
                        {
                            let preview = super::pages::traffic::traffic_replay_preview(detail);
                            if !preview.is_empty() {
                                body.push_str("\n\n");
                                body.push_str(&preview);
                            }
                        }
                        let title = label("connections.traffic.replayTitle");
                        let confirm = label("connections.traffic.replay");
                        self.ask(
                            title,
                            body,
                            confirm,
                            true,
                            move |desktop, window, cx| {
                                if desktop.traffic_replaying {
                                    return;
                                }
                                desktop.traffic_error = None;
                                desktop.traffic_replaying = true;
                                desktop.request(
                                    "replay_traffic",
                                    json!({"id": id}),
                                    None,
                                    window,
                                    cx,
                                );
                            },
                            window,
                            cx,
                        );
                    }
                }
                "compare" => {
                    let Some(id) = value["id"].as_u64().or(self.traffic_selected) else {
                        return;
                    };
                    match self.traffic_compare {
                        None => {
                            self.traffic_compare = Some(id);
                            self.notify_toast(
                                widgets::ToastKind::Info,
                                label("connections.traffic.comparePicked"),
                            );
                        }
                        Some(current) if current == id => {
                            self.traffic_compare = None;
                        }
                        Some(current) => {
                            self.traffic_error = None;
                            self.request(
                                "diff_traffic",
                                json!({"a": current, "b": id}),
                                None,
                                window,
                                cx,
                            );
                        }
                    }
                }
                "diffClose" => {
                    self.traffic_diff = None;
                }
                "hideHost" => {
                    let host = value
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| {
                            self.traffic_rows
                                .iter()
                                .find(|row| row["id"].as_u64() == self.traffic_selected)
                                .map(super::pages::traffic::row_host)
                        })
                        .unwrap_or_default();
                    if host.is_empty() || host == "—" {
                        return;
                    }
                    let query = super::pages::traffic::traffic_hide_host_query(&self.query, &host);
                    self.query = query.clone();
                    self.search
                        .update(cx, |state, cx| state.set_value(query, window, cx));
                    self.traffic_scroll = UniformListScrollHandle::new();
                }
                _ => {
                    self.traffic_debug_act(&key, &value, window, cx);
                }
            },
            Action::Invoke(command, args) => self.request(&command, args, None, window, cx),
            Action::Dialog(kind, args) => self.open_dialog(&kind, args, window, cx),
            Action::PickWindow => {
                if self.page != "processes" || self.picker_pending {
                    return;
                }
                if self.options.fixture.is_some() {
                    self.notify_toast(ToastKind::Info, label("processes.pickWindow.empty"));
                    cx.notify();
                    return;
                }
                self.picker_pending = true;
                self.notify_toast_for(ToastKind::Info, label("processes.pickWindow.guide"), 10_000);
                self.request("pick_window", json!({}), None, window, cx);
            }
            Action::Popup(items) => {
                self.open_popup(items, window, cx);
            }
            Action::Preference(key, value) => self.preference(&key, value, window, cx),
            Action::Copy(value, what) => {
                cx.write_to_clipboard(ClipboardItem::new_string(value));
                self.notify_toast_for(
                    widgets::ToastKind::Success,
                    tr!("actions.copied", what = label(what)),
                    1800,
                );
            }
            Action::Audit(action) => self.audit_action(action, window, cx),
            Action::Devices(action) => self.devices_action(action, window, cx),
            Action::Logs(action) => self.logs_action(action, window, cx),
            Action::CloseOverlay => self.close_overlay(window, cx),
            Action::Confirm => self.confirm_dialog(window, cx),
        }
        cx.notify();
    }
    /// Moves the traffic selection by `key` through the visible requests,
    /// skipping domain group lines, and keeps the chosen row in view.
    fn move_traffic_selection(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let matched_ids =
            super::pages::traffic_kind::diagnosis_matched_ids(&self.traffic_diagnosis);
        let items = super::pages::traffic_kind::traffic_items_with(
            &self.traffic_rows,
            &self.query,
            &self.traffic_method,
            &self.traffic_status_class,
            &self.traffic_kind,
            &matched_ids,
            self.traffic_grouped,
            &self.traffic_collapsed,
        );
        let height = f32::from(
            self.traffic_scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .size
                .height,
        );
        let page = ((height / 30.).floor() as usize).saturating_sub(1).max(1);
        let Some((position, id)) = super::pages::traffic::traffic_move_target(
            &items,
            &self.traffic_rows,
            self.traffic_selected,
            key,
            page,
        ) else {
            return false;
        };
        self.act(
            Action::Traffic("select".into(), json!({"id": id})),
            window,
            cx,
        );
        self.traffic_scroll
            .scroll_to_item(position, ScrollStrategy::Nearest);
        true
    }

    pub(in crate::frontend) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let m = event.keystroke.modifiers;
        if m.control && !m.alt && !m.shift && !m.platform && key == "k" {
            if self
                .modal
                .as_ref()
                .is_some_and(|modal| modal.kind == "palette")
            {
                self.close_overlay(window, cx);
            } else {
                self.open_palette(window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.popup.is_some() {
            self.menu_key(key, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.page == "history"
            && self.modal.is_none()
            && self.popup.is_none()
            && self.history_key(key, m.shift, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        let searching = self.search.read(cx).focus_handle(cx).is_focused(window);
        if self.logs_dialog_open() && self.modal.is_none() {
            let typing = searching || self.logs_filter_typing(window, cx);
            match logs_dialog_key(key, m.control, m.alt, m.shift, m.platform, typing) {
                LogsDialogKey::Close => {
                    let action = if self.logs.other_open {
                        super::logs::LogsAction::OtherClose
                    } else {
                        super::logs::LogsAction::FilterClose
                    };
                    self.act(Action::Logs(action), window, cx);
                    cx.stop_propagation();
                }
                LogsDialogKey::Tab { back } => {
                    if self.logs.other_open {
                        self.logs_other_cycle(back, window, cx);
                    } else {
                        self.logs_filter_cycle(back, window, cx);
                    }
                    cx.stop_propagation();
                }
                LogsDialogKey::Blocked => cx.stop_propagation(),
                LogsDialogKey::Text => {}
            }
            return;
        }
        if key == "escape" {
            if self.popup.is_some() || self.modal.is_some() {
                self.act(Action::CloseOverlay, window, cx);
            } else if searching || !self.query.is_empty() {
                // Esc in the search box clears it and gives the keyboard back to the list.
                self.search.update(cx, |s, cx| s.set_value("", window, cx));
                self.query.clear();
                self.rebuild_rows(false, cx);
                self.focus.focus(window, cx);
                cx.notify();
            } else {
                self.selected.remove(&self.page);
                self.process_multi.clear();
                self.select_anchor = None;
                cx.notify();
            }
            return;
        }
        // Enter in a dialog belongs to the dialog (dialogs.rs, dialog_enter).
        if self.modal.is_some() {
            return;
        }
        if m.control && !m.alt && !m.shift && !m.platform {
            if let Ok(index) = key.parse::<usize>()
                && index > 0
                && index <= SHORTCUT_PAGES.len()
            {
                self.act(Action::Page(SHORTCUT_PAGES[index - 1].into()), window, cx);
                cx.stop_propagation();
                return;
            }
            if key == "f" {
                self.focus_process_search(window, cx);
                cx.stop_propagation();
                return;
            }
            // "Run new task" from the page bar's "More", but not while typing.
            if key == "n" && !searching {
                self.act(Action::Dialog("task".into(), json!({})), window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if key == "f5" && self.page == "logs" {
            let dialog = self.logs.filter_open
                || self.logs.other_open
                || self.modal.is_some()
                || self.popup.is_some();
            let typing = searching || self.logs_filter_typing(window, cx);
            let refresh = super::logs::f5_plan(
                &self.page,
                self.logs.text_open,
                self.logs.file.is_some(),
                typing,
                dialog,
            ) == super::logs::F5Action::Refresh;
            if refresh {
                self.act(Action::Logs(super::logs::LogsAction::Refresh), window, cx);
            }
            cx.stop_propagation();
            return;
        }
        let ours = self.page == "logs" && self.logs.text_open;
        let text_key =
            matches!(key, "f3" | "enter") || (!searching && matches!(key, "up" | "down"));
        if ours && text_key {
            if !matches!(key, "enter" | "f3") || (!m.control && !m.alt) {
                self.text_key(key, searching, m.shift, window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if searching {
            if key == "down" && self.page == "network" && self.network_view == "traffic" {
                if self.move_traffic_selection("down", window, cx) {
                    self.focus.focus(window, cx);
                    cx.stop_propagation();
                }
                return;
            }
            // ↓ leaves the search box for the list, selecting the first row if none is.
            if key == "down" && !self.rows.is_empty() {
                if !self
                    .selected
                    .get(&self.page)
                    .is_some_and(|key| self.rows.iter().any(|row| &row.key == key))
                {
                    let first = self.rows[0].key.clone();
                    self.act(Action::Select(first), window, cx);
                }
                self.focus.focus(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.page == "logs" && matches!(key, "up" | "down" | "enter") {
            match key {
                "up" => self.act(Action::Logs(super::logs::LogsAction::Move(-1)), window, cx),
                "down" => self.act(Action::Logs(super::logs::LogsAction::Move(1)), window, cx),
                "enter" if self.logs.view == super::logs::model::View::Groups => {
                    if let Some(row) = self.logs.selected {
                        self.act(
                            Action::Logs(super::logs::LogsAction::OpenGroup(row)),
                            window,
                            cx,
                        );
                    }
                }
                _ => {}
            }
            if matches!(key, "up" | "down")
                && let Some(row) = self.logs.selected
            {
                self.logs
                    .scroll
                    .scroll_to_item(row, ScrollStrategy::Nearest);
            }
            cx.stop_propagation();
            return;
        }
        if self.page == "network"
            && self.network_view == "traffic"
            && matches!(key, "up" | "down" | "home" | "end" | "pageup" | "pagedown")
        {
            self.move_traffic_selection(key, window, cx);
            cx.stop_propagation();
            return;
        }
        let list_page = matches!(
            self.page.as_str(),
            "processes" | "services" | "startup" | "network" | "containers" | "devices"
        ) || (self.page == "audit" && self.audit.items);
        if self.page == "processes"
            && m.control
            && !m.alt
            && !m.shift
            && key == "a"
            && self.modal.is_none()
        {
            self.act(Action::MultiAll, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.page == "processes" && m.shift && matches!(key, "up" | "down") && !m.control {
            let current = self
                .selected
                .get("processes")
                .and_then(|key| self.rows.iter().position(|row| &row.key == key))
                .or_else(|| {
                    self.select_anchor
                        .as_ref()
                        .and_then(|key| self.rows.iter().position(|row| &row.key == key))
                });
            let target = match (key, current) {
                ("up", Some(index)) => (0..index).rev().find(|i| self.rows[*i].section.is_none()),
                ("up", None) => (0..self.rows.len())
                    .rev()
                    .find(|i| self.rows[*i].section.is_none()),
                ("down", Some(index)) => {
                    (index + 1..self.rows.len()).find(|i| self.rows[*i].section.is_none())
                }
                ("down", None) => (0..self.rows.len()).find(|i| self.rows[*i].section.is_none()),
                _ => None,
            };
            if let Some(index) = target
                && let Some(row) = self.rows.get(index)
            {
                let next = row.key.clone();
                self.act(Action::MultiSelect(next, false, true), window, cx);
                if let Some(table) = &self.table {
                    table.update(cx, |state, cx| state.scroll_to_row(index, cx));
                }
            }
            cx.stop_propagation();
            return;
        }
        let selected = self
            .selected
            .get(&self.page)
            .and_then(|key| self.rows.iter().position(|r| &r.key == key));
        if list_page
            && !m.control
            && !m.alt
            && (key == "menu" || (key == "f10" && m.shift))
            && let Some(index) = selected
        {
            self.open_row_menu(index, window, cx);
            cx.stop_propagation();
            return;
        }
        if list_page && matches!(key, "up" | "down" | "home" | "end" | "pageup" | "pagedown") {
            let last = self.rows.len().saturating_sub(1);
            // A page is the rows that fit, less one.
            let page = self
                .table
                .as_ref()
                .map(|table| {
                    let height = table
                        .read(cx)
                        .vertical_scroll_handle
                        .0
                        .borrow()
                        .base_handle
                        .bounds()
                        .size
                        .height;
                    ((f32::from(height) / 30.).floor() as usize).saturating_sub(1)
                })
                .unwrap_or(10)
                .max(1);
            let index = match (key, selected) {
                ("up", Some(i)) => i.saturating_sub(1),
                ("down", Some(i)) => (i + 1).min(last),
                ("pageup", Some(i)) => i.saturating_sub(page),
                ("pagedown", Some(i)) => (i + page).min(last),
                ("end", _) => last,
                _ => 0,
            };
            // Category headings are not selectable: step past them in the move's direction.
            let forward = matches!(key, "down" | "pagedown" | "home");
            let index = if forward {
                (index..self.rows.len()).find(|i| self.rows[*i].section.is_none())
            } else {
                (0..=index.min(last))
                    .rev()
                    .find(|i| self.rows[*i].section.is_none())
            }
            .or_else(|| self.rows.iter().position(|row| row.section.is_none()))
            .unwrap_or(index);
            if let Some(key) = self.rows.get(index).map(|row| row.key.clone()) {
                // Keyboard moves select; they never toggle the selection off.
                self.last_select = None;
                self.act(Action::Select(key), window, cx);
                if let Some(table) = &self.table {
                    table.update(cx, |state, cx| state.scroll_to_row(index, cx));
                }
            }
            cx.stop_propagation();
            return;
        }
        if matches!(key, "left" | "right")
            && (self.page == "processes" || (self.page == "devices" && self.devices.view == "tree"))
        {
            if let Some(index) = selected {
                let row = self.rows[index].clone();
                let can_fold = if self.page == "devices" {
                    self.query.trim().is_empty() && !self.devices.narrowing()
                } else {
                    self.query.trim().is_empty()
                };
                if row.expandable && row.expanded == (key == "left") && can_fold {
                    self.act(Action::Fold(row.key), window, cx);
                } else {
                    let next = if key == "right" && row.expanded {
                        self.rows.get(index + 1)
                    } else if key == "left" && row.section.is_none() {
                        // From a top-level row, ← goes to its category heading.
                        self.rows[..index].iter().rev().find(|parent| {
                            parent.depth < row.depth || (row.depth == 0 && parent.section.is_some())
                        })
                    } else if key == "left" && row.nested {
                        // From a category heading, to its user's.
                        self.rows[..index]
                            .iter()
                            .rev()
                            .find(|parent| parent.user.is_some())
                    } else {
                        None
                    };
                    if let Some(next) = next {
                        let key = next.key.clone();
                        self.last_select = None;
                        self.act(Action::Select(key), window, cx);
                    }
                }
                cx.stop_propagation();
            }
            return;
        }
        // Ctrl+C: the selected row, as a line of tab-separated cells.
        if list_page
            && key == "c"
            && m.control
            && !m.platform
            && !m.alt
            && !m.shift
            && let Some(text) = self.selected_row_text()
        {
            self.act(Action::Copy(text, "shell.more.rowCopied"), window, cx);
            cx.stop_propagation();
            return;
        }
        if matches!(key, "enter" | "space")
            && let Some(index) = selected
        {
            let row = self.rows[index].clone();
            if row.section.is_some() {
                self.act(Action::Fold(row.key), window, cx);
            } else if key == "enter" {
                self.activate_row(&row, window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.page == "processes" && (key == "delete" || (m.alt && !m.shift && key == "e")) {
            self.open_selected_action("end", window, cx);
            if key == "delete" && m.shift {
                self.confirm_dialog(window, cx);
            }
            return;
        }
        if key == "/" && !m.control && !m.alt {
            self.focus_process_search(window, cx);
            cx.stop_propagation();
            return;
        }
        // Typing a letter or digit on the process list starts or extends a search.
        if self.page == "processes"
            && !m.control
            && !m.alt
            && !m.platform
            && !event.is_held
            && let Some(typed) = event.keystroke.key_char.as_deref()
            && typed.chars().count() == 1
            && typed.chars().all(char::is_alphanumeric)
        {
            let query = format!("{}{typed}", self.query);
            self.search.update(cx, |state, cx| {
                state.set_value(query.clone(), window, cx);
                state.focus(window, cx);
            });
            self.query = query;
            self.rebuild_rows(false, cx);
            cx.stop_propagation();
            cx.notify();
        }
    }
    /// Ctrl+F and "/": the process search, with its text selected.
    fn focus_process_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = search_place(&self.page, self.page == "logs" && self.logs.text_open);
        if place == SearchPlace::ProcessPage && self.page != "processes" {
            self.act(Action::Page("processes".into()), window, cx);
        }
        self.search.update(cx, |state, cx| state.focus(window, cx));
        window.defer(cx, |window, cx| {
            window.dispatch_action(Box::new(gpui_kit::component::input::SelectAll), cx);
        });
    }
    /// Enter or a double click: what the row's page does with it.
    pub(in crate::frontend) fn activate_row(
        &mut self,
        row: &Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.page.as_str() {
            "processes" => {
                self.reveal_details();
                cx.notify();
            }
            "startup" => {
                if super::lists::startup_editable(&row.raw) {
                    self.act(
                        Action::Invoke(
                            "set_startup_enabled".into(),
                            json!({"id": row.raw["id"], "name": text(&row.raw, "name"), "enabled": !boolean(&row.raw, "enabled")}),
                        ),
                        window,
                        cx,
                    );
                }
            }
            _ => {
                if row.raw["pid"].as_u64().is_some_and(|pid| pid != 0) {
                    self.act(
                        Action::Preference("revealProcess".into(), json!({"pid": row.raw["pid"]})),
                        window,
                        cx,
                    );
                }
            }
        }
    }
    pub(in crate::frontend) fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paused = event.modifiers.control
            && matches!(self.page.as_str(), "processes" | "performance")
            && self.modal.is_none()
            && !self.search.read(cx).focus_handle(cx).is_focused(window);
        self.set_control_paused(paused, window, cx);
    }
    fn set_control_paused(&mut self, paused: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.control_paused != paused {
            self.control_paused = paused;
            self.chart_clock
                .borrow_mut()
                .set_paused(self.paused || paused);
            self.request(
                "set_paused",
                json!({"paused":self.paused||paused}),
                None,
                window,
                cx,
            );
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchPlace {
    ProcessPage,
    PageSearch,
    TextLogSearch,
}
/// Pages with their own search box keep the page instead of moving to processes.
fn search_place(page: &str, text_log: bool) -> SearchPlace {
    match page {
        "logs" if text_log => SearchPlace::TextLogSearch,
        "logs" | "audit" | "devices" => SearchPlace::PageSearch,
        _ => SearchPlace::ProcessPage,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LogsDialogKey {
    Close,
    Tab { back: bool },
    Text,
    Blocked,
}
fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}
fn dialog_text_key(key: &str, control: bool, alt: bool, platform: bool) -> bool {
    if platform || (alt && !control) {
        return false;
    }
    if alt {
        // AltGr arrives as Ctrl+Alt; keep it typing text but not function keys.
        return !is_function_key(key);
    }
    match control {
        true => {
            matches!(key, "a" | "c" | "v" | "x" | "y" | "z")
                || matches!(
                    key,
                    "backspace" | "delete" | "left" | "right" | "home" | "end"
                )
        }
        false => !is_function_key(key),
    }
}
/// Whether a key goes to the logs dialog, its text field or is swallowed.
fn logs_dialog_key(
    key: &str,
    control: bool,
    alt: bool,
    shift: bool,
    platform: bool,
    typing: bool,
) -> LogsDialogKey {
    if key == "escape" {
        LogsDialogKey::Close
    } else if key == "tab" {
        LogsDialogKey::Tab { back: shift }
    } else if typing && dialog_text_key(key, control, alt, platform) {
        LogsDialogKey::Text
    } else {
        LogsDialogKey::Blocked
    }
}
/// The text key a startup change's failure is told with. Task Scheduler
/// refuses a scheduled task by the task's own security settings, not a
/// file's or a registry key's, and those settings may refuse administrators
/// too; suggest running as administrator only while GoodGood is not elevated.
fn startup_failure_kind(scheduled_task: bool, elevated: bool, kind: &str) -> &str {
    match kind {
        "accessDenied" if scheduled_task && elevated => "taskAccessDeniedElevated",
        "accessDenied" if scheduled_task => "taskAccessDenied",
        _ => kind,
    }
}
/// The port a proxy start on the connections page uses from the typed text.
fn traffic_start_port(typed: &str) -> Option<u16> {
    goodgood_app::traffic::parse_port(typed)
}

/// A start request with an empty or missing field falls back to the saved
/// port, then to the default port, instead of failing validation.
fn traffic_start_port_or(typed: &str, saved: &Value) -> Option<u16> {
    if typed.is_empty() {
        Some(
            goodgood_app::traffic::port_from_value(saved)
                .unwrap_or(goodgood_app::traffic::DEFAULT_PORT),
        )
    } else {
        traffic_start_port(typed)
    }
}
#[cfg(test)]
mod tests {
    use super::{
        LogsDialogKey, SearchPlace, logs_dialog_key, search_place, startup_failure_kind,
        traffic_start_port, traffic_start_port_or,
    };

    #[test]
    fn a_traffic_start_accepts_a_port_or_an_address_in_range() {
        assert_eq!(traffic_start_port("8080"), Some(8080));
        assert_eq!(traffic_start_port(" 4663 "), Some(4663));
        assert_eq!(traffic_start_port("127.0.0.1:8080"), Some(8080));
        assert_eq!(traffic_start_port("[::1]:65535"), Some(65535));
        for bad in ["", "0", "65536", "-1", "abc", "127.0.0.1:0", "127.0.0.1:"] {
            assert_eq!(traffic_start_port(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_traffic_start_with_an_empty_field_falls_back_to_saved_or_default_port() {
        use serde_json::{Value, json};
        let default = goodgood_app::traffic::DEFAULT_PORT;
        assert_eq!(traffic_start_port_or("", &json!(8080)), Some(8080));
        assert_eq!(traffic_start_port_or("", &json!("9001")), Some(9001));
        assert_eq!(traffic_start_port_or("", &Value::Null), Some(default));
        assert_eq!(traffic_start_port_or("abc", &json!(8080)), None);
        assert_eq!(traffic_start_port_or("7000", &json!(8080)), Some(7000));
    }

    #[test]
    fn ctrl_f_keeps_pages_with_their_own_search() {
        assert_eq!(search_place("processes", false), SearchPlace::ProcessPage);
        assert_eq!(search_place("services", false), SearchPlace::ProcessPage);
        assert_eq!(search_place("audit", false), SearchPlace::PageSearch);
        assert_eq!(search_place("devices", false), SearchPlace::PageSearch);
        assert_eq!(search_place("logs", false), SearchPlace::PageSearch);
        assert_eq!(search_place("logs", true), SearchPlace::TextLogSearch);
    }

    #[test]
    fn an_open_logs_dialog_swallows_shortcuts_but_keeps_typing_and_escape_tab() {
        let key = |key, control, shift, typing| {
            logs_dialog_key(key, control, false, shift, false, typing)
        };
        assert_eq!(key("escape", false, false, false), LogsDialogKey::Close);
        assert_eq!(
            key("tab", false, true, false),
            LogsDialogKey::Tab { back: true }
        );
        for name in ["f5", "/", "up", "down", "a"] {
            assert_eq!(
                key(name, false, false, false),
                LogsDialogKey::Blocked,
                "{name}"
            );
        }
        for name in ["f", "1", "n"] {
            assert_eq!(
                key(name, true, false, false),
                LogsDialogKey::Blocked,
                "{name}"
            );
        }
        for name in ["a", "/", "backspace"] {
            assert_eq!(key(name, false, false, true), LogsDialogKey::Text, "{name}");
        }
        assert_eq!(key("c", true, false, true), LogsDialogKey::Text);
        assert_eq!(key("f", true, false, true), LogsDialogKey::Blocked);
        assert_eq!(key("f5", false, false, true), LogsDialogKey::Blocked);
        let alt =
            |key, control, alt, typing| logs_dialog_key(key, control, alt, false, false, typing);
        assert_eq!(alt("q", true, true, true), LogsDialogKey::Text, "altgr+q");
        assert_eq!(alt("q", false, true, true), LogsDialogKey::Blocked, "alt+q");
        assert_eq!(
            alt("f5", true, true, true),
            LogsDialogKey::Blocked,
            "altgr+f5"
        );
    }

    #[test]
    fn a_scheduled_task_refused_is_told_by_its_own_permissions() {
        assert_eq!(
            startup_failure_kind(true, false, "accessDenied"),
            "taskAccessDenied"
        );
        assert_eq!(
            startup_failure_kind(true, true, "accessDenied"),
            "taskAccessDeniedElevated"
        );
        for elevated in [false, true] {
            assert_eq!(startup_failure_kind(true, elevated, "notFound"), "notFound");
            assert_eq!(
                startup_failure_kind(false, elevated, "accessDenied"),
                "accessDenied"
            );
        }
    }
}
