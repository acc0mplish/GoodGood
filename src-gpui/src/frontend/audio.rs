//! The processes that are playing audio, read by the `audio_sessions` command
//! on its own thread while the process page is shown. The state is also
//! written into the snapshot's process rows (`audio`, `audioMuted`), so the
//! list filter `audio:yes` and the row badges follow it.
use super::*;
use goodgood_core::audio::{AudioApp, AudioSnapshot};

#[derive(Default, PartialEq)]
pub(in crate::frontend) struct AudioState {
    pub available: bool,
    pub processes: HashMap<u64, AudioApp>,
}

impl AudioState {
    fn from_snapshot(snapshot: AudioSnapshot) -> Self {
        Self {
            available: snapshot.available,
            processes: snapshot
                .processes
                .into_iter()
                .map(|app| (u64::from(app.pid), app))
                .collect(),
        }
    }

    fn from_value(value: &Value) -> Self {
        serde_json::from_value::<AudioSnapshot>(value.clone())
            .map(Self::from_snapshot)
            .unwrap_or_default()
    }
}

impl Desktop {
    /// A snapshot of the audio sessions arrived (or failed): update the badge
    /// state, the snapshot's `audio` flags and the rows. Failures keep the
    /// process page working with no audio marks.
    pub(in crate::frontend) fn audio_arrived(
        &mut self,
        result: Result<Value, Value>,
        cx: &mut Context<Self>,
    ) {
        let next = match result {
            Ok(value) => AudioState::from_value(&value),
            Err(_) => AudioState::default(),
        };
        if next == self.audio {
            return;
        }
        self.audio = next;
        self.apply_audio_to_snapshot();
        if self.page == "processes" {
            self.rebuild_rows(false, cx);
        }
        cx.notify();
    }

