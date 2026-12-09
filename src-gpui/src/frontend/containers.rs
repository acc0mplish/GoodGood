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
