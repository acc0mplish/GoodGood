//! Process actions from dialogs and menus: ending processes and trees,
//! priorities and efficiency mode in batches, rules made from a process,
//! restarting Explorer, and the run-a-new-task dialog.
use super::*;

impl Desktop {
    /// The number of processes started under `root`, as the process tree counts them.
    pub(super) fn descendants(&self, root: &Value) -> usize {
        let processes = values(&self.snapshot["processes"]);
        let mut children: HashMap<u64, Vec<&Value>> = HashMap::new();
        for p in processes {
            children
                .entry(p["ppid"].as_u64().unwrap_or(0))
                .or_default()
                .push(p);
        }
        let mut seen = HashSet::from([root["pid"].as_u64().unwrap_or(0)]);
        let mut stack = vec![root];
        let mut count = 0;
        while let Some(p) = stack.pop() {
            for c in children
                .get(&p["pid"].as_u64().unwrap_or(0))
                .into_iter()
                .flatten()
            {
                let pid = c["pid"].as_u64().unwrap_or(0);
                if model::parent_predates(p, c) && seen.insert(pid) {
                    count += 1;
                    stack.push(c);
                }
            }
        }
        count
    }

    /// Runs one process action on each member off the UI thread and reports
    /// the outcome once, after every member has finished.
    pub(in crate::frontend) fn process_batch(
        &mut self,
        kind: &str,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let members = values(&args["members"]).to_vec();
        let name = text(args, "name").to_owned();
        if members
            .iter()
            .any(|member| number(member, "createTime") < 0.)
        {
            self.notify_toast(ToastKind::Info, label("processes.identityPending"));
            return;
        }
        if members.is_empty() {
            self.notify_toast(ToastKind::Error, label("actions.staleProcess"));
            return;
        }
        let (command, extra) = match kind {
            "end" => ("kill_process", json!({"force":false})),
            "endTree" => ("kill_process_tree", json!({})),
            "priority" => ("set_priority", json!({"priority":args["priority"]})),
            "ioPriority" => ("set_io_priority", json!({"priority":args["priority"]})),
            "memoryPriority" => ("set_memory_priority", json!({"priority":args["priority"]})),
            "suspend" => ("set_suspended", json!({"suspend":args["on"]})),
            _ => ("set_efficiency_mode", json!({"on":args["on"]})),
        };
        let payloads = if kind == "endTree" {
            members.iter().take(1).cloned().collect::<Vec<_>>()
        } else {
            members
        }
        .into_iter()
        .map(|member| {
            let mut payload = json!({"pid":member["pid"],"createTime":member["createTime"]});
            for (key, value) in extra.as_object().into_iter().flatten() {
                payload[key] = value.clone();
            }
            payload
        })
        .collect::<Vec<_>>();
        if self.options.fixture.is_some() {
            return;
        }
        self.next_request += 1;
        let id = self.next_request;
        let summary = json!({"kind":kind,"command":command,"name":name,"priority":args["priority"],"on":args["on"]});
        self.pending.insert(
            id,
            Pending {
                command: "batch".into(),
                cache: None,
                args: summary.clone(),
            },
        );
        let host = self.host.clone();
        let command = command.to_owned();
        std::thread::spawn(move || {
            let results = payloads
                .into_iter()
                .map(|payload| {
                    let result = crate::dispatch::invoke(&host, &command, payload.clone());
                    json!({"payload":payload,"ok":result.is_ok(),"value":result.unwrap_or_else(|e| e)})
                })
                .collect::<Vec<_>>();
            let mut value = summary;
            value["results"] = json!(results);
            let _ = host.emit("command-response", json!({"id":id,"ok":true,"value":value}));
        });
        let _ = window;
        cx.notify();
    }

