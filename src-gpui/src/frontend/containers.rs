//! The Containers page: what it says when the engine is missing or refuses,
//! its footer, its menu and the setting that turns it on. The rows come from
//! `docker::ContainerView` (`list_containers`); nothing here asks the engine
//! for anything: the page's poll does, and only while the page is shown.
use super::*;

/// The engine's state as the page words it: the locale key of its sentence.
pub(super) fn status_key(status: &str) -> &'static str {
    match status {
        "ready" => "containers.status.ready",
        "notFound" => "containers.status.notFound",
        "accessDenied" => "containers.status.accessDenied",
        "timeout" => "containers.status.timeout",
        "unsupportedEndpoint" => "containers.status.unsupportedEndpoint",
        "unsupportedVersion" => "containers.status.unsupportedVersion",
        // An unknown word from a newer core reads as an error.
        _ => "containers.status.error",
    }
}

impl Desktop {
    /// The engine's last read, if there is one.
    fn container_read(&self) -> Option<&Value> {
        self.data.get("containers").filter(|read| read.is_object())
    }
    /// Turns the page on or off. Off, no pipe is opened and no poll is made;
    /// what was read is dropped, and a page that is shown moves to the first.
    pub(in crate::frontend) fn set_containers_page(
        &mut self,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.set(CONTAINERS_PREFERENCE, on);
        if !on {
            self.data.remove("containers");
            if self.page == "containers" {
                self.act(Action::Page(PAGES[0].0.into()), window, cx);
            }
            // A start page that named it falls back (`reachable_page`).
        }
        cx.notify();
    }
    /// The message of an empty table and the label of its button.
    pub(in crate::frontend) fn containers_empty(&self) -> (String, Option<String>) {
        let Some(read) = self.container_read() else {
            return (label("containers.loading"), None);
        };
        let status = text(&read["engine"], "status");
        if status != "ready" && values(&read["containers"]).is_empty() {
            return (label(status_key(status)), None);
        }
        if values(&read["containers"]).is_empty() {
            return (label("containers.none"), None);
        }
        (
            tr!("containers.noMatch", query = self.query.trim()),
            Some(label("shell.search.clear")),
        )
    }
    /// The summary and the note under the table. The middle of an empty table
    /// says what the engine is doing, so with no rows the footer leaves it to
    /// that one sentence.
    pub(in crate::frontend) fn containers_footer(&self) -> Option<(String, String)> {
        let Some(read) = self.container_read() else {
            return Some((String::new(), label("containers.note")));
        };
        let rows = values(&read["containers"]);
        let status = text(&read["engine"], "status");
        let running = rows
            .iter()
            .filter(|row| text(row, "state") == "running")
            .count();
        let total = read["total"].as_u64().unwrap_or(rows.len() as u64);
        let summary = if status == "ready" || !rows.is_empty() {
            tr!("containers.summary", running = running, total = total)
        } else {
            String::new()
        };
        // The most important thing the page has to say about its rows: with
        // rows of an engine that fails now, why they may be out of date.
        let note = if boolean(read, "truncated") {
            tr!("containers.truncated", shown = rows.len(), total = total)
        } else if status != "ready" && !rows.is_empty() {
            label(status_key(status))
        } else if boolean(read, "stale") {
            label("containers.stale")
        } else if boolean(read, "statsPartial") {
            label("containers.partial")
        } else {
            label("containers.note")
        };
        Some((summary, note))
    }
    /// What a container's menu offers: copying its name, its identifier and its
    /// image. Nothing here controls a container.
    pub(in crate::frontend) fn container_menu(&self, row: &Row) -> Vec<MenuItem> {
        let raw = &row.raw;
        [
            ("containers.menu.copyName", "name", "containers.copied.name"),
            ("containers.menu.copyId", "fullId", "containers.copied.id"),
            (
                "containers.menu.copyImage",
                "image",
                "containers.copied.image",
            ),
        ]
        .into_iter()
        .map(|(title, key, copied)| {
            MenuItem::new(label(title), Action::Copy(text(raw, key).into(), copied))
                .icon("CopyIcon")
                .disabled(text(raw, key).is_empty())
        })
        .collect()
    }

