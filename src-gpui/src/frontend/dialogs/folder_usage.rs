//! The volume folder-usage dialog: on-demand scan progress, cancellation, and
//! a cached folder browser. It never deletes or moves anything.
use super::*;

fn error_key(code: &str) -> &'static str {
    match code {
        "invalidVolume" | "invalidDrive" => "performance.disk.folderUsage.error.invalidVolume",
        "rootUnavailable" => "performance.disk.folderUsage.error.rootUnavailable",
        "staleScan" | "scanNotReady" | "missingFolder" | "listingFailed" => {
            "performance.disk.folderUsage.error.listing"
        }
        _ => "performance.disk.folderUsage.error.scan",
    }
}

impl Desktop {
    /// Starts a fresh scan for the dialog that was just presented.
    pub(in crate::frontend) fn folder_usage_prepare(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self
            .modal
            .as_mut()
            .filter(|modal| modal.kind == "folderUsage")
        else {
            return;
        };
        let id = modal.id;
        let letter = text(&modal.args, "letter").to_ascii_uppercase();
        modal.args["token"] = json!(id);
        modal.args["letter"] = json!(letter);
        modal.args["state"] = json!("scanning");
        modal.args["cancelling"] = json!(false);
        modal.args["progress"] = json!({
            "bytes": 0,
            "files": 0,
            "dirs": 0,
            "denied": 0,
            "reparse": 0,
        });
        modal.args["summary"] = Value::Null;
        modal.args["listing"] = Value::Null;
        modal.args["path"] = json!([{"id": 0, "name": format!("{letter}\\")}]);
        modal.args["loading"] = json!(false);
        modal.args["requestingNode"] = Value::Null;
        modal.args["errorCode"] = Value::Null;
        modal.args["errorDetail"] = Value::Null;
        let letter = letter.clone();
        crate::commands::begin_folder_usage(self.host.state::<crate::AppState>(), id);
        window.refresh();
        cx.notify();
        self.request(
            "start_folder_usage",
            json!({"letter": letter, "token": id}),
            None,
            window,
            cx,
        );
    }

    /// A scan progress event from the worker thread.
    pub(in crate::frontend) fn folder_usage_progress(
        &mut self,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if let Some(modal) = self.modal.as_mut().filter(|modal| {
            modal.kind == "folderUsage"
                && modal.args["token"] == value["token"]
                && text(&modal.args, "state") == "scanning"
        }) {
            modal.args["progress"] = json!({
                "bytes": value["bytes"],
                "files": value["files"],
                "dirs": value["dirs"],
                "denied": value["denied"],
                "reparse": value["reparse"],
            });
            changed = true;
        }
        if changed {
            window.refresh();
            cx.notify();
        }
    }

    /// The scan finished, failed, or was cancelled.
    pub(in crate::frontend) fn folder_usage_done(
        &mut self,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut load_root = None;
        if let Some(modal) = self
            .modal
            .as_mut()
            .filter(|modal| modal.kind == "folderUsage" && modal.args["token"] == value["token"])
        {
            modal.args["cancelling"] = json!(false);
            if boolean(value, "cancelled") {
                modal.args["state"] = json!("cancelled");
            } else if let Some(error) = value["error"].as_str() {
                modal.args["state"] = json!("error");
                modal.args["errorCode"] = json!(error);
            } else {
                modal.args["state"] = json!("done");
                modal.args["summary"] = value["summary"].clone();
                modal.args["listing"] = Value::Null;
                modal.args["loading"] = json!(true);
                modal.args["requestingNode"] = json!(0);
                modal.args["errorCode"] = Value::Null;
                let letter = text(&modal.args, "letter").to_owned();
                modal.args["path"] = json!([{"id": 0, "name": format!("{letter}\\")}]);
                load_root = Some((modal.id, modal.args["path"].clone()));
            }
        }
        if let Some((token, path)) = load_root {
            self.request(
                "folder_usage_children",
                json!({"token": token, "node": 0, "path": path}),
                None,
                window,
                cx,
            );
        }
        window.refresh();
        cx.notify();
    }