    pub(super) fn batch_done(&mut self, value: &Value) {
        let kind = text(value, "kind");
        let command = text(value, "command");
        let name = text(value, "name").to_owned();
        let results = values(&value["results"]);
        let failed = results
            .iter()
            .filter(|r| !boolean(r, "ok"))
            .collect::<Vec<_>>();
        let total = results.len();
        let first_error = failed
            .first()
            .map(|r| self.action_error(command, &r["payload"], &r["value"]))
            .unwrap_or_default();
        let outdated = failed
            .iter()
            .any(|r| text(&r["value"], "kind") == "serviceOutdated");
        let (kind_out, text_out, ms) = match kind {
            "end" if total > 1 => {
                if failed.is_empty() {
                    (
                        ToastKind::Success,
                        tr!("actions.endGroup.done", name = name, count = total),
                        5000,
                    )
                } else {
                    (
                        ToastKind::Error,
                        tr!(
                            "actions.endGroup.partial",
                            error = first_error,
                            count = failed.len()
                        ),
                        5000,
                    )
                }
            }
            "end" => {
                if failed.is_empty() {
                    (
                        ToastKind::Success,
                        tr!("actions.end.done", name = name),
                        2500,
                    )
                } else {
                    (ToastKind::Error, first_error, 5000)
                }
            }
            "endTree" => {
                let report = &results
                    .first()
                    .map(|r| r["value"].clone())
                    .unwrap_or_default();
                if !failed.is_empty() {
                    (ToastKind::Error, first_error, 5000)
                } else if number(report, "criticalityUnknown") > 0. {
                    (
                        ToastKind::Error,
                        tr!(
                            "actions.endTree.unchecked",
                            count = number(report, "terminated") as u64,
                            failed = number(report, "failed") as u64,
                            unchecked = number(report, "criticalityUnknown") as u64
                        ),
                        5000,
                    )
                } else if number(report, "failed") > 0. {
                    (
                        ToastKind::Error,
                        tr!(
                            "actions.endTree.partial",
                            count = number(report, "terminated") as u64,
                            failed = number(report, "failed") as u64
                        ),
                        5000,
                    )
                } else {
                    (
                        ToastKind::Success,
                        tr!(
                            "actions.endTree.done",
                            count = number(report, "terminated") as u64
                        ),
                        2500,
                    )
                }
            }
            "priority" => {
                let wanted = text(value, "priority");
                if failed.len() == total {
                    (
                        ToastKind::Error,
                        format!(
                            "{}：{first_error}",
                            tr!("actions.priority.failed", name = name)
                        ),
                        5000,
                    )
                } else if results.iter().any(|r| {
                    boolean(r, "ok") && r["value"].as_str().is_some_and(|got| got != wanted)
                }) {
                    (ToastKind::Error, label("actions.priority.downgraded"), 5000)
                } else if !failed.is_empty() {
                    (
                        ToastKind::Error,
                        tr!(
                            "actions.priority.partial",
                            count = total - failed.len(),
                            failed = failed.len()
                        ),
                        5000,
                    )
                } else {
                    (
                        ToastKind::Success,
                        tr!(
                            "actions.priority.done",
                            name = name,
                            priority = label(&format!("processes.priority.{wanted}"))
                        ),
                        2500,
                    )
                }
            }
            "ioPriority" | "memoryPriority" => {
                let wanted = text(value, "priority");
                if failed.len() == total {
                    // The whole sentence, cause included, comes from the
                    // locale, its punctuation too.
                    (
                        ToastKind::Error,
                        goodgood_core::i18n::format(
                            &format!("actions.{kind}.failed"),
                            &[("name", &name), ("error", &first_error)],
                        ),
                        5000,
                    )
                } else if !failed.is_empty() {
                    (
                        ToastKind::Error,
                        goodgood_core::i18n::format(
                            &format!("actions.{kind}.partial"),
                            &[
                                ("count", &(total - failed.len())),
                                ("failed", &failed.len()),
                                ("error", &first_error),
                            ],
                        ),
                        5000,
                    )
                } else {
                    (
                        ToastKind::Success,
                        goodgood_core::i18n::format(
                            &format!("actions.{kind}.done"),
                            &[
                                ("name", &name),
                                ("priority", &label(&format!("processes.{kind}.{wanted}"))),
                            ],
                        ),
                        2500,
                    )
                }
            }
            _ => {
                // Efficiency mode and suspension: on or off, with the same three outcomes.
                let action = if kind == "suspend" {
                    "suspend"
                } else {
                    "efficiency"
                };
                let state = if boolean(value, "on") { "on" } else { "off" };
                if failed.len() == total {
                    (
                        ToastKind::Error,
                        format!(
                            "{}：{first_error}",
                            goodgood_core::i18n::format(
                                &format!("actions.{action}.{state}.failed"),
                                &[("name", &name)]
                            )
                        ),
                        5000,
                    )
                } else if !failed.is_empty() {
                    (
                        ToastKind::Error,
                        goodgood_core::i18n::format(
                            &format!("actions.{action}.{state}.partial"),
                            // Suspension texts name the first cause; efficiency's ignore it.
                            &[
                                ("count", &(total - failed.len())),
                                ("failed", &failed.len()),
                                ("error", &first_error),
                            ],
                        ),
                        5000,
                    )
                } else {
                    (
                        ToastKind::Success,
                        goodgood_core::i18n::format(
                            &format!("actions.{action}.{state}.done"),
                            &[("name", &name)],
                        ),
                        2500,
                    )
                }
            }
        };
        if kind_out == ToastKind::Error && outdated {
            // Denied while the service needs an update: the notice leads to its card.
            self.toast_with(
                ToastKind::Error,
                text_out,
                10000,
                vec![(
                    label("settings.privilege.update"),
                    Rc::new(
                        |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                            this.locate_setting("privilege", "privilegedService", window, cx)
                        },
                    ),
                )],
            );
        } else {
            self.toast_with(kind_out, text_out, ms, vec![]);
        }
    }

    /// Opens Settings on the rule for `name`, creating one first.
    pub(in crate::frontend) fn add_rule_for(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if name.is_empty() {
            return;
        }
        let rules = values(&self.data["settings"]["rules"]).to_vec();
        if let Some(rule) = rules
            .iter()
            .find(|r| model::same_executable_name(text(r, "name"), name))
        {
            self.ui.focus_rule = Some((text(rule, "id").to_owned(), Instant::now()));
            self.preference("settingsSection", json!("rules"), window, cx);
            return;
        }
        let processes = values(&self.snapshot["processes"]);
        let same = processes
            .iter()
            .filter(|p| model::same_executable_name(text(p, "name"), name))
            .collect::<Vec<_>>();
        let process = same.first().cloned().cloned().unwrap_or(Value::Null);
        let broad = SHARED_HOSTS.contains(&name.to_ascii_lowercase().as_str())
            || same
                .iter()
                .map(|p| text(p, "path").to_lowercase())
                .collect::<HashSet<_>>()
                .len()
                > 1;
        let display = name_of(&same).unwrap_or_else(|| name.to_owned());
        let name = name.to_owned();
        let create = move |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
            let priority = process["priorityClass"]
                .as_str()
                .filter(|p| *p != "normal" && PRIORITIES.contains(p))
                .map(|p| json!(p))
                .unwrap_or(Value::Null);
            let id = format!(
                "native-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            );
            let mut rules = values(&this.data["settings"]["rules"]).to_vec();
            rules.push(
                json!({"id":id,"name":name,"enabled":true,"priority":priority,
                "efficiency":if boolean(&process,"efficiency") {json!(true)} else {Value::Null}}),
            );
            this.request(
                "set_rules",
                json!({"rules":rules}),
                Some("settings"),
                window,
                cx,
            );
            this.ui.focus_rule = Some((id, Instant::now()));
            this.preference("settingsSection", json!("rules"), window, cx);
        };
        if broad {
            self.ask(
                label("actions.ruleScope.title"),
                tr!("actions.ruleScope.body", name = display),
                label("actions.ruleScope.confirm"),
                false,
                create,
                window,
                cx,
            );
        } else {
            create(self, window, cx);
        }
    }

    /// Restarts Explorer with a pending notice, then says how it went.
    pub(super) fn restart_explorer(
        &mut self,
        shell: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ui.busy.contains("explorer") {
            return;
        }
        self.ui.busy.insert("explorer".into());
        if boolean(&shell, "locker") {
            self.ui
                .errors
                .insert("explorerLocker".into(), String::new());
        }
        let pending = self.toast_with(
            ToastKind::Info,
            label("tasks.explorer.restarting"),
            60000,
            vec![],
        );
        self.ui
            .errors
            .insert("explorerToast".into(), pending.to_string());
        // A fixture shows the restart under way but never asks for it; a
        // test control (`resolve`) answers in its place.
        if self.options.fixture.is_some() {
            return;
        }
        self.request(
            "restart_explorer",
            json!({"pid":shell["pid"],"createTime":shell["createTime"]}),
            None,
            window,
            cx,
        );
    }

    pub(super) fn explorer_finished(&mut self, error: Option<&Value>) {
        self.ui.busy.remove("explorer");
        self.ui.errors.remove("explorerLocker");
        if let Some(id) = self
            .ui
            .errors
            .remove("explorerToast")
            .and_then(|id| id.parse::<u64>().ok())
        {
            self.dismiss_toast(id);
        }
        let Some(error) = error else {
            self.notify_toast(ToastKind::Success, label("tasks.explorer.done"));
            return;
        };
        let kind = text(error, "kind");
        let key = if matches!(
            kind,
            "stale" | "unsupported" | "permission" | "prepare" | "shutdown" | "restore" | "busy"
        ) {
            format!("tasks.explorer.error.{kind}")
        } else {
            "tasks.explorer.error.prepare".into()
        };
        let mut message = label(&key);
        if let Some(code) = hex_code(&error["code"]) {
            message = format!("{message} {code}");
        }
        let actions: Vec<(String, Handler)> = if boolean(error, "shellMissing") {
            vec![(
                label("tasks.explorer.recover"),
                Rc::new(
                    |this: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| {
                        this.open_dialog(
                            "task",
                            json!({"command":"%WINDIR%\\explorer.exe"}),
                            window,
                            cx,
                        )
                    },
                ),
            )]
        } else {
            vec![]
        };
        self.toast_with(ToastKind::Error, message, 15000, actions);
    }

    /// Runs the new task's command.
    pub(super) fn run_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.modal.as_mut().filter(|m| m.kind == "task") else {
            return;
        };
        if self.ui.busy.contains("task") || self.ui.busy.contains("pick") {
            return;
        }
        let command = self
            .forms
            .get("value")
            .map(|v| v.read(cx).value().to_string())
            .unwrap_or_default();
        if !valid_task(&command) {
            modal.args["failure"] = json!({"kind":"invalid"});
            window.refresh();
            return;
        }
        modal.args["failure"] = Value::Null;
        let elevated = boolean(&modal.args, "elevated");
        self.ui.busy.insert("task".into());
        self.request(
            "run_task",
            json!({"command":command.trim(),"elevated":elevated}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    pub(super) fn task_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let busy = self.ui.busy.contains("task");
        let pending = busy || self.ui.busy.contains("pick");
        let elevated = boolean(&modal.args, "elevated");
        let command = self
            .forms
            .get("value")
            .map(|v| v.read(cx).value().to_string())
            .unwrap_or_default();
        let failure = modal.args["failure"].clone();
        let failure_kind = text(&failure, "kind").to_owned();
        let shown_error = !failure_kind.is_empty() && failure_kind != "cancelled";
        let feedback = if !failure_kind.is_empty() {
            let key = format!("tasks.error.{failure_kind}");
            let message = label(&key);
            Some((
                if message == key {
                    label("tasks.error.os")
                } else {
                    message
                },
                if failure_kind == "cancelled" {
                    None
                } else {
                    hex_code(&failure["code"])
                },
            ))
        } else {
            None
        };
        // The dialog keeps its scrollbar's gutter (`scrollbar-gutter: stable`):
        // header, body and footer all end that far from its right edge.
        dialog
            .child(
                self.dialog_body(id).mr(px(scrollbar::SIZE)).child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(14.))
                                .pt(px(26.))
                                .px(px(24.))
                                .child(
                                    div()
                                        .size(px(44.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .border_1()
                                        .border_color(p.stroke)
                                        .rounded(px(10.))
                                        .bg(p.layer_strong)
                                        .child(icon("RunTaskIcon", p.accent).size(px(24.))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(5.))
                                        .child(self.dialog_title(modal.title.clone(), cx))
                                        .child(
                                            div()
                                                .text_size(theme::font(12.))
                                                .line_height(relative(1.6))
                                                .text_color(p.muted)
                                                .child(modal.body.clone()),
                                        ),
                                )
                                .child(
                                    self.btn(
                                        format!("modal-{id}-x"),
                                        "",
                                        Some("DismissIcon"),
                                        Tone::Plain,
                                    )
                                    .mt(px(-8.))
                                    .mr(px(-8.))
                                    .accessibility_label(label("common.close"))
                                    .inert(pending)
                                    .on_click(cx.listener(
                                        |this, _, window, cx| this.close_overlay(window, cx),
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .pt(px(22.))
                                .px(px(24.))
                                .pb(px(8.))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .mb(px(8.))
                                        .font_weight(theme::LABEL_WEIGHT)
                                        .child(label("tasks.command")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(8.))
                                        .child(div().flex_1().min_w_0().h(px(36.)).when_some(
                                            self.forms.get("value"),
                                            |d, input| {
                                                // Commands in the monospaced face, the
                                                // placeholder in the interface one. While
                                                // a run is pending, disable
                                                // the box without changing how it looks.
                                                d.child(
                                                    self.text_field(
                                                        input,
                                                        widgets::input(input)
                                                            .font_family(theme::MONO_FONT)
                                                            .readonly(pending),
                                                        Field::Bare,
                                                        label("tasks.placeholder").into(),
                                                        !pending,
                                                        window,
                                                        cx,
                                                    ),
                                                )
                                            },
                                        ))
                                        .child(
                                            self.btn(
                                                format!("modal-{id}-browse"),
                                                label("tasks.browse"),
                                                Some("FolderIcon"),
                                                Tone::Plain,
                                            )
                                            // A 32 px `.btn` at the top of the 36 px row.
                                            .flex_shrink_0()
                                            .inert(pending)
                                            .on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    if this.options.fixture.is_some() {
                                                        return;
                                                    }
                                                    this.ui.busy.insert("pick".into());
                                                    this.request(
                                                        "pick_path",
                                                        json!({"folder":false,"task":true}),
                                                        None,
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(("task-elevated", id))
                                        .mt(px(20.))
                                        .flex()
                                        .items_start()
                                        .gap(px(10.))
                                        .cursor_pointer()
                                        .when(!pending, |d| {
                                            d.on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(modal) = &mut this.modal
                                                    && modal.id == id
                                                {
                                                    let on = !boolean(&modal.args, "elevated");
                                                    modal.args["elevated"] = json!(on);
                                                    modal.args["failure"] = Value::Null;
                                                }
                                                window.refresh();
                                                cx.notify();
                                            }))
                                        })
                                        .child(
                                            div()
                                                .mt(px(2.))
                                                .size(px(17.))
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(4.))
                                                .border_1()
                                                .border_color(if elevated {
                                                    p.accent
                                                } else {
                                                    p.muted
                                                })
                                                .bg(if elevated {
                                                    p.accent
                                                } else {
                                                    p.background.opacity(0.)
                                                })
                                                .when(elevated, |d| {
                                                    d.child(
                                                        icon("CheckIcon", p.on_accent)
                                                            .size(px(12.)),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(8.))
                                                        .child(label("tasks.administrator"))
                                                        .child(
                                                            icon("ShieldIcon", p.muted)
                                                                .size(px(14.)),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .mt(px(3.))
                                                        .min_h(px(36.))
                                                        .text_size(theme::font(12.))
                                                        .line_height(relative(1.5))
                                                        .text_color(p.muted)
                                                        .child(label(if elevated {
                                                            "tasks.administratorHint"
                                                        } else {
                                                            "tasks.standardHint"
                                                        })),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .min_h(px(62.))
                                        .pt(px(8.))
                                        .text_size(theme::font(12.))
                                        .line_height(relative(1.5))
                                        .text_color(if shown_error { p.danger } else { p.muted })
                                        .flex()
                                        .flex_col()
                                        .when_some(feedback, |d, (message, code)| {
                                            d.child(message).when_some(code, |d, code| {
                                                d.child(
                                                    div().text_size(theme::font(11.)).child(code),
                                                )
                                            })
                                        })
                                        .when(failure_kind.is_empty() && busy, |d| {
                                            d.child(label("tasks.waiting"))
                                        }),
                                ),
                        ),
                ),
            )
            .footer(
                self.measure(id, 1).mr(px(scrollbar::SIZE)).child(
                    self.dialog_footer()
                        .child(
                            self.btn(
                                format!("modal-{id}-cancel"),
                                label("common.cancel"),
                                None,
                                Tone::Plain,
                            )
                            .min_w(px(96.))
                            .inert(pending)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_overlay(window, cx)),
                            ),
                        )
                        .child(
                            self.btn(
                                format!("modal-{id}-run"),
                                label(if busy { "tasks.running" } else { "tasks.run" }),
                                None,
                                Tone::Accent,
                            )
                            .min_w(px(96.))
                            .track_focus(&self.primary_focus(id, cx))
                            .inert(pending || !valid_task(&command))
                            .on_click(cx.listener(|this, _, window, cx| this.run_task(window, cx))),
                        ),
                ),
            )
    }
}

impl Desktop {
    /// Asks for the target's estimated size and the default folder's space.
    pub(super) fn dump_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.modal.as_ref().filter(|modal| modal.kind == "dump") else {
            return;
        };
        let pid = modal.args["pid"].clone();
        let create_time = modal.args["createTime"].clone();
        self.request(
            "dump_info",
            json!({"pid":pid,"createTime":create_time,"folder":Value::Null}),
            None,
            window,
            cx,
        );
        window.refresh();
        cx.notify();
    }

    /// Opens the folder picker for the dump's destination.
    pub(super) fn dump_pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready = self
            .modal
            .as_ref()
            .filter(|modal| modal.kind == "dump")
            .is_some_and(|modal| {
                !boolean(&modal.args, "running")
                    && dump_folder_ready(&modal.args, modal.error.is_some())
            });
        if !ready || self.ui.busy.contains("pick") {
            return;
        }
        self.ui.busy.insert("pick".into());
        self.request("pick_path", json!({"folder":true}), None, window, cx);
        window.refresh();
        cx.notify();
    }

    /// The destination folder was picked: check its room before starting.
    pub(super) fn dump_picked(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let request = {
            let Some(modal) = self.modal.as_mut().filter(|modal| modal.kind == "dump") else {
                return;
            };
            if boolean(&modal.args, "running") {
                return;
            }
            begin_dump_info_check(&mut modal.args, &mut modal.error, path)
        };
        self.request("dump_info", request, None, window, cx);
        window.refresh();
        cx.notify();
    }

    /// The size and room came back: show them, and start once a picked folder
    /// has room.
    pub(super) fn dump_info_done(
        &mut self,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = {
            let Some(modal) = self.modal.as_mut().filter(|modal| modal.kind == "dump") else {
                return;
            };
            if boolean(&modal.args, "running")
                || value["pid"] != modal.args["pid"]
                || value["createTime"] != modal.args["createTime"]
            {
                return;
            }
            if let Some(folder) = modal.args["folder"].as_str()
                && value["folder"].as_str() != Some(folder)
            {
                return;
            }
            modal.args["info"] = value.clone();
            let sufficient = boolean(value, "sufficient");
            modal.error = (!sufficient).then(|| label("actions.dump.insufficient"));
            (sufficient && boolean(&modal.args, "picked")).then_some(modal.id)
        };
        if let Some(id) = start {
            self.dump_begin(id, window, cx);
        } else {
            window.refresh();
            cx.notify();
        }
    }

    fn dump_begin(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let request = {
            let Some(modal) = self
                .modal
                .as_mut()
                .filter(|modal| modal.id == id && modal.kind == "dump")
            else {
                return;
            };
            if boolean(&modal.args, "running") {
                return;
            }
            let folder = text(&modal.args, "folder").to_owned();
            if folder.is_empty() {
                return;
            }
            let expected = modal.args["info"]["expected"].clone();
            modal.args["running"] = json!(true);
            modal.args["cancelling"] = json!(false);
            modal.args["progress"] = json!({"written":0,"total":expected});
            modal.error = None;
            json!({
                "pid": modal.args["pid"],
                "createTime": modal.args["createTime"],
                "folder": folder,
                "name": modal.args["name"],
            })
        };
        crate::commands::begin_dump(self.host.state::<crate::AppState>());
        self.request("create_dump", request, None, window, cx);
        window.refresh();
        cx.notify();
    }

    /// Reports the written size while the dump runs.
    pub(in crate::frontend) fn dump_progress(
        &mut self,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if let Some(modal) = self
            .modal
            .as_mut()
            .filter(|modal| modal.kind == "dump" && boolean(&modal.args, "running"))
            && modal.args["pid"] == value["pid"]
            && modal.args["createTime"] == value["createTime"]
        {
            modal.args["progress"] = json!({"written": value["written"], "total": value["total"]});
            changed = true;
        }
        if changed {
            window.refresh();
            cx.notify();
        }
    }

    /// Asks the running dump to cancel; its partial file is removed.
    pub(in crate::frontend) fn dump_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut cancel = false;
        if let Some(modal) = self
            .modal
            .as_mut()
            .filter(|modal| modal.kind == "dump" && boolean(&modal.args, "running"))
            && !boolean(&modal.args, "cancelling")
        {
            modal.args["cancelling"] = json!(true);
            cancel = true;
        }
        if cancel {
            crate::commands::cancel_dump(self.host.state::<crate::AppState>());
        }
        window.refresh();
        cx.notify();
    }

    /// The dump ended: say where it went with a button to show it, or that
    /// it was cancelled.
    pub(super) fn dump_finished(
        &mut self,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self
            .modal
            .as_ref()
            .filter(|modal| modal.kind == "dump")
            .map(|modal| text(&modal.args, "name").to_owned())
            .unwrap_or_default();
        if let Some(path) = value.as_str() {
            self.close_overlay(window, cx);
            let reveal = path.to_owned();
            self.toast_with(
                ToastKind::Success,
                tr!("actions.dump.done", name = name),
                15000,
                vec![(
                    label("actions.dump.openFolder"),
                    Rc::new(
                        move |this: &mut Desktop,
                              window: &mut Window,
                              cx: &mut Context<Desktop>| {
                            this.request(
                                "reveal_in_explorer",
                                json!({"path": reveal}),
                                None,
                                window,
                                cx,
                            );
                        },
                    ),
                )],
            );
        } else {
            self.close_overlay(window, cx);
            self.notify_toast(ToastKind::Info, label("actions.dump.cancelled"));
        }
        window.refresh();
        cx.notify();
    }

    pub(super) fn dump_failed(
        &mut self,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .modal
            .as_ref()
            .is_some_and(|modal| modal.kind == "dump")
        {
            self.close_overlay(window, cx);
        }
        self.notify_toast(ToastKind::Error, message);
        window.refresh();
        cx.notify();
    }

    pub(super) fn dump_info_failed(
        &mut self,
        args: &Value,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(modal) = self.modal.as_mut().filter(|modal| modal.kind == "dump")
            && apply_dump_info_failure(&mut modal.args, &mut modal.error, args, message)
        {
            window.refresh();
            cx.notify();
        }
    }

    pub(super) fn dump_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let running = boolean(&modal.args, "running");
        let cancelling = boolean(&modal.args, "cancelling");
        let name = text(&modal.args, "name");
        let pid = modal.args["pid"].clone();
        let info = &modal.args["info"];
        let folder = modal.args["folder"]
            .as_str()
            .or_else(|| info["folder"].as_str())
            .unwrap_or("");
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.dialog_title(modal.title.clone(), cx))
            .child(
                div()
                    .text_size(theme::font(12.))
                    .line_height(relative(1.5))
                    .text_color(p.muted)
                    .child(tr!("actions.dump.body", pid = pid)),
            );
        if running {
            content = content.child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .child(tr!("actions.dump.writing", name = name)),
            );
            let progress = &modal.args["progress"];
            let written = number(progress, "written").max(0.) as u64;
            let total = number(progress, "total").max(0.) as u64;
            let fraction = (total > 0).then(|| (written as f32 / total as f32).clamp(0., 1.));
            content = content.child(self.progress_bar(fraction, cx));
            if total > 0 {
                content =
                    content.child(div().text_size(theme::font(12.)).text_color(p.muted).child(
                        tr!(
                            "actions.dump.progress",
                            written = theme::bytes(written as f64, false),
                            total = theme::bytes(total as f64, false)
                        ),
                    ));
            }
            if cancelling {
                content = content.child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(label("actions.dump.cancelling")),
                );
            }
        } else {
            let missing = label("format.missing");
            let expected = info
                .as_object()
                .map(|_| theme::bytes(number(info, "expected"), false))
                .unwrap_or_else(|| missing.clone());
            let available = info
                .as_object()
                .map(|_| theme::bytes(number(info, "available"), false))
                .unwrap_or_else(|| missing.clone());
            let fact = |label: String, value: String, tone: Option<Hsla>| {
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .w(px(110.))
                            .flex_shrink_0()
                            .text_color(p.muted)
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(tone.unwrap_or(p.ink))
                            .child(value),
                    )
            };
            let short = info.is_object() && !boolean(info, "sufficient");
            content = content
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(fact(label("actions.dump.expectedSize"), expected, None))
                        .child(fact(label("actions.dump.folder"), folder.to_owned(), None))
                        .child(fact(
                            label("actions.dump.freeSpace"),
                            available,
                            short.then_some(p.io),
                        )),
                )
                .child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.stroke)
                        .bg(p.layer_strong)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(icon("WarningIcon", p.io).size(px(14.)).flex_shrink_0())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(theme::font(12.))
                                .line_height(relative(1.5))
                                .text_color(p.muted)
                                .child(label("actions.dump.warning")),
                        ),
                );
            if info.is_null() && modal.error.is_none() {
                content = content.child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(label("actions.dump.loading")),
                );
            }
            if let Some(error) = modal.error.clone() {
                content = content.child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.danger)
                        .child(error),
                );
            }
        }
        let footer = if running {
            self.dialog_footer().child(
                self.btn(
                    format!("modal-{id}-cancel-dump"),
                    label("common.cancel"),
                    None,
                    Tone::Plain,
                )
                .min_w(px(96.))
                .track_focus(&self.primary_focus(id, cx))
                .inert(cancelling)
                .on_click(cx.listener(|this, _, window, cx| this.dump_cancel(window, cx))),
            )
        } else {
            let ready = dump_folder_ready(&modal.args, modal.error.is_some());
            self.dialog_footer()
                .child(
                    self.btn(
                        format!("modal-{id}-cancel"),
                        label("common.cancel"),
                        None,
                        Tone::Plain,
                    )
                    .min_w(px(96.))
                    .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
                )
                .child(
                    self.btn(
                        format!("modal-{id}-pick"),
                        label("actions.dump.chooseFolder"),
                        None,
                        Tone::Accent,
                    )
                    .min_w(px(120.))
                    .track_focus(&self.primary_focus(id, cx))
                    .inert(!ready || self.ui.busy.contains("pick"))
                    .on_click(cx.listener(|this, _, window, cx| this.dump_pick_folder(window, cx))),
                )
        };
        dialog
            .child(
                self.dialog_body(id).child(
                    div()
                        .pt(px(22.))
                        .px(px(24.))
                        .pb(px(20.))
                        .flex()
                        .flex_col()
                        .child(content),
                ),
            )
            .footer(self.measure(id, 1).child(footer))
    }
}