    /// Fetches a selected container's restart policy once.
    pub(in crate::frontend) fn container_details_track(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key.is_empty() || self.data.contains_key(&format!("containerDetail.{key}")) {
            return;
        }
        self.request("container_details", json!({"id": key}), None, window, cx);
    }

    /// The selected container's read-only details: port mappings, mounts,
    /// networks, restart policy and recent CPU and memory curves. Nothing here
    /// starts, stops or removes a container.
    pub(in crate::frontend) fn container_details_view(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let key = self.selected.get("containers").cloned().unwrap_or_default();
        let raw = self.container_read().and_then(|read| {
            values(&read["containers"])
                .iter()
                .find(|row| text(row, "fullId") == key)
                .cloned()
        });
        let close = self
            .btn_small(
                "container-details-close",
                label("details.deselect"),
                Some("DismissIcon"),
                widgets::Tone::Ghost,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.act(Action::Select(String::new()), window, cx)
            }));
        let Some(raw) = raw else {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("ContainerIcon", p.glyph).size(px(24.)))
                        .child(
                            div()
                                .flex_1()
                                .font_weight(theme::LABEL_WEIGHT)
                                .text_size(theme::font(15.))
                                .child(label("containers.details.gone")),
                        )
                        .child(close),
                )
                .child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(label("containers.details.hint")),
                );
            return self.container_details_panel(body.into_any_element(), window, cx);
        };
        let name = text(&raw, "name").to_owned();
        let image = text(&raw, "image").to_owned();
        let id = text(&raw, "id").to_owned();
        let state = text(&raw, "state").to_owned();
        let state_label = label(&format!("containers.state.{state}"));
        let state_color = match state.as_str() {
            "running" => p.good,
            "paused" | "restarting" | "created" => p.caution,
            "dead" => p.danger,
            _ => p.muted,
        };
        let details = self
            .data
            .get(&format!("containerDetail.{}", text(&raw, "fullId")));
        let restart = match details {
            None => label("containers.details.restartLoading"),
            Some(value) if value.get("error").is_some() || value.is_null() => {
                label("containers.details.restartUnavailable")
            }
            Some(value) => match text(&value, "restartPolicy") {
                "no" => label("containers.restart.no"),
                "always" => label("containers.restart.always"),
                "on-failure" => label("containers.restart.onFailure"),
                "unless-stopped" => label("containers.restart.unlessStopped"),
                "" => label("format.missing"),
                other => other.to_owned(),
            },
        };
        let history = values(&raw["history"]);
        let cpu_points: Vec<f64> = history
            .iter()
            .filter_map(|point| point["cpu"].as_f64())
            .collect();
        let cpu_max = cpu_points
            .iter()
            .fold(0.0_f64, |max, value| max.max(*value))
            .max(1.0);
        let cpu_normalized: Vec<f64> = cpu_points.iter().map(|value| value / cpu_max).collect();
        let mem_points: Vec<f64> = history
            .iter()
            .filter_map(|point| point["mem"].as_f64())
            .collect();
        let mem_max = mem_points
            .iter()
            .fold(0.0_f64, |max, value| max.max(*value))
            .max(1.0);
        let mem_normalized: Vec<f64> = mem_points.iter().map(|value| value / mem_max).collect();
        let cpu_now = raw["cpu"]
            .as_f64()
            .map(|value| format!("{value:.1}%"))
            .unwrap_or_else(|| label("format.missing"));
        let mem_now = match (raw["memUsage"].as_f64(), raw["memLimit"].as_f64()) {
            (Some(usage), Some(limit)) if limit > 0. => format!(
                "{} / {}",
                theme::bytes(usage, false),
                theme::bytes(limit, false)
            ),
            (Some(usage), _) => theme::bytes(usage, false),
            _ => label("format.missing"),
        };
        let fact = |name: String, value: AnyElement| {
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(96.))
                        .flex_shrink_0()
                        .text_color(p.muted)
                        .child(name),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let facts = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(fact(
                label("containers.details.state"),
                div()
                    .text_color(state_color)
                    .child(state_label)
                    .into_any_element(),
            ))
            .child(fact(
                label("containers.details.restartPolicy"),
                div().child(restart).into_any_element(),
            ))
            .child(fact(
                label("containers.details.image"),
                div().child(image.clone()).into_any_element(),
            ))
            .child(fact(
                label("containers.details.id"),
                div()
                    .font_family(theme::mono_font(cx))
                    .child(id.clone())
                    .into_any_element(),
            ));
        let section = |title: String, rows: Vec<String>, empty: &'static str| {
            let mut block = div().flex().flex_col().gap(px(4.)).child(
                div()
                    .font_weight(theme::LABEL_WEIGHT)
                    .text_color(p.muted)
                    .child(title),
            );
            if rows.is_empty() {
                return block
                    .child(div().text_color(p.faint).child(label(empty)))
                    .into_any_element();
            }
            for row in rows {
                block = block.child(
                    div()
                        .font_family(theme::mono_font(cx))
                        .text_size(theme::font(12.))
                        .whitespace_normal()
                        .child(row),
                );
            }
            block.into_any_element()
        };
        let port_rows: Vec<String> = values(&raw["ports"])
            .iter()
            .map(|port| {
                let private = port["privatePort"].as_u64().unwrap_or(0);
                let kind = text(&port, "kind");
                let kind = if kind.is_empty() { "tcp" } else { kind };
                match port["publicPort"].as_u64() {
                    Some(public) => {
                        let ip = text(&port, "ip");
                        if ip.is_empty() {
                            format!("{public} → {private}/{kind}")
                        } else {
                            format!("{ip}:{public} → {private}/{kind}")
                        }
                    }
                    None => format!("{private}/{kind}"),
                }
            })
            .collect();
        let mount_rows: Vec<String> = values(&raw["mounts"])
            .iter()
            .map(|mount| {
                let kind = match text(mount, "kind") {
                    "bind" => label("containers.details.mount.bind"),
                    "volume" => label("containers.details.mount.volume"),
                    "tmpfs" => label("containers.details.mount.tmpfs"),
                    _ => label("containers.details.mount.other"),
                };
                let source = text(mount, "source");
                let destination = text(mount, "destination");
                let mode = if boolean(mount, "readOnly") {
                    label("containers.details.readOnly")
                } else {
                    label("containers.details.readWrite")
                };
                if source.is_empty() {
                    format!("{kind}: {destination} ({mode})")
                } else {
                    format!("{kind}: {source} → {destination} ({mode})")
                }
            })
            .collect();
        let network_rows: Vec<String> = values(&raw["networks"])
            .iter()
            .map(|network| {
                let mut parts = vec![text(network, "name").to_owned()];
                let ip = text(network, "ipAddress");
                if !ip.is_empty() {
                    parts.push(ip.to_owned());
                }
                let gateway = text(network, "gateway");
                if !gateway.is_empty() {
                    parts.push(tr!("containers.details.gateway", gateway = gateway));
                }
                parts.join(" · ")
            })
            .collect();
        let curve = |id: &'static str, points: Vec<f64>, color: Hsla| {
            self.container_curve(id, points, color)
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .child(icon("ContainerIcon", p.glyph).size(px(26.)).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .font_weight(theme::LABEL_WEIGHT)
                                    .text_size(theme::font(16.))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(format!("{image} · {id}")),
                            ),
                    )
                    .child(close),
            )
            .child(facts)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(label("containers.details.cpu"))
                                    .child(div().text_color(p.ink).child(cpu_now)),
                            )
                            .child(curve("container-cpu-curve", cpu_normalized, p.cpu)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_size(theme::font(12.))
                                    .text_color(p.muted)
                                    .child(label("containers.details.memory"))
                                    .child(div().text_color(p.ink).child(mem_now)),
                            )
                            .child(curve("container-mem-curve", mem_normalized, p.memory)),
                    ),
            )
            .child(section(
                label("containers.details.ports"),
                port_rows,
                "containers.details.noPorts",
            ))
            .child(section(
                label("containers.details.mounts"),
                mount_rows,
                "containers.details.noMounts",
            ))
            .child(section(
                label("containers.details.networks"),
                network_rows,
                "containers.details.noNetworks",
            ));
        self.container_details_panel(body.into_any_element(), window, cx)
    }

    fn container_curve(&self, id: &'static str, values: Vec<f64>, color: Hsla) -> AnyElement {
        let p = self.palette;
        let area = color.opacity(0.16);
        let line = color;
        let curve = values;
        div()
            .id(id)
            .w_full()
            .h(px(40.))
            .rounded(px(4.))
            .bg(p.chart_surface)
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        if curve.len() < 2 {
                            return;
                        }
                        let height = f32::from(bounds.size.height);
                        let width = f32::from(bounds.size.width);
                        let at = |index: usize, value: f64| {
                            point(
                                bounds.origin.x
                                    + px(width * index as f32 / (curve.len() - 1) as f32),
                                bounds.origin.y
                                    + px(height - 1. - (height - 4.) * value.clamp(0., 1.) as f32),
                            )
                        };
                        let mut fill = PathBuilder::fill();
                        fill.move_to(point(bounds.origin.x, bounds.bottom()));
                        for (index, value) in curve.iter().enumerate() {
                            fill.line_to(at(index, *value));
                        }
                        fill.line_to(point(bounds.right(), bounds.bottom()));
                        fill.close();
                        if let Ok(path) = fill.build() {
                            window.paint_path(path, area);
                        }
                        let mut stroke = PathBuilder::stroke(px(1.5));
                        for (index, value) in curve.iter().enumerate() {
                            if index == 0 {
                                stroke.move_to(at(index, *value));
                            } else {
                                stroke.line_to(at(index, *value));
                            }
                        }
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, line);
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    fn container_details_panel(
        &self,
        body: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let scroll = window
            .use_keyed_state("container-details-scroll", cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        div()
            .id("container-details")
            .hover_fills_in_place()
            .relative()
            .w(px(self.details_display_width(window)))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(p.stroke)
            .line_height(relative(1.4))
            .aria_label(label("shell.details.label"))
            .child(
                div()
                    .id("container-details-scroll")
                    .track_scroll(&scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pt(px(14.))
                    .pb(px(16.))
                    .pl(px(16.))
                    .pr(px(16. + scrollbar::SIZE))
                    .text_size(theme::font(12.))
                    .text_color(p.ink)
                    .child(body)
                    .child(scrollbar::scrollbar(
                        "container-details-scrollbar",
                        &scroll,
                        p.dark,
                    )),
            )
            .child(self.details_splitter(window, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::status_key;
    use goodgood_core::docker::Status;

    #[test]
    fn every_engine_status_has_its_sentence() {
        // The statuses the core serializes, as the page reads them.
        for status in [
            Status::Ready,
            Status::NotFound,
            Status::AccessDenied,
            Status::Timeout,
            Status::UnsupportedEndpoint,
            Status::UnsupportedVersion,
            Status::Error,
        ] {
            let word = serde_json::to_value(status).unwrap();
            let word = word.as_str().unwrap();
            assert_eq!(status_key(word), format!("containers.status.{word}"));
        }
        assert_eq!(status_key("somethingNew"), "containers.status.error");
    }
}