    /// The start command itself was refused (normally a bad letter).
    pub(in crate::frontend) fn folder_usage_start_failed(
        &mut self,
        args: &Value,
        error: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(modal) = self.modal.as_mut().filter(|modal| {
            modal.kind == "folderUsage"
                && modal.args["token"] == args["token"]
                && text(&modal.args, "state") == "scanning"
        }) {
            modal.args["state"] = json!("error");
            modal.args["errorCode"] = json!("scanFailed");
            modal.args["errorDetail"] = error.clone();
            window.refresh();
            cx.notify();
        }
    }

    /// A directory listing answered from the finished tree.
    pub(in crate::frontend) fn folder_usage_listing_arrived(
        &mut self,
        args: &Value,
        result: Result<Value, Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self.modal.as_mut().filter(|modal| {
            modal.kind == "folderUsage"
                && modal.args["token"] == args["token"]
                && modal.args["requestingNode"] == args["node"]
        }) else {
            return;
        };
        modal.args["loading"] = json!(false);
        modal.args["requestingNode"] = Value::Null;
        match result {
            Ok(listing) => {
                modal.args["listing"] = listing;
                modal.args["path"] = args["path"].clone();
                modal.args["errorCode"] = Value::Null;
            }
            Err(error) => {
                modal.args["errorCode"] = json!(error.as_str().unwrap_or("listingFailed"));
            }
        }
        window.refresh();
        cx.notify();
    }

    /// Moves into one child folder.
    pub(in crate::frontend) fn folder_usage_enter(
        &mut self,
        node: u64,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self
            .modal
            .as_mut()
            .filter(|modal| modal.kind == "folderUsage" && text(&modal.args, "state") == "done")
        else {
            return;
        };
        let mut path = values(&modal.args["path"]).to_vec();
        path.push(json!({"id": node, "name": name}));
        let path = Value::Array(path);
        modal.args["path"] = path.clone();
        modal.args["listing"] = Value::Null;
        modal.args["loading"] = json!(true);
        modal.args["requestingNode"] = json!(node);
        modal.args["errorCode"] = Value::Null;
        let token = modal.id;
        window.refresh();
        cx.notify();
        self.request(
            "folder_usage_children",
            json!({"token": token, "node": node, "path": path}),
            None,
            window,
            cx,
        );
    }

    /// Moves to an ancestor shown in the breadcrumb.
    pub(in crate::frontend) fn folder_usage_jump(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self
            .modal
            .as_mut()
            .filter(|modal| modal.kind == "folderUsage" && text(&modal.args, "state") == "done")
        else {
            return;
        };
        let path = values(&modal.args["path"]).to_vec();
        if index + 1 >= path.len() {
            return;
        }
        let path = Value::Array(path[..=index].to_vec());
        let Some(node) = path[index]["id"].as_u64() else {
            return;
        };
        modal.args["path"] = path.clone();
        modal.args["listing"] = Value::Null;
        modal.args["loading"] = json!(true);
        modal.args["requestingNode"] = json!(node);
        modal.args["errorCode"] = Value::Null;
        let token = modal.id;
        window.refresh();
        cx.notify();
        self.request(
            "folder_usage_children",
            json!({"token": token, "node": node, "path": path}),
            None,
            window,
            cx,
        );
    }