/// Whether the folder can be chosen or checked again: either the room check
/// answered, or it failed and the error asks for another folder.
fn dump_folder_ready(args: &Value, failed: bool) -> bool {
    args["info"].is_object() || failed
}

/// Starts checking a picked folder, clearing the previous answer so the
/// picker stays disabled until the new answer arrives.
fn begin_dump_info_check(args: &mut Value, error: &mut Option<String>, path: &str) -> Value {
    args["folder"] = json!(path);
    args["picked"] = json!(true);
    args["info"] = Value::Null;
    *error = None;
    json!({
        "pid": args["pid"],
        "createTime": args["createTime"],
        "folder": path,
    })
}

/// Applies a failure only when it belongs to the current check, so a late
/// failure from another dialog or an earlier folder is ignored.
fn apply_dump_info_failure(
    args: &mut Value,
    error: &mut Option<String>,
    request: &Value,
    message: String,
) -> bool {
    if !dump_info_failure_matches(args, request) {
        return false;
    }
    *error = Some(message);
    true
}

/// Whether a failed `dump_info` request was sent for the dialog's current
/// process instance and folder; a late failure from another dialog or an
/// earlier folder is ignored.
fn dump_info_failure_matches(modal_args: &Value, request: &Value) -> bool {
    modal_args["pid"] == request["pid"]
        && modal_args["createTime"] == request["createTime"]
        && modal_args["folder"] == request["folder"]
}

