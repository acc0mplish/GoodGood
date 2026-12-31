//! Processor choices of a rule: the affinity and reservation controls, the
//! overlap warning between reserving rules, and the processor picker dialog.
//! The masks come from the core's own `CpuInfo`, so the controls cannot
//! disagree with what the rule engine applies.
use super::*;
use crate::frontend::dialogs::Modal;
use goodgood_core::actions::AffinityMask;
use goodgood_core::hardware::{CorePreset, CpuInfo, CpuThread};
use gpui_kit::component::dialog::Dialog;
use std::collections::HashMap;

/// The logical processors of the snapshot, in the core's order.
pub(super) fn cpu_of(snapshot: &Value) -> CpuInfo {
    let threads: Vec<CpuThread> = snapshot["hardware"]["cpu"]["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|thread| {
            Some(CpuThread {
                group: u16::try_from(thread["group"].as_u64()?).ok()?,
                processor: u8::try_from(thread["processor"].as_u64()?).ok()?,
                core: u32::try_from(thread["core"].as_u64().unwrap_or_default())
                    .unwrap_or_default(),
                efficient: boolean(thread, "efficient"),
                low_power: boolean(thread, "lowPower"),
                l3_group: thread["l3Group"].as_u64().map(|group| group as u32),
            })
        })
        .collect();
    let mut cpu = CpuInfo::default();
    cpu.threads.extend(threads);
    cpu
}

fn preset_of(affinity: &Value) -> Option<CorePreset> {
    match affinity["preset"].as_str()? {
        "performance" => Some(CorePreset::Performance),
        "efficiency" => Some(CorePreset::Efficiency),
        _ => None,
    }
}

/// The processor set a rule's affinity names on this machine. None when the
/// machine cannot give it, which the rule engine counts as unsupported.
pub(super) fn mask_of(affinity: &Value, cpu: &CpuInfo) -> Option<AffinityMask> {
    match affinity["kind"].as_str()? {
        "processors" => {
            let group = u16::try_from(affinity["group"].as_u64()?).ok()?;
            let mut mask = 0u64;
            for processor in affinity["processors"].as_array()? {
                let processor = processor.as_u64().filter(|p| *p < 64)?;
                mask |= 1u64 << processor;
            }
            (mask != 0).then_some(AffinityMask { group, mask })
        }
        "cores" => cpu.preset_mask(preset_of(affinity)?),
        _ => None,
    }
}

/// For each enabled reserving rule, how many of its processors other enabled
/// reserving rules name in the same group. The rule engine takes those out of
/// both rules, so the card warns about them.
pub(super) fn shared_counts(rules: &[Value], cpu: &CpuInfo) -> HashMap<String, u64> {
    let reserved: Vec<(String, AffinityMask)> = rules
        .iter()
        .filter(|rule| boolean(rule, "enabled") && boolean(rule, "reserve"))
        .filter_map(|rule| {
            Some((
                text(rule, "id").to_owned(),
                mask_of(&rule["affinity"], cpu)?,
            ))
        })
        .collect();
    reserved
        .iter()
        .enumerate()
        .filter_map(|(i, (id, mine))| {
            let others = reserved
                .iter()
                .enumerate()
                .filter(|(j, (_, other))| *j != i && other.group == mine.group)
                .fold(0u64, |taken, (_, (_, other))| taken | other.mask);
            let shared = u64::from((mine.mask & others).count_ones());
            (shared > 0).then(|| (id.clone(), shared))
        })
        .collect()
}

/// What the affinity select offers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Keep,
    Performance,
    Efficiency,
    Custom,
}

