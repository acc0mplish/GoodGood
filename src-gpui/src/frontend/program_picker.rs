//! The program list of the rule box (settings, Rules): the installed programs
//! (`goodgood_core::installed_apps`) and the running ones, as a searchable
//! list under the box. Choosing one puts its executable file name in the
//! box; the box itself still takes any name typed.
//!
//! The list opens from its button, the Down key and typing, and filters by the
//! box's text. Up and Down move through it, Enter takes the highlighted entry
//! (Enter with none highlighted adds the rule, as before) and Escape closes it.
//! The installed programs are read once in the background and kept for a few
//! minutes; nothing read here is saved or logged, and only the file name the
//! user chooses reaches the settings.
use super::widgets::{ButtonExt, Field, Tone};
use super::*;
use goodgood_core::installed_apps::{self, AppCandidate};
use gpui_kit::component::input::{Escape, MoveDown, MoveUp};

/// The most entries shown at once; a longer match list asks for a longer query.
const RESULTS: usize = 50;
/// How long the read installed programs are kept before the next opening reads again.
const KEEP: Duration = Duration::from_secs(300);
const ROW: f32 = 44.;
const WIDTH: f32 = 400.;
const GAP: f32 = 4.;
const MARGIN: f32 = 8.;
/// The anchors the list's mouse handling treats as its own: a press on them
/// is not a press outside the list.
const OWN: [&str; 4] = [INPUT, LIST_BUTTON, FILE_BUTTON, FOLDER_BUTTON];
const INPUT: &str = "rule-program-input";
const LIST_BUTTON: &str = "rule-program-list";
const FILE_BUTTON: &str = "rule-program-file";
const FOLDER_BUTTON: &str = "rule-program-folder";

/// The programs of a folder the user chose, shown in place of the installed ones.
struct FolderList {
    name: String,
    truncated: bool,
}

#[derive(Default)]
pub(in crate::frontend) struct ProgramPicker {
    open: bool,
    opened: Option<Instant>,
    loading: bool,
    loaded_at: Option<Instant>,
    /// The last read found nothing at all.
    failed: bool,
    installed: Vec<AppCandidate>,
    folder: Option<FolderList>,
    folder_apps: Vec<AppCandidate>,
    /// What the list searches: the installed and running programs, or the
    /// folder's.
    items: Vec<AppCandidate>,
    /// The running programs by lowercase file name, with the icon id of one.
    running: HashMap<String, Option<u32>>,
    /// Positions in `items` of what the box's text selects, best first.
    results: Vec<usize>,
    more: bool,
    /// The entry the arrow keys are on, as a position in `results`.
    active: Option<usize>,
    /// The text the box got from a choice: not a query for the list.
    picked: Option<String>,
    scroll: ScrollHandle,
}

impl Desktop {
    fn program_input(&self) -> Option<Entity<InputState>> {
        self.ui.inputs.get("ruleDraft").cloned()
    }

    /// The text the list filters by.
    fn program_query(&self, cx: &App) -> String {
        let Some(input) = self.program_input() else {
            return String::new();
        };
        let value = input.read(cx).value();
        let value = value.trim();
        if self.ui.program_picker.picked.as_deref() == Some(value) {
            String::new()
        } else {
            value.to_owned()
        }
    }