    /// Stops a running scan; its partial tree is discarded.
    pub(in crate::frontend) fn folder_usage_cancel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let token = self
            .modal
            .as_mut()
            .filter(|modal| {
                modal.kind == "folderUsage"
                    && text(&modal.args, "state") == "scanning"
                    && !boolean(&modal.args, "cancelling")
            })
            .map(|modal| {
                modal.args["cancelling"] = json!(true);
                modal.id
            });
        if let Some(token) = token {
            crate::commands::cancel_folder_usage(self.host.state::<crate::AppState>(), token);
        }
        window.refresh();
        cx.notify();
    }

    /// Drops the scan and its cached tree after the dialog leaves.
    pub(in crate::frontend) fn folder_usage_closed(&mut self, token: u64) {
        crate::commands::close_folder_usage(self.host.state::<crate::AppState>(), token);
    }

    fn folder_usage_error_text(&self, modal: &Modal) -> String {
        if let Some(detail) = modal.args["errorDetail"].as_str()
            && !detail.is_empty()
        {
            return detail.to_owned();
        }
        label(error_key(text(&modal.args, "errorCode")))
    }

    pub(in crate::frontend) fn folder_usage_dialog(
        &self,
        dialog: Dialog,
        modal: &Modal,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Dialog {
        let p = self.palette;
        let id = modal.id;
        let state = text(&modal.args, "state").to_owned();
        let cancelling = boolean(&modal.args, "cancelling");
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(20.))
            .px(px(22.))
            .pb(px(16.))
            .child(self.dialog_title(modal.title.clone(), cx));

        match state.as_str() {
            "scanning" => {
                let progress = &modal.args["progress"];
                let files = number(progress, "files").max(0.) as u64;
                let dirs = number(progress, "dirs").max(0.) as u64;
                let bytes = number(progress, "bytes").max(0.) as u64;
                content = content
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .line_height(relative(1.5))
                            .text_color(p.muted)
                            .child(label("performance.disk.folderUsage.scanning")),
                    )
                    .child(self.progress_bar(None, cx))
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(tr!(
                                "performance.disk.folderUsage.progress",
                                dirs = dirs,
                                files = files,
                                size = theme::bytes(bytes as f64, false)
                            )),
                    );
                if cancelling {
                    content = content.child(
                        div()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(label("performance.disk.folderUsage.cancelling")),
                    );
                } else {
                    content = content.child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(p.muted)
                            .child(label("performance.disk.folderUsage.scanHint")),
                    );
                }
            }
            "cancelled" => {
                content = content.child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child(label("performance.disk.folderUsage.cancelled")),
                );
            }
            "error" => {
                content = content.child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.danger)
                        .child(self.folder_usage_error_text(modal)),
                );
            }
            "done" => {
                let summary = &modal.args["summary"];
                let bytes = number(summary, "bytes").max(0.) as u64;
                let files = number(summary, "files").max(0.) as u64;
                let dirs = number(summary, "dirs").max(0.) as u64;
                let denied = number(summary, "denied").max(0.) as u64;
                let reparse = number(summary, "reparse").max(0.) as u64;
                content = content
                    .child(
                        div()
                            .text_size(theme::font(12.))
                            .font_weight(theme::LABEL_WEIGHT)
                            .child(tr!(
                                "performance.disk.folderUsage.summary",
                                size = theme::bytes(bytes as f64, false),
                                dirs = dirs,
                                files = files
                            )),
                    )
                    .child(
                        div()
                            .text_size(theme::font(11.))
                            .text_color(p.muted)
                            .child(label("performance.disk.folderUsage.logicalNote")),
                    );
                if denied > 0 || reparse > 0 {
                    let mut notes = div().flex().flex_wrap().gap(px(10.));
                    if denied > 0 {
                        notes = notes.child(
                            div()
                                .text_size(theme::font(11.))
                                .text_color(p.caution)
                                .child(tr!(
                                    "performance.disk.folderUsage.deniedCount",
                                    count = denied
                                )),
                        );
                    }
                    if reparse > 0 {
                        notes = notes.child(
                            div()
                                .text_size(theme::font(11.))
                                .text_color(p.muted)
                                .child(tr!(
                                    "performance.disk.folderUsage.reparseCount",
                                    count = reparse
                                )),
                        );
                    }
                    content = content.child(notes);
                }
                content = content.child(self.folder_usage_browser(modal, cx));
            }
            _ => {}
        }

        let footer = if state == "scanning" {
            self.dialog_footer().child(
                self.btn(
                    format!("modal-{id}-folder-usage-cancel"),
                    label("common.cancel"),
                    None,
                    Tone::Plain,
                )
                .min_w(px(96.))
                .track_focus(&self.primary_focus(id, cx))
                .inert(cancelling)
                .on_click(cx.listener(|this, _, window, cx| this.folder_usage_cancel(window, cx))),
            )
        } else {
            self.dialog_footer().child(
                self.btn(
                    format!("modal-{id}-folder-usage-close"),
                    label("common.close"),
                    None,
                    Tone::Plain,
                )
                .min_w(px(96.))
                .track_focus(&self.primary_focus(id, cx))
                .on_click(cx.listener(|this, _, window, cx| this.close_overlay(window, cx))),
            )
        };
        dialog
            .child(self.dialog_body(id).child(content))
            .footer(self.measure(id, 1).child(footer))
    }

    fn folder_usage_browser(&self, modal: &Modal, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let id = modal.id;
        let path = values(&modal.args["path"]).to_vec();
        let mut crumbs = div().flex().items_center().flex_wrap().gap(px(2.));
        for (index, crumb) in path.iter().enumerate() {
            let last = index + 1 == path.len();
            let name = text(crumb, "name").to_owned();
            if last {
                crumbs = crumbs.child(
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(theme::font(12.))
                        .font_weight(theme::LABEL_WEIGHT)
                        .child(name),
                );
            } else {
                crumbs = crumbs.child(
                    self.btn_small(
                        format!("folder-usage-crumb-{id}-{index}"),
                        name,
                        None,
                        Tone::Plain,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.folder_usage_jump(index, window, cx);
                    })),
                );
                crumbs = crumbs.child(
                    div()
                        .text_size(theme::font(12.))
                        .text_color(p.muted)
                        .child("/"),
                );
            }
        }
        let mut column = div().flex().flex_col().gap(px(8.)).child(crumbs);
        if let Some(error) = modal.args["errorCode"].as_str()
            && !error.is_empty()
            && modal.args["listing"].is_null()
        {
            column = column.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.danger)
                    .child(self.folder_usage_error_text(modal)),
            );
        }
        if boolean(&modal.args, "loading") {
            column = column.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("performance.disk.folderUsage.loading")),
            );
            return column.into_any_element();
        }
        let listing = &modal.args["listing"];
        if listing.is_null() {
            return column.into_any_element();
        }
        let denied = boolean(listing, "denied");
        let reparse = boolean(listing, "reparse");
        let dirs = values(&listing["dirs"]);
        let files = values(&listing["files"]);
        let omitted_dirs = number(listing, "omittedDirs").max(0.) as u64;
        let omitted_files = number(listing, "omittedFiles").max(0.) as u64;
        if denied {
            column = column.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.caution)
                    .child(label("performance.disk.folderUsage.emptyDenied")),
            );
        } else if reparse {
            column = column.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("performance.disk.folderUsage.emptyReparse")),
            );
        } else if dirs.is_empty() && files.is_empty() {
            column = column.child(
                div()
                    .text_size(theme::font(12.))
                    .text_color(p.muted)
                    .child(label("performance.disk.folderUsage.empty")),
            );
        } else {
            let mut rows = div()
                .id(("folder-usage-list", id))
                .flex()
                .flex_col()
                .max_h(px(360.))
                .overflow_y_scroll()
                .rounded(px(6.))
                .border_1()
                .border_color(p.stroke);
            let size_width = px(110.);
            for (index, entry) in dirs.iter().enumerate() {
                let node = entry["id"].as_u64().unwrap_or(0);
                let name = text(entry, "name").to_owned();
                let row_name = name.clone();
                let size = number(entry, "size").max(0.) as u64;
                let entry_denied = boolean(entry, "denied");
                let entry_reparse = boolean(entry, "reparse");
                let row = div()
                    .id(SharedString::from(format!("folder-usage-dir-{id}-{index}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.folder_usage_enter(node, row_name.clone(), window, cx);
                    }))
                    .child(icon("FolderIcon", p.accent).size(px(14.)).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::font(12.))
                            .child(name),
                    )
                    .when(entry_denied, |row| {
                        row.child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(p.caution.opacity(0.14))
                                .text_color(p.caution)
                                .text_size(theme::font(10.))
                                .child(label("performance.disk.folderUsage.deniedBadge")),
                        )
                    })
                    .when(entry_reparse, |row| {
                        row.child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(p.stroke_strong)
                                .text_color(p.muted)
                                .text_size(theme::font(10.))
                                .child(label("performance.disk.folderUsage.reparseBadge")),
                        )
                    })
                    .child(
                        div()
                            .w(size_width)
                            .flex_shrink_0()
                            .text_right()
                            .text_size(theme::font(12.))
                            .text_color(p.muted)
                            .child(theme::bytes(size as f64, false)),
                    );
                rows = rows.child(row);
            }
            for (index, entry) in files.iter().enumerate() {
                let name = text(entry, "name").to_owned();
                let size = number(entry, "size").max(0.) as u64;
                rows = rows.child(
                    div()
                        .id(SharedString::from(format!(
                            "folder-usage-file-{id}-{index}"
                        )))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(6.))
                        .child(icon("DocumentIcon", p.muted).size(px(14.)).flex_shrink_0())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(theme::font(12.))
                                .child(name),
                        )
                        .child(
                            div()
                                .w(size_width)
                                .flex_shrink_0()
                                .text_right()
                                .text_size(theme::font(12.))
                                .text_color(p.muted)
                                .child(theme::bytes(size as f64, false)),
                        ),
                );
            }
            column = column.child(rows);
        }
        if omitted_dirs > 0 || omitted_files > 0 {
            let mut more = div().flex().flex_wrap().gap(px(10.));
            if omitted_dirs > 0 {
                more = more.child(div().text_size(theme::font(11.)).text_color(p.muted).child(
                    tr!(
                        "performance.disk.folderUsage.omittedDirs",
                        count = omitted_dirs
                    ),
                ));
            }
            if omitted_files > 0 {
                more = more.child(div().text_size(theme::font(11.)).text_color(p.muted).child(
                    tr!(
                        "performance.disk.folderUsage.omittedFiles",
                        count = omitted_files
                    ),
                ));
            }
            column = column.child(more);
        }
        column.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::error_key;
    use goodgood_core::disk_usage::{FileEntry, FolderEntry, FolderListing};

    #[test]
    fn folder_usage_error_codes_are_mapped() {
        assert_eq!(
            error_key("invalidVolume"),
            "performance.disk.folderUsage.error.invalidVolume"
        );
        assert_eq!(
            error_key("rootUnavailable"),
            "performance.disk.folderUsage.error.rootUnavailable"
        );
        assert_eq!(
            error_key("staleScan"),
            "performance.disk.folderUsage.error.listing"
        );
        assert_eq!(
            error_key("unknown"),
            "performance.disk.folderUsage.error.scan"
        );
    }

    #[test]
    fn folder_listing_serializes_denied_zero_byte_and_omitted_counts() {
        let listing = FolderListing {
            id: 0,
            name: "C:\\".into(),
            size: 10,
            denied: false,
            reparse: false,
            dirs: vec![FolderEntry {
                id: 1,
                name: "locked".into(),
                size: 0,
                denied: true,
                reparse: false,
            }],
            files: vec![FileEntry {
                name: "empty.txt".into(),
                size: 0,
            }],
            omitted_dirs: 2,
            omitted_files: 3,
            file_count: 4,
        };
        let value = serde_json::to_value(&listing).unwrap();
        assert_eq!(value["dirs"][0]["denied"], true);
        assert_eq!(value["files"][0]["size"], 0);
        assert_eq!(value["omittedDirs"], 2);
        assert_eq!(value["omittedFiles"], 3);
    }
}