    /// Polls the audio sessions on the process page. A fixture supplies its
    /// own state (`audioSessions` in the fixture) and makes no request.
    pub(in crate::frontend) fn poll_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.options.fixture.is_some()
            || self
                .pending
                .values()
                .any(|pending| pending.command == "audio_sessions")
        {
            return;
        }
        self.request("audio_sessions", json!({}), None, window, cx);
    }

    /// Writes the audio state of each process into the snapshot's rows so
    /// that the list filter and the badge draw from the same flags.
    pub(in crate::frontend) fn apply_audio_to_snapshot(&mut self) {
        if let Some(processes) = self.snapshot["processes"].as_array_mut() {
            for process in processes {
                let pid = process["pid"].as_u64().unwrap_or(0);
                let app = self.audio.processes.get(&pid);
                process["audio"] = json!(app.is_some_and(|app| app.active));
                process["audioMuted"] = json!(app.is_some_and(|app| app.muted));
            }
        }
    }

    /// The audio state of the given process IDs: the playing ones, whether
    /// all are muted and the mean volume.
    pub(in crate::frontend) fn audio_for_pids(
        &self,
        pids: &[u64],
    ) -> Option<(Vec<u32>, bool, f32)> {
        let apps: Vec<&AudioApp> = pids
            .iter()
            .filter_map(|pid| self.audio.processes.get(pid))
            .filter(|app| app.active)
            .collect();
        if apps.is_empty() {
            return None;
        }
        let playing = apps.iter().map(|app| app.pid).collect();
        let muted = apps.iter().all(|app| app.muted);
        let volume = apps.iter().map(|app| app.volume).sum::<f32>() / apps.len() as f32;
        Some((playing, muted, volume.clamp(0., 1.)))
    }

    /// The audio state of a row's processes.
    pub(in crate::frontend) fn audio_for_row(&self, row: &Row) -> Option<(Vec<u32>, bool, f32)> {
        let pids: Vec<u64> = if row.members.is_empty() {
            row.raw["pid"].as_u64().into_iter().collect()
        } else {
            row.members
                .iter()
                .filter_map(|member| member["pid"].as_u64())
                .collect()
        };
        self.audio_for_pids(&pids)
    }

    /// Mutes or unmutes the audio sessions of the given processes, updating
    /// the badge at once and asking the host to apply it.
    pub(in crate::frontend) fn audio_set_muted(
        &mut self,
        pids: Vec<u32>,
        muted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if pids.is_empty() {
            return;
        }
        for pid in &pids {
            if let Some(app) = self.audio.processes.get_mut(&u64::from(*pid)) {
                app.muted = muted;
            }
        }
        self.apply_audio_to_snapshot();
        if self.page == "processes" {
            self.rebuild_rows(false, cx);
        }
        self.request(
            "audio_set_muted",
            json!({"pids": pids, "muted": muted}),
            None,
            window,
            cx,
        );
        cx.notify();
    }

    /// Sets the volume (`0.0..=1.0`) of the audio sessions of the given
    /// processes.
    pub(in crate::frontend) fn audio_set_volume(
        &mut self,
        pids: Vec<u32>,
        volume: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if pids.is_empty() {
            return;
        }
        let volume = volume.clamp(0., 1.);
        for pid in &pids {
            if let Some(app) = self.audio.processes.get_mut(&u64::from(*pid)) {
                app.volume = volume;
                if volume > 0. {
                    app.muted = false;
                }
            }
        }
        self.apply_audio_to_snapshot();
        if self.page == "processes" {
            self.rebuild_rows(false, cx);
        }
        self.request(
            "audio_set_volume",
            json!({"pids": pids, "volume": volume}),
            None,
            window,
            cx,
        );
        cx.notify();
    }

    /// The selected process's or group's audio controls in the details pane.
    pub(in crate::frontend) fn details_audio(
        &self,
        members: &[&Value],
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let pids: Vec<u64> = members
            .iter()
            .filter_map(|member| member["pid"].as_u64())
            .collect();
        let (playing, muted, volume) = self.audio_for_pids(&pids)?;
        let p = self.palette;
        let percent = format!("{}%", (volume * 100.).round());
        let icon_name = if muted { "VolumeXIcon" } else { "Volume2Icon" };
        let control = |id: SharedString, glyph: &'static str, name: String, action: Action| {
            let tip = name.clone();
            Button::new(id)
                .size(px(24.))
                .flex_shrink_0()
                .rounded(px(4.))
                .text_color(p.ink)
                .hover(move |style| style.bg(p.hover))
                .accessibility_label(name)
                .tooltip(move |window, cx| widgets::tooltip(tip.clone(), window, cx))
                .child(icon(glyph, p.ink).w(px(14.)).h(px(14.)))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.act(action.clone(), window, cx)),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let mute_name = label(if muted {
            "details.audio.unmute"
        } else {
            "details.audio.mute"
        });
        let down = (volume - 0.1).clamp(0., 1.);
        let up = (volume + 0.1).clamp(0., 1.);
        let row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(icon_name, p.muted).size(px(14.)).flex_shrink_0())
            .child(div().text_color(p.muted).child(label(if muted {
                "details.audio.stateMuted"
            } else {
                "details.audio.statePlaying"
            })))
            .child(
                div()
                    .w(px(44.))
                    .text_right()
                    .font_features(theme::tabular())
                    .child(percent),
            )
            .child(control(
                "details-audio-down".into(),
                "MinusIcon",
                label("details.audio.lower"),
                Action::Preference(
                    "audioSetVolume".into(),
                    json!({"pids": playing.clone(), "volume": down}),
                ),
            ))
            .child(control(
                "details-audio-up".into(),
                "PlusIcon",
                label("details.audio.raise"),
                Action::Preference(
                    "audioSetVolume".into(),
                    json!({"pids": playing.clone(), "volume": up}),
                ),
            ))
            .child(control(
                "details-audio-mute".into(),
                if muted { "Volume2Icon" } else { "VolumeXIcon" },
                mute_name,
                Action::Preference(
                    "audioSetMuted".into(),
                    json!({"pids": playing, "muted": !muted}),
                ),
            ));
        Some(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .mt(px(20.))
                        .mb(px(6.))
                        .text_size(theme::font(12.))
                        .font_weight(theme::LABEL_WEIGHT)
                        .text_color(p.muted)
                        .child(label("details.section.audio")),
                )
                .child(row)
                .into_any_element(),
        )
    }
}