    /// The controls of the rule box that belong to the program list: the box
    /// itself and the buttons that open the list and browse. Not the add button.
    pub(in crate::frontend) fn program_controls(
        &mut self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = self.ui.program_picker.open;
        let busy = self.ui.busy.contains("browseProgram");
        let anchors = self.ui.anchors.clone();
        let field = self.text_field(
            input,
            widgets::input(input),
            Field::Boxed,
            label("settings.rules.placeholder").into(),
            true,
            window,
            cx,
        );
        let boxed = div()
            .id("rule-program-box")
            .relative()
            .w(px(220.))
            .child(field)
            .child(anchor(INPUT, &anchors))
            // The keys the list takes while it is open, before the box moves
            // its caret or leaves with them.
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.ui.program_picker.open {
                    this.step_program(1, window, cx);
                } else {
                    this.open_program_picker(window, cx);
                    this.step_program(1, window, cx);
                }
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.ui.program_picker.open {
                    this.step_program(-1, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.ui.program_picker.open {
                    this.close_program_picker();
                    window.refresh();
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "tab" && this.ui.program_picker.open {
                    this.close_program_picker();
                    window.refresh();
                    cx.notify();
                }
            }))
            .into_any_element();
        let list_name = label("settings.rules.picker.list");
        let list = self
            .btn(
                LIST_BUTTON,
                list_name.clone(),
                Some("AppsIcon"),
                Tone::Plain,
            )
            .aria_expanded(open)
            .child(anchor(LIST_BUTTON, &anchors))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.ui.program_picker.open {
                    this.close_program_picker();
                    window.refresh();
                    cx.notify();
                } else {
                    // The list button shows the programs, whatever the box says.
                    if let Some(input) = this.program_input() {
                        let value = input.read(cx).value().trim().to_owned();
                        this.ui.program_picker.picked = Some(value);
                    }
                    this.open_program_picker(window, cx);
                }
            }))
            .into_any_element();
        let file = self
            .btn(
                FILE_BUTTON,
                label("settings.rules.picker.browseFile"),
                Some("DocumentIcon"),
                Tone::Plain,
            )
            .child(anchor(FILE_BUTTON, &anchors))
            .inert(busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.browse_program(false, window, cx);
            }))
            .into_any_element();
        let folder = self
            .btn(
                FOLDER_BUTTON,
                label("settings.rules.picker.browseFolder"),
                Some("FolderIcon"),
                Tone::Plain,
            )
            .child(anchor(FOLDER_BUTTON, &anchors))
            .inert(busy)
            .on_click(cx.listener(|this, _, window, cx| {
                this.browse_program(true, window, cx);
            }))
            .into_any_element();
        vec![boxed, list, file, folder]
    }

    // ---- State ----------------------------------------------------------------

    pub(in crate::frontend) fn close_program_picker(&mut self) {
        let picker = &mut self.ui.program_picker;
        picker.open = false;
        picker.active = None;
        // A folder's programs belong to the choosing that folder: the next
        // opening shows the installed ones again.
        picker.folder = None;
        picker.folder_apps.clear();
    }

    /// Opens the list over the box, reading the installed programs first if
    /// they are not at hand.
    pub(in crate::frontend) fn open_program_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_installed_apps(window, cx);
        self.rebuild_program_items();
        let picker = &mut self.ui.program_picker;
        if !picker.open {
            picker.open = true;
            picker.opened = Some(Instant::now());
            picker.active = None;
        }
        self.refresh_program_results(cx);
        window.refresh();
        cx.notify();
    }

    fn ensure_installed_apps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.ui.program_picker;
        if picker.loading {
            return;
        }
        if self.options.fixture.is_some() {
            // Recorded sessions show their own processes, never this machine's.
            picker.loaded_at = Some(Instant::now());
            return;
        }
        if picker.loaded_at.is_some_and(|at| at.elapsed() < KEEP) {
            return;
        }
        picker.loading = true;
        self.request("list_installed_apps", json!({}), None, window, cx);
    }

    /// The reply of `list_installed_apps`.
    pub(in crate::frontend) fn installed_apps_read(
        &mut self,
        value: &Value,
        cx: &mut Context<Self>,
    ) {
        let apps = serde_json::from_value::<Vec<AppCandidate>>(value["apps"].clone());
        let picker = &mut self.ui.program_picker;
        picker.loading = false;
        picker.loaded_at = Some(Instant::now());
        picker.failed = boolean(value, "failed") || apps.is_err();
        picker.installed = apps.unwrap_or_default();
        self.rebuild_program_items();
        self.refresh_program_results(cx);
    }

    /// `list_installed_apps` failed: the list shows the running programs and says so.
    pub(in crate::frontend) fn installed_apps_failed(&mut self, cx: &mut Context<Self>) {
        let picker = &mut self.ui.program_picker;
        picker.loading = false;
        picker.failed = true;
        picker.installed.clear();
        self.rebuild_program_items();
        self.refresh_program_results(cx);
    }

    /// What the list searches, from what was read and what runs now.
    fn rebuild_program_items(&mut self) {
        let mut running = HashMap::new();
        let mut candidates = Vec::new();
        for process in values(&self.snapshot["processes"]) {
            let path = process["path"].as_str();
            let description = process["description"].as_str();
            let Some(candidate) =
                installed_apps::running_candidate(text(process, "name"), path, description)
            else {
                continue;
            };
            let icon = process["icon"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok());
            let seen = running.entry(candidate.exe.to_lowercase()).or_insert(icon);
            if seen.is_none() {
                *seen = icon;
            }
            candidates.push(candidate);
        }
        let picker = &mut self.ui.program_picker;
        picker.items = if picker.folder.is_some() {
            picker.folder_apps.clone()
        } else {
            installed_apps::merge(picker.installed.iter().cloned().chain(candidates))
        };
        picker.running = running;
    }

    fn refresh_program_results(&mut self, cx: &App) {
        let query = self.program_query(cx);
        let picker = &mut self.ui.program_picker;
        let mut hits = installed_apps::search(&picker.items, &query, RESULTS + 1);
        picker.more = hits.len() > RESULTS;
        hits.truncate(RESULTS);
        picker.results = hits;
        picker.active = picker.active.filter(|at| *at < picker.results.len());
    }

    /// The box's text changed: typing opens the list and narrows it.
    pub(in crate::frontend) fn rule_draft_changed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.program_input() else {
            return;
        };
        let value = input.read(cx).value().trim().to_owned();
        if self.ui.program_picker.picked.as_deref() == Some(value.as_str()) {
            // The box was filled from the list or a browse: not typing.
            return;
        }
        self.ui.program_picker.picked = None;
        self.ui.program_picker.active = None;
        if value.is_empty() && !self.ui.program_picker.open {
            return;
        }
        self.open_program_picker(window, cx);
    }

    fn step_program(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.ui.program_picker;
        let last = picker.results.len().saturating_sub(1) as isize;
        if picker.results.is_empty() {
            return;
        }
        let next = match picker.active {
            None if delta > 0 => 0,
            None => last,
            Some(at) => (at as isize + delta).clamp(0, last),
        };
        picker.active = Some(next as usize);
        picker.scroll.scroll_to_item(next as usize);
        window.refresh();
        cx.notify();
    }

    /// Enter in the box while an entry is highlighted takes it. False when
    /// nothing is, and Enter means adding the rule.
    pub(in crate::frontend) fn pick_active_program(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let picker = &self.ui.program_picker;
        let Some(position) = picker.active.filter(|_| picker.open) else {
            return false;
        };
        self.pick_program(position, window, cx);
        true
    }

    /// Puts the entry's file name in the box and closes the list.
    fn pick_program(&mut self, position: usize, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &self.ui.program_picker;
        let Some(exe) = picker
            .results
            .get(position)
            .and_then(|index| picker.items.get(*index))
            .map(|app| app.exe.clone())
        else {
            return;
        };
        self.fill_rule_box(&exe, window, cx);
    }

    fn fill_rule_box(&mut self, exe: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_program_picker();
        self.ui.errors.remove("ruleDraft");
        if let Some(input) = self.program_input() {
            self.ui.program_picker.picked = Some(exe.to_owned());
            input.update(cx, |state, cx| {
                state.set_value(exe.to_owned(), window, cx);
                state.focus(window, cx);
            });
        }
        window.refresh();
        cx.notify();
    }

    // ---- Browsing -------------------------------------------------------------

    /// A file or a folder chosen in the system's own dialog, which the user
    /// opens by pressing the button.
    fn browse_program(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.options.fixture.is_some() || self.ui.busy.contains("browseProgram") {
            return;
        }
        self.close_program_picker();
        self.ui.busy.insert("browseProgram".into());
        self.request(
            "browse_program",
            json!({"folder": folder}),
            None,
            window,
            cx,
        );
        cx.notify();
    }

    /// The reply of `browse_program`: nothing when the dialog was cancelled.
    pub(in crate::frontend) fn program_browsed(
        &mut self,
        value: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ui.busy.remove("browseProgram");
        match text(value, "kind") {
            "file" => self.fill_rule_box(text(value, "exe"), window, cx),
            "notProgram" => {
                self.ui.errors.insert(
                    "ruleDraft".into(),
                    label("settings.rules.picker.notProgram"),
                );
            }
            "folder" => {
                let apps = serde_json::from_value::<Vec<AppCandidate>>(value["apps"].clone())
                    .unwrap_or_default();
                let picker = &mut self.ui.program_picker;
                picker.folder = Some(FolderList {
                    name: text(value, "folder").to_owned(),
                    truncated: boolean(value, "truncated"),
                });
                picker.folder_apps = apps;
                // Whatever the box held is not a query for the folder's programs.
                let held = self
                    .program_input()
                    .map(|input| input.read(cx).value().trim().to_owned());
                self.ui.program_picker.picked = held;
                self.ui.program_picker.open = false;
                self.open_program_picker(window, cx);
                if let Some(input) = self.program_input() {
                    input.update(cx, |state, cx| state.focus(window, cx));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(in crate::frontend) fn program_browse_failed(&mut self) {
        self.ui.busy.remove("browseProgram");
    }

    // ---- The list -------------------------------------------------------------

    /// The open list, over everything, anchored under the rule box (above it
    /// when there is no room).
    pub(in crate::frontend) fn program_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picker = &self.ui.program_picker;
        if !picker.open || self.page != "settings" || self.modal.is_some() {
            return None;
        }
        let anchor = self.ui.anchors.borrow().get(INPUT).copied()?;
        let p = self.palette;
        let reduce = cx.reduce_motion();
        let opacity = match picker.opened {
            Some(at) if !reduce => theme::ease_out((at.elapsed().as_secs_f32() / 0.167).min(1.)),
            _ => 1.,
        };
        if opacity < 1. {
            window.request_animation_frame();
        }
        let viewport = window.viewport_size();
        let below = f32::from(viewport.height - anchor.bottom()) - GAP - MARGIN;
        let above = f32::from(anchor.top()) - GAP - MARGIN;
        let rows = picker.results.len().max(1) as f32;
        // Room for the heading and note lines the list can carry.
        let wanted = rows * ROW + 10. + 2. * 28.;
        let up = below < wanted && above > below;
        let max_height = (if up { above } else { below }).max(ROW * 3.);
        let height = wanted.min(max_height);
        let top = if up {
            anchor.top() - px(GAP + height)
        } else {
            anchor.bottom() + px(GAP)
        };
        let width = px(WIDTH).min(viewport.width - px(2. * MARGIN));
        let left = anchor
            .left()
            .min(viewport.width - px(MARGIN) - width)
            .max(px(MARGIN));

        let note = |text: String| {
            div()
                .px(px(12.))
                .py(px(6.))
                .text_size(theme::font(12.))
                .text_color(p.muted)
                .child(text)
        };
        let heading = picker.folder.as_ref().map(|folder| {
            note(tr!(
                "settings.rules.picker.folderHeading",
                folder = folder.name.clone()
            ))
        });
        let waiting = picker.loading && picker.folder.is_none();
        let message = if picker.results.is_empty() {
            Some(if waiting {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.spinner(10., p.accent))
                    .child(note(label("settings.rules.picker.loading")))
                    .into_any_element()
            } else {
                note(label(if picker.folder.is_some() {
                    "settings.rules.picker.folderEmpty"
                } else if picker.failed && picker.items.is_empty() {
                    "settings.rules.picker.failed"
                } else {
                    "settings.rules.picker.empty"
                }))
                .into_any_element()
            })
        } else {
            None
        };
        let notice = if picker.more {
            Some(note(label("settings.rules.picker.more")))
        } else if picker.folder.as_ref().is_some_and(|f| f.truncated) {
            Some(note(label("settings.rules.picker.folderTruncated")))
        } else if picker.failed && !picker.items.is_empty() && picker.folder.is_none() {
            Some(note(label("settings.rules.picker.failed")))
        } else {
            None
        };
        let running_label = label("settings.rules.picker.running");
        let entries = picker
            .results
            .iter()
            .enumerate()
            .filter_map(|(position, index)| {
                let app = picker.items.get(*index)?;
                let active = picker.active == Some(position);
                let running = picker.running.get(&app.exe.to_lowercase());
                let image = running
                    .copied()
                    .flatten()
                    .and_then(|id| self.process_image(id));
                let detail = match app.folder.as_deref() {
                    Some(folder) => {
                        format!("{} · {}", app.exe, installed_apps::folder_tail(folder, 2))
                    }
                    None => app.exe.clone(),
                };
                Some(
                    div()
                        .id(("program-option", position))
                        .role(Role::ListBoxOption)
                        .aria_label(format!("{}, {}", app.name, app.exe))
                        .aria_selected(active)
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(10.))
                        .min_h(px(ROW))
                        .px(px(12.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .when(active, |d| d.bg(p.hover))
                        .hover(move |s| s.bg(p.hover))
                        .active(move |s| s.bg(p.press))
                        .child(match image {
                            Some(image) => {
                                img(image).size(px(20.)).flex_shrink_0().into_any_element()
                            }
                            None => icon("AppIcon", p.muted)
                                .size(px(20.))
                                .flex_shrink_0()
                                .into_any_element(),
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().child(app.name.clone()))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(theme::font(12.))
                                        .text_color(p.muted)
                                        .child(detail),
                                ),
                        )
                        .when(running.is_some(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(theme::font(12.))
                                    .text_color(p.faint)
                                    .child(running_label.clone()),
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_program(position, window, cx);
                        }))
                        .into_any_element(),
                )
            });
        let list = div()
            .id("program-list")
            .role(Role::ListBox)
            .aria_label(label("settings.rules.picker.listName"))
            .absolute()
            .left(left)
            .top(top)
            .w(width)
            .max_h(px(max_height))
            .flex()
            .flex_col()
            .border_1()
            .border_color(p.stroke_strong)
            .rounded(px(8.))
            // No shadow, as the interface's menus and lists (window.md).
            .bg(widgets::solid(p.flyout))
            .opacity(opacity)
            .text_size(theme::font(13.))
            .text_color(p.ink)
            .occlude()
            .children(heading)
            .child(
                div()
                    .id("program-scroll")
                    .track_scroll(&picker.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(4.))
                    // The gutter is kept (`scrollbar-gutter: stable`).
                    .pr(px(4. + scrollbar::SIZE))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .children(entries)
                    .children(message)
                    .child(
                        scrollbar::scrollbar("program-scrollbar", &picker.scroll, p.dark)
                            .border(1.),
                    ),
            )
            .children(notice)
            // A press anywhere but the box, its buttons and the list closes it.
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                let inside = {
                    let anchors = this.ui.anchors.borrow();
                    OWN.iter().any(|key| {
                        anchors
                            .get(*key)
                            .is_some_and(|bounds| bounds.contains(&event.position))
                    })
                };
                if !inside {
                    this.close_program_picker();
                    window.refresh();
                    cx.notify();
                }
            }));
        Some(
            deferred(
                anchored()
                    .position(point(px(0.), px(0.)))
                    .child(div().w(viewport.width).h(viewport.height).child(list)),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY + 2)
            .into_any_element(),
        )
    }
}

/// A probe that records the bounds of the element it is in under `key`, for
/// the list to line up with and to tell its own presses from others.
fn anchor(
    key: &'static str,
    anchors: &Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
) -> impl IntoElement {
    let anchors = anchors.clone();
    canvas(
        move |bounds, _, _| {
            anchors.borrow_mut().insert(key.into(), bounds);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}