/// The select's options and the index of the rule's current choice. A preset
/// option is left out on a CPU that cannot give it, unless the rule uses it.
pub(super) fn affinity_options(affinity: &Value, cpu: &CpuInfo) -> (Vec<Choice>, Option<usize>) {
    let current = match affinity["kind"].as_str() {
        Some("processors") => Choice::Custom,
        Some("cores") => match preset_of(affinity) {
            Some(CorePreset::Performance) => Choice::Performance,
            Some(CorePreset::Efficiency) => Choice::Efficiency,
            None => Choice::Keep,
        },
        _ => Choice::Keep,
    };
    let mut options = vec![Choice::Keep];
    for (choice, preset) in [
        (Choice::Performance, CorePreset::Performance),
        (Choice::Efficiency, CorePreset::Efficiency),
    ] {
        if current == choice || cpu.preset_mask(preset).is_some() {
            options.push(choice);
        }
    }
    options.push(Choice::Custom);
    let index = options.iter().position(|choice| *choice == current);
    (options, index)
}

pub(super) fn affinity_label(choice: Choice, affinity: &Value) -> String {
    match choice {
        Choice::Keep => label("settings.rules.affinity.keep"),
        Choice::Performance => label("settings.rules.affinity.performance"),
        Choice::Efficiency => label("settings.rules.affinity.efficiency"),
        Choice::Custom if affinity["kind"].as_str() == Some("processors") => {
            let count = values(&affinity["processors"]).len() as u64;
            tr!("settings.rules.affinity.selected", count = count)
        }
        Choice::Custom => label("settings.rules.affinity.custom"),
    }
}

impl Desktop {
    /// Applies a choice from the affinity select. The custom choice opens the
    /// picker, which applies only when the user confirms it.
    pub(super) fn choose_affinity(
        &mut self,
        id: &str,
        name: &str,
        affinity: &Value,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match choice {
            // Leaving the affinity also ends the reservation.
            Choice::Keep => {
                self.update_rule(id, json!({"affinity": null, "reserve": false}), window, cx)
            }
            Choice::Performance => self.update_rule(
                id,
                json!({"affinity": {"kind": "cores", "preset": "performance"}}),
                window,
                cx,
            ),
            Choice::Efficiency => self.update_rule(
                id,
                json!({"affinity": {"kind": "cores", "preset": "efficiency"}}),
                window,
                cx,
            ),
            Choice::Custom => {
                let (group, selected) = if affinity["kind"].as_str() == Some("processors") {
                    (affinity["group"].clone(), affinity["processors"].clone())
                } else {
                    (Value::Null, json!([]))
                };
                self.open_dialog(
                    "ruleAffinity",
                    json!({"id": id, "name": name, "group": group, "selected": selected}),
                    window,
                    cx,
                );
            }
        }
    }

    /// Toggles one processor in the picker. Only one processor group can be
    /// chosen, so a processor of another group starts a new selection.
    pub(in crate::frontend) fn toggle_rule_processor(
        &mut self,
        group: u16,
        processor: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self
            .modal
            .as_mut()
            .filter(|modal| modal.kind == "ruleAffinity")
        else {
            return;
        };
        let mut selected: Vec<u64> = values(&modal.args["selected"])
            .iter()
            .filter_map(|p| p.as_u64())
            .collect();
        if modal.args["group"].as_u64() != Some(u64::from(group)) {
            selected.clear();
        }
        let processor = u64::from(processor);
        match selected.iter().position(|p| *p == processor) {
            Some(index) => {
                selected.remove(index);
            }
            None => selected.push(processor),
        }
        modal.args["group"] = if selected.is_empty() {
            Value::Null
        } else {
            json!(group)
        };
        modal.args["selected"] = json!(selected);
        window.refresh();
        cx.notify();
    }

    /// Saves the picked processors as the rule's affinity. Nothing happens
    /// while no processor is picked.
    pub(in crate::frontend) fn apply_rule_affinity(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self
            .modal
            .clone()
            .filter(|modal| modal.kind == "ruleAffinity")
        else {
            return;
        };
        let Some(group) = modal.args["group"].as_u64() else {
            return;
        };
        let mut processors: Vec<u64> = values(&modal.args["selected"])
            .iter()
            .filter_map(|p| p.as_u64())
            .collect();
        if processors.is_empty() {
            return;
        }
        processors.sort_unstable();
        let id = text(&modal.args, "id").to_owned();
        self.update_rule(
            &id,
            json!({"affinity": {"kind": "processors", "group": group, "processors": processors}}),
            window,
            cx,
        );
        self.close_overlay(window, cx);
    }