#[cfg(test)]
mod tests {
    // Named imports keep the glob-imported GPUI `test` macro out of scope.
    use super::{
        apply_dump_info_failure, begin_dump_info_check, dump_folder_ready,
        dump_info_failure_matches,
    };
    use serde_json::{Value, json};

    #[test]
    fn a_late_dump_info_failure_does_not_reach_another_process() {
        let a = json!({"pid":100,"createTime":1,"folder":Value::Null});
        let b = json!({"pid":200,"createTime":2});
        assert!(!dump_info_failure_matches(&b, &a));
        // The same process with an earlier folder does not take a picked
        // folder's failure either.
        let picked = json!({"pid":100,"createTime":1,"folder":"C:\\dumps"});
        assert!(!dump_info_failure_matches(&picked, &a));
        assert!(dump_info_failure_matches(&a, &a));
        assert!(dump_info_failure_matches(
            &b,
            &json!({"pid":200,"createTime":2,"folder":Value::Null})
        ));
    }

    #[test]
    fn a_failed_folder_check_can_pick_another_folder_and_retry() {
        let mut args = json!({
            "pid": 100,
            "createTime": 1,
            "folder": Value::Null,
            "info": Value::Null,
        });
        let mut error = None;
        // Loading the first estimate does not enable the picker yet.
        assert!(!dump_folder_ready(&args, error.is_some()));

        // The default folder check failed: choosing a folder is available.
        let request = json!({"pid":100,"createTime":1,"folder":Value::Null});
        assert!(apply_dump_info_failure(
            &mut args,
            &mut error,
            &request,
            "failed".into()
        ));
        assert!(dump_folder_ready(&args, error.is_some()));

        // A folder was picked and is being checked: the picker waits.
        let request = begin_dump_info_check(&mut args, &mut error, "C:\\dumps");
        assert!(error.is_none());
        assert!(!dump_folder_ready(&args, error.is_some()));
        assert_eq!(request["folder"], "C:\\dumps");

        // That folder's check failed: another folder can be picked.
        assert!(apply_dump_info_failure(
            &mut args,
            &mut error,
            &request,
            "denied".into()
        ));
        assert!(dump_folder_ready(&args, error.is_some()));

        // Retrying with another folder clears the old error and request.
        let request = begin_dump_info_check(&mut args, &mut error, "D:\\dumps");
        assert!(error.is_none());
        assert!(!dump_folder_ready(&args, error.is_some()));
        assert_eq!(args["folder"], "D:\\dumps");
        assert_eq!(request["folder"], "D:\\dumps");

        // A late failure for the earlier folder does not replace this check.
        let old = json!({"pid":100,"createTime":1,"folder":"C:\\dumps"});
        assert!(!apply_dump_info_failure(
            &mut args,
            &mut error,
            &old,
            "stale".into()
        ));
        assert!(error.is_none());

        // A successful answer enables the picker again.
        args["info"] = json!({"folder":"D:\\dumps","sufficient":true});
        assert!(dump_folder_ready(&args, error.is_some()));
    }
}