    /// The picker: one grid of logical processors per processor group.
    pub(in crate::frontend) fn rule_affinity_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let cpu = cpu_of(&self.snapshot);
        let chosen_group = modal.args["group"].as_u64();
        let chosen: Vec<u64> = values(&modal.args["selected"])
            .iter()
            .filter_map(|v| v.as_u64())
            .collect();
        let mut groups: Vec<Vec<CpuThread>> = Vec::new();
        for thread in &cpu.threads {
            match groups.last_mut() {
                Some(group) if group[0].group == thread.group => group.push(*thread),
                _ => groups.push(vec![*thread]),
            }
        }
        let sections = groups
            .iter()
            .map(|group| {
                let group_no = u64::from(group[0].group);
                let tiles = group
                    .iter()
                    .map(|thread| {
                        let on = chosen_group == Some(group_no)
                            && chosen.contains(&u64::from(thread.processor));
                        let kind = if thread.low_power {
                            "performance.cpu.coreKind.lp"
                        } else if thread.efficient {
                            "performance.cpu.coreKind.e"
                        } else {
                            "performance.cpu.coreKind.p"
                        };
                        let processor = thread.processor;
                        self.btn_small(
                            format!("rule-cpu-{group_no}-{processor}"),
                            processor.to_string(),
                            None,
                            if on { Tone::Accent } else { Tone::Plain },
                        )
                        .tooltip(move |window, cx| widgets::tooltip(label(kind), window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_rule_processor(group_no as u16, processor, window, cx)
                        }))
                        .into_any_element()
                    })
                    .collect::<Vec<_>>();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_color(p.muted)
                            .text_size(theme::font(12.))
                            .child(tr!("settings.rules.dialog.group", group = group_no)),
                    )
                    .child(div().flex().flex_wrap().gap(px(6.)).children(tiles))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let count = if chosen_group.is_some() {
            chosen.len() as u64
        } else {
            0
        };
        let status = if count == 0 {
            label("settings.rules.dialog.empty")
        } else {
            tr!("settings.rules.dialog.selected", count = count)
        };
        let cancel = self
            .btn(
                "rule-affinity-cancel",
                label("common.cancel"),
                None,
                Tone::Plain,
            )
            .min_w(px(82.))
            .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx)));
        let apply = self
            .btn(
                "rule-affinity-apply",
                label("settings.rules.dialog.apply"),
                None,
                Tone::Accent,
            )
            .min_w(px(82.))
            .inert(count == 0)
            .on_click(cx.listener(|this, _, window, cx| this.apply_rule_affinity(window, cx)));
        dialog
            .child(
                self.dialog_body(id).child(
                    div()
                        .pt(px(22.))
                        .px(px(24.))
                        .pb(px(20.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .child(self.dialog_title(modal.title.clone(), cx))
                        .child(
                            div()
                                .text_color(p.muted)
                                .text_size(theme::font(13.))
                                .child(label("settings.rules.dialog.desc")),
                        )
                        .when(sections.is_empty(), |d| {
                            d.child(label("settings.rules.dialog.none"))
                        })
                        .children(sections),
                ),
            )
            .child(
                self.dialog_footer()
                    .justify_between()
                    .child(
                        div()
                            .text_color(p.muted)
                            .text_size(theme::font(13.))
                            .child(status),
                    )
                    .child(div().flex().gap(px(8.)).child(cancel).child(apply)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, affinity_options, cpu_of, mask_of, shared_counts};
    use serde_json::{Value, json};

    /// Processors 0..4 are performance cores, 4..6 efficiency cores and 6..8
    /// LP E-cores, all in group 0.
    fn hybrid() -> Value {
        let threads: Vec<Value> = (0u64..8)
            .map(|p| json!({"group": 0, "processor": p, "core": p, "efficient": p >= 4, "lowPower": p >= 6}))
            .collect();
        json!({"hardware": {"cpu": {"threads": threads}}})
    }

    /// Four processors, none efficient.
    fn plain() -> Value {
        let threads: Vec<Value> = (0u64..4)
            .map(|p| json!({"group": 0, "processor": p, "core": p, "efficient": false, "lowPower": false}))
            .collect();
        json!({"hardware": {"cpu": {"threads": threads}}})
    }

    #[test]
    fn processors_name_their_mask_in_their_group() {
        let cpu = cpu_of(&hybrid());
        let mask = mask_of(
            &json!({"kind": "processors", "group": 0, "processors": [0, 2]}),
            &cpu,
        )
        .expect("two processors of group 0");
        assert_eq!((mask.group, mask.mask), (0, 0b101));
        assert!(
            mask_of(
                &json!({"kind": "processors", "group": 0, "processors": []}),
                &cpu
            )
            .is_none()
        );
        assert!(
            mask_of(
                &json!({"kind": "processors", "group": 0, "processors": [64]}),
                &cpu
            )
            .is_none()
        );
    }

    #[test]
    fn core_presets_follow_the_core_rule() {
        let cpu = cpu_of(&hybrid());
        let performance = mask_of(&json!({"kind": "cores", "preset": "performance"}), &cpu);
        assert_eq!(performance.map(|m| m.mask), Some(0b1111));
        // The efficiency preset leaves out the LP E-cores when the CPU has them.
        let efficiency = mask_of(&json!({"kind": "cores", "preset": "efficiency"}), &cpu);
        assert_eq!(efficiency.map(|m| m.mask), Some(0b0011_0000));
        assert!(mask_of(&json!({"kind": "cores", "preset": "turbo"}), &cpu).is_none());
    }

    #[test]
    fn reserved_rules_report_the_processors_they_share() {
        let cpu = cpu_of(&hybrid());
        let rules = vec![
            json!({"id": "a", "enabled": true, "reserve": true, "affinity": {"kind": "processors", "group": 0, "processors": [0, 1, 2]}}),
            json!({"id": "b", "enabled": true, "reserve": true, "affinity": {"kind": "processors", "group": 0, "processors": [2, 3]}}),
            json!({"id": "c", "enabled": true, "reserve": false, "affinity": {"kind": "processors", "group": 0, "processors": [1]}}),
            json!({"id": "d", "enabled": false, "reserve": true, "affinity": {"kind": "processors", "group": 0, "processors": [3]}}),
        ];
        let shared = shared_counts(&rules, &cpu);
        assert_eq!(shared.get("a"), Some(&1));
        assert_eq!(shared.get("b"), Some(&1));
        assert_eq!(shared.get("c"), None);
        assert_eq!(shared.get("d"), None);
    }

    #[test]
    fn presets_are_offered_only_where_the_cpu_gives_them() {
        let (options, current) = affinity_options(&json!(null), &cpu_of(&plain()));
        assert!(options == vec![Choice::Keep, Choice::Custom]);
        assert_eq!(current, Some(0));
        // A rule that already uses a preset keeps it selectable.
        let (options, current) = affinity_options(
            &json!({"kind": "cores", "preset": "efficiency"}),
            &cpu_of(&plain()),
        );
        assert!(options == vec![Choice::Keep, Choice::Efficiency, Choice::Custom]);
        assert_eq!(current, Some(1));
        let (options, _) = affinity_options(&json!(null), &cpu_of(&hybrid()));
        assert!(
            options
                == vec![
                    Choice::Keep,
                    Choice::Performance,
                    Choice::Efficiency,
                    Choice::Custom
                ]
        );
    }
}
