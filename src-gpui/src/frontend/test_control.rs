//! Test-only control: `--test` instances read JSON lines that switch pages,
//! drive the pointer and keyboard through the normal dispatch path, and print
//! what the interface laid out. Never reachable outside test mode.
use super::*;
impl Desktop {
    pub(in crate::frontend) fn test_control(
        &mut self,
        control: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.options.fixture.is_some()
            && let Some(fields) = control["formValues"].as_object()
        {
            for (key, value) in fields {
                if let (Some(input), Some(value)) = (self.forms.get(key).cloned(), value.as_str()) {
                    input.update(cx, |state, cx| state.set_value(value, window, cx));
                }
            }
        }
        // The tray's flyouts, opened where the shell would put them but never
        // activated: "card", "panel", "warm" to make their window ahead of
        // use, or anything else to close them.
        if let Some(flyout) = control.get("trayFlyout") {
            let anchor = json!(crate::shell::sample_anchor());
            match flyout.as_str() {
                Some("card") => {
                    self.tray_card(&json!({"open": true, "anchor": anchor}), window, cx)
                }
                Some("panel") => self.tray_flyout(super::tray::Kind::Panel, &anchor, window, cx),
                Some("warm") => self.warm_tray(window, cx),
                _ => {
                    self.tray_card(&json!({"open": false}), window, cx);
                    self.close_tray_panel(cx);
                }
            }
        }
        // The monitors' settings, through the commands the components page
        // sends; a test instance's taskbar monitor sits on its stand-in.
        if let Some(change) = control.get("desktopMonitor") {
            self.request(
                "set_desktop_monitor",
                change.clone(),
                Some("settings"),
                window,
                cx,
            );
        }
        if let Some(change) = control.get("taskbarMonitor") {
            self.request(
                "set_taskbar_monitor",
                change.clone(),
                Some("settings"),
                window,
                cx,
            );
        }
        // Manual keep-awake timer control: "30m", "1h", "2h", "indefinite",
        // "display" or "off".
        if let Some(choice) = control["awake"].as_str() {
            self.awake_choice(choice, window, cx);
        }
        // Mock snapshot state for layout and navigation tests.
        if let Some(snapshot) = control.get("snapshot") {
            if let Some(baseline) = snapshot.get("baseline") {
                self.snapshots.baseline = Some(baseline.clone());
            }
            if let Some(diff) = snapshot.get("diff") {
                self.snapshots.diff = Some(diff.clone());
            }
            if let Some(category) = snapshot["category"].as_str() {
                self.snapshots.category = category.to_owned();
            }
            if let Some(error) = snapshot.get("error") {
                self.snapshots.error = Some(error.as_str().unwrap_or_default().to_owned());
            }
            cx.notify();
        }
        // An item of the desktop monitor's menu, as if chosen: the ones
        // that change its settings.
        if let Some(item) = control["desktopMonitorMenu"]
            .as_str()
            .filter(|item| matches!(*item, "topmost" | "locked" | "autoHide" | "hide"))
        {
            self.desktop_monitor_event(&json!({ "menu": item }), window, cx);
        }
        // The taskbar monitor's panel, opened over the monitor on its
        // stand-in but never activated ("open"), closed ("close"), or one of
        // its controls as if used, by its key ("style:curves",
        // "reading:gpu@<device>", "settings", "hide").
        match control["taskbarPanel"].as_str() {
            Some("open") => {
                let anchor = crate::shell::taskbar_monitor_anchor().expect("taskbar monitor shown");
                self.tray_flyout(super::tray::Kind::Monitor, &json!(anchor), window, cx);
            }
            Some("close") => self.close_tray_panel(cx),
            Some(item) => assert!(
                self.choose_taskbar_item(item, window, cx),
                "no taskbar panel control {item}"
            ),
            None => {}
        }
        if self.options.fixture.is_some()
            && let Some(restored) = control.get("restored")
        {
            let _ = self.host.emit("goodgood-restored", restored.clone());
        }
        if self.options.fixture.is_some()
            && let Some(saved) = control.get("restoreWindow")
            && let Ok(saved) =
                serde_json::from_value::<goodgood_app::preferences::WindowPlacement>(saved.clone())
            && saved.valid()
            && let Some(native) = self.host.get_window("main")
            && native.is_visible().is_ok_and(|visible| !visible)
        {
            let file = self
                .host
                .path()
                .app_config_dir()
                .unwrap()
                .join("preferences.json");
            goodgood_app::preferences::save_window(&file, saved).expect("test window placement");
            crate::window_state::install(native.hwnd().unwrap(), file);
        }
        if self.options.fixture.is_some()
            && let Some(dimensions) = control["nativeResize"].as_array().filter(|a| a.len() == 2)
            && let Some(width) = dimensions[0]
                .as_f64()
                .filter(|n| n.is_finite() && (64. ..=8192.).contains(n))
            && let Some(height) = dimensions[1]
                .as_f64()
                .filter(|n| n.is_finite() && (64. ..=8192.).contains(n))
        {
            // Exercise synchronous WM_SIZE while GPUI's window is borrowed,
            // as happens when native placement is restored during startup.
            self.host
                .get_window("main")
                .expect("test window")
                .prepare_hidden_size(width as f32, height as f32)
                .expect("isolated native resize");
        }
        if self.options.fixture.is_some()
            && let Some(scale) = control["contentZoom"]
                .as_f64()
                .filter(|scale| scale.is_finite() && (0.5..=3.).contains(scale))
        {
            window.defer(cx, move |window, cx| {
                window.set_content_zoom(scale as f32, cx);
            });
        }
        #[cfg(debug_assertions)]
        if let Some(delay) = control["delayProcessQuery"].as_u64() {
            goodgood_core::process::testing::delay_next_counter_reply(delay);
        }
        if let Some(label) = control["inspectProcessSampling"].as_str() {
            #[cfg(debug_assertions)]
            let delayed = goodgood_core::process::testing::counter_reply_delayed();
            #[cfg(not(debug_assertions))]
            let delayed = false;
            let requested = values(&control["pids"]);
            let processes = values(&self.snapshot["processes"]);
            let selected: Vec<_> = processes.iter().filter(|p| requested.contains(&p["pid"])).map(|p| {
                let row = model::Row::process(p.clone(),0);
                json!({"pid":p["pid"],"created":p["createTime"],"key":model::identity(p),"sequence":p["sequenceNumber"],
                    "pending":p["countersPending"],"reused":p["sampleReused"],"cpu":row.metric("cpu"),"memory":row.metric("mem")})
            }).collect();
            println!(
                "{}",
                json!({"event":"process-sampling","label":label,"seq":self.sequence,"timestamp":self.snapshot["timestamp"],
                "delayed":delayed,"delaySupported":cfg!(debug_assertions),"cpuPoints":self.timeline.points("system.cpu").map_or(0,|p|p.len()),
                "selected":self.selected.get("processes"),
                "count":processes.len(),"roster":processes.iter().filter(|p|boolean(p,"listedByRoster")).count(),
                "reused":processes.iter().filter(|p|boolean(p,"sampleReused")).count(),"pending":processes.iter().filter(|p|boolean(p,"countersPending")).count(),"targets":selected})
            );
        }
        if let Some(label) = control["inspectVitals"].as_str() {
            let bounds = self
                .ui
                .anchors
                .borrow()
                .iter()
                .filter(|(key, _)| key.starts_with("vital-"))
                .map(|(key, b)| {
                    (
                        key.to_string(),
                        json!([
                            f32::from(b.left()),
                            f32::from(b.top()),
                            f32::from(b.size.width),
                            f32::from(b.size.height)
                        ]),
                    )
                })
                .collect::<serde_json::Map<_, _>>();
            println!(
                "{}",
                json!({"event":"ui-vitals","label":label,"bounds":bounds})
            );
        }
        if control["testTrayUpdate"].as_bool() == Some(true)
            && crate::shell::test_tray_delay().is_some()
        {
            let status = json!({"state":"ready","version":"test"});
            crate::shell::set_tray_update_status(&self.host, "ready", Some("test"));
            self.data.insert("updates".into(), status);
        }
        // Injects an update status through the same state the host publishes,
        // without waiting for a network check (test only). An object with
        // `state` and an optional `version`; for example `{"state":"idle"}`.
        if let Some(status) = control
            .get("updateStatus")
            .or_else(|| control.get("data").and_then(|data| data.get("updates")))
            .filter(|status| status.is_object())
        {
            let state = text(status, "state").to_owned();
            let version = status["version"].as_str().map(str::to_owned);
            self.data.insert("updates".into(), status.clone());
            crate::shell::set_tray_update_status(&self.host, &state, version.as_deref());
            cx.notify();
        }
        if let Some(label) = control["inspectMenu"].as_str() {
            println!(
                "{}",
                json!({"event":"ui-menu","label":label,"state":self.menu_state(window),
                    "window":{"active":window.is_window_active()}})
            );
        }
        if let Some(label) = control["inspectColumns"].as_str() {
            println!(
                "{}",
                json!({"event":"ui-process-columns","label":label,"state":self.process_columns_diagnostics(cx)})
            );
        }
        if self.options.fixture.is_some()
            && let Some(value) = control["columnSearch"].as_str()
            && let Some(input) = self.forms.get("columnsSearch").cloned()
        {
            input.update(cx, |state, cx| {
                state.replace_all(value.to_owned(), window, cx)
            });
        }
        if let Some(groups) = control["freezeChartGroups"].as_array()
            && let Some(layer) = self.chart_layer.clone()
        {
            layer.update(cx, |layer, _| {
                layer.frozen_groups = groups
                    .iter()
                    .filter_map(|group| group.as_str().map(str::to_owned))
                    .collect();
            });
            window.refresh();
        }
        if self.options.fixture.is_some()
            && let Some(time) = control["chartTime"]
                .as_f64()
                .filter(|time| time.is_finite())
        {
            self.chart_clock.borrow_mut().pause_at(time);
            if let Some(layer) = self.chart_layer.clone() {
                window.on_next_frame(move |window, cx| {
                    layer.update(cx, |layer, cx| {
                        let before = layer.fast_frames;
                        layer.advance(window, cx);
                        println!(
                            "{}",
                            json!({"event":"ui-chart-step","retained":layer.fast_frames>before})
                        );
                    });
                });
            }
            return;
        }
        if self.options.fixture.is_some() && control["fullPaint"].as_bool() == Some(true) {
            window.invalidate_render_cache();
            return;
        }
        if control["exit"].as_bool() == Some(true) {
            self.host.exit(0);
            return;
        }
        if control["pointerOutside"].as_bool() == Some(true) {
            window.defer(cx, |window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: point(px(-1.), px(-1.)),
                        ..Default::default()
                    }),
                    cx,
                );
            });
        }
        if let Some(wheel) = control.get("wheel") {
            // A mouse-wheel notch at a point (test only): {"x":…,"y":…,"lines":…}.
            let event = ScrollEvent {
                position: point(px(number(wheel, "x") as f32), px(number(wheel, "y") as f32)),
                delta: ScrollDelta::Lines(point(
                    number(wheel, "linesX") as f32,
                    number(wheel, "lines") as f32,
                )),
                modifiers: Modifiers {
                    shift: boolean(wheel, "shift"),
                    ..Default::default()
                },
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            };
            window.defer(cx, move |window, cx| {
                if let Some(ms) = scrollbar::trace_ms() {
                    println!("{}", json!({"event":"wheel","ms":ms}));
                }
                window.dispatch_event(PlatformInput::Scroll(event), cx);
            });
        }
        if let Some(ms) = control["scrollTrace"].as_u64() {
            // Print every scrollbar's offset and thumb on each frame (test only).
            scrollbar::trace(ms);
            window.refresh();
        }
        if let Some(mouse) = control.get("mouse") {
            // A left-button pointer step at a point (test only): {"type":"move|down|up","x":…,"y":…}.
            let position = point(px(number(mouse, "x") as f32), px(number(mouse, "y") as f32));
            let button = if mouse["button"].as_str() == Some("right") {
                MouseButton::Right
            } else {
                MouseButton::Left
            };
            let input = match mouse["type"].as_str() {
                Some("down") => PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }),
                Some("up") => PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button,
                    click_count: 1,
                    ..Default::default()
                }),
                Some("drag") => PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: Some(button),
                    ..Default::default()
                }),
                _ => PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    ..Default::default()
                }),
            };
            window.defer(cx, move |window, cx| {
                window.dispatch_event(input, cx);
            });
        }
        if let Some(bounds) = control["hoverChart"]
            .as_str()
            .and_then(|id| self.chart_bounds(id))
            .or_else(|| {
                control["hoverHeader"]
                    .as_str()
                    .and_then(|id| self.header_bounds.borrow().get(id).copied())
            })
        {
            let fraction = |index| {
                control["hoverAt"][index]
                    .as_f64()
                    .unwrap_or(0.5)
                    .clamp(0., 1.) as f32
            };
            let position = bounds.origin
                + point(
                    bounds.size.width * fraction(0),
                    bounds.size.height * fraction(1),
                );
            // Dispatch after releasing Desktop; hover listeners may update it.
            window.defer(cx, move |window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
            });
        }
        // Pointer input at a remembered element (`ui.anchors`): hover its
        // middle, click it, or drag it to a fraction of another's height.
        let anchor = |name: &Value| {
            name.as_str().and_then(|name| {
                self.ui
                    .anchors
                    .borrow()
                    .get(&SharedString::from(name.to_owned()))
                    .copied()
            })
        };
        let mut pointer = Vec::new();
        let moved = |position, pressed| {
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: pressed,
                ..Default::default()
            })
        };
        let press = |position, down: bool| {
            if down {
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                })
            } else {
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                })
            }
        };
        if let Some(bounds) = anchor(&control["hoverAnchor"]) {
            pointer.push(moved(bounds.center(), None));
        }
        // Presses act on what they reach, as keys do: with a fixture only, where
        // commands to processes and the system are not carried out (`request`).
        let presses = self.options.fixture.is_some();
        if presses && let Some(bounds) = anchor(&control["clickAnchor"]) {
            let at = bounds.center();
            pointer.extend([moved(at, None), press(at, true), press(at, false)]);
        }
        if let Some(delta) = control["dragTrafficSplitter"].as_f64()
            && let Some(bounds) = anchor(&json!("traffic-detail-splitter"))
        {
            let start = bounds.center();
            let end = point(start.x + px(delta as f32), start.y);
            pointer.extend([moved(start, None), press(start, true)]);
            for step in 1..=8 {
                let t = step as f32 / 8.;
                pointer.push(moved(start + (end - start) * t, Some(MouseButton::Left)));
            }
            pointer.push(press(end, false));
        }
        if presses
            && let (Some(from), Some(to)) = (
                anchor(&control["dragAnchor"][0]),
                anchor(&control["dragAnchor"][1]),
            )
        {
            let fraction = control["dragAnchor"][2].as_f64().unwrap_or(0.5) as f32;
            let start = from.center();
            let end = point(to.center().x, to.top() + to.size.height * fraction);
            pointer.extend([moved(start, None), press(start, true)]);
            for step in 1..=8 {
                let t = step as f32 / 8.;
                pointer.push(moved(start + (end - start) * t, Some(MouseButton::Left)));
            }
            pointer.push(press(end, false));
        }
        // One step of a slower gesture: a hover, down, a move holding the button or
        // up, at the middle of a remembered element (or `header:<key>`, or the
        // table's `row:<index>`) moved by `dx`, `dy`. Without `at`, it is measured
        // from where the gesture began, so a drag reads the same however the
        // element moves under it.
        let touch = control.get("touch");
        let step = touch.unwrap_or(&control["pointer"]);
        let target = step["at"]
            .as_str()
            .and_then(|name| {
                if let Some(key) = name.strip_prefix("header:") {
                    self.header_bounds.borrow().get(key).copied()
                } else if let Some(index) = name.strip_prefix("row:") {
                    self.row_bounds(index.parse().ok()?, cx)
                } else if name == "about-scroll" {
                    Some(self.about_scroll.bounds())
                } else {
                    anchor(&step["at"])
                }
            })
            .map(|bounds| {
                let fraction =
                    |axis| step["fraction"][axis].as_f64().unwrap_or(0.5).clamp(0., 1.) as f32;
                bounds.origin
                    + point(
                        bounds.size.width * fraction(0),
                        bounds.size.height * fraction(1),
                    )
            })
            .or_else(|| {
                let at = step["at"].as_array().filter(|at| at.len() == 2)?;
                Some(point(
                    px(at[0].as_f64()? as f32),
                    px(at[1].as_f64()? as f32),
                ))
            });
        if target.is_some() {
            self.ui.gesture_origin.set(target);
        }
        if step.is_object()
            && let Some(origin) = target.or(self.ui.gesture_origin.get())
        {
            let at = origin
                + point(
                    px(step["dx"].as_f64().unwrap_or(0.) as f32),
                    px(step["dy"].as_f64().unwrap_or(0.) as f32),
                );
            if touch.is_some() && presses {
                let id = TouchId(step["id"].as_u64().unwrap_or(1));
                let event = |phase| {
                    PlatformInput::Touch(TouchEvent {
                        id,
                        phase,
                        position: at,
                        ..Default::default()
                    })
                };
                match step["event"].as_str() {
                    Some("down") => pointer.push(event(TouchPhase::Started)),
                    Some("up") => pointer.push(event(TouchPhase::Ended)),
                    Some("cancel") => pointer.push(event(TouchPhase::Cancelled)),
                    Some("tap") => {
                        pointer.extend([event(TouchPhase::Started), event(TouchPhase::Ended)])
                    }
                    Some("move") => pointer.push(event(TouchPhase::Moved)),
                    _ => {}
                }
            } else if touch.is_none() {
                match step["event"].as_str() {
                    Some("hover") => pointer.push(moved(at, None)),
                    _ if !presses => {}
                    // A right press and release, as opens a context menu.
                    Some("context") => pointer.extend([
                        moved(at, None),
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: at,
                            button: MouseButton::Right,
                            click_count: 1,
                            ..Default::default()
                        }),
                        PlatformInput::MouseUp(MouseUpEvent {
                            position: at,
                            button: MouseButton::Right,
                            click_count: 1,
                            ..Default::default()
                        }),
                    ]),
                    // `clicks` 2: the second press of a double-click, held.
                    Some("down") => pointer.push(PlatformInput::MouseDown(MouseDownEvent {
                        position: at,
                        button: MouseButton::Left,
                        click_count: step["clicks"].as_u64().map_or(1, |clicks| clicks as usize),
                        ..Default::default()
                    })),
                    Some("up") => pointer.push(press(at, false)),
                    // A second click in place, as the platform reports one.
                    Some("double") => pointer.extend([
                        moved(at, None),
                        press(at, true),
                        press(at, false),
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: at,
                            button: MouseButton::Left,
                            click_count: 2,
                            ..Default::default()
                        }),
                        PlatformInput::MouseUp(MouseUpEvent {
                            position: at,
                            button: MouseButton::Left,
                            click_count: 2,
                            ..Default::default()
                        }),
                    ]),
                    _ => pointer.push(moved(at, Some(MouseButton::Left))),
                }
            }
        }
        if !pointer.is_empty() {
            window.defer(cx, move |window, cx| {
                for input in pointer {
                    window.dispatch_event(input, cx);
                }
            });
            // An idle window would hold the input until its next frame.
            window.refresh();
        }
        if let Some(label) = control["inspectLayout"].as_str() {
            if std::env::var_os("GOODGOOD_GPUI_VIEW_TRACE").is_some() {
                use gpui_kit::gpui::profiler::{self, FrameEvent, FrameTimingCollector};
                let collector = self.frame_trace.get_or_insert_with(|| {
                    profiler::set_trace_enabled(true);
                    FrameTimingCollector::new()
                });
                let mut draws = collector
                    .collect_unseen()
                    .into_iter()
                    .filter_map(|event| match event {
                        FrameEvent::Draw(frame) => Some(frame),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                draws.sort_by_key(|frame| std::cmp::Reverse(frame.draw_duration()));
                println!(
                    "{}",
                    json!({"event":"ui-draw-phases","label":label,"draws":draws.len(),"slowest":draws.iter().take(12).map(|frame|json!({"totalUs":frame.draw_duration().as_micros(),"requestUs":frame.phases.request_layout.as_micros(),"prepaintUs":frame.phases.prepaint.as_micros(),"paintUs":frame.phases.paint.as_micros(),"invalidations":frame.invalidations})).collect::<Vec<_>>()})
                );
                use profiler::journal::{ForegroundEvent, ForegroundJournalEntry};
                let journal = self
                    .view_trace
                    .get_or_insert_with(|| cx.foreground_journal().collector());
                let mut views = journal
                    .collect_unseen()
                    .entries
                    .into_iter()
                    .filter_map(|entry| match entry {
                        ForegroundJournalEntry::Event(ForegroundEvent::View(view)) => Some(view),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                views.sort_by_key(|view| std::cmp::Reverse(view.self_duration));
                println!(
                    "{}",
                    json!({"event":"ui-view-phases","label":label,"slowest":views.iter().take(16).map(|view|json!({"name":view.name,"phase":view.phase.as_str(),"selfUs":view.self_duration.as_micros(),"elapsedUs":view.end.duration_since(view.start).as_micros()})).collect::<Vec<_>>()})
                );
            }
            println!(
                "{}",
                json!({"event":"ui-conditions","label":label,"processes":self.snapshot["system"]["processCount"],"intervalMs":self.interval,"dpiScale":window.scale_factor(),"gpus":values(&self.snapshot["hardware"]["gpus"]).iter().map(|gpu|json!({"id":gpu["info"]["id"],"clockMhz":gpu["clockMhz"],"clockMaxMhz":gpu["clockMaxMhz"],"boardPowerWatts":gpu["boardPower"]})).collect::<Vec<_>>()})
            );
            let fast_frames = self
                .chart_layer
                .as_ref()
                .map_or(0, |layer| layer.read(cx).fast_frames);
            println!(
                "{}",
                json!({"event":"ui-retained-frames","label":label,"fastFrames":fast_frames})
            );
            if let Some(layer) = &self.chart_layer {
                println!(
                    "{}",
                    json!({"event":"ui-chart-states","label":label,"charts":layer.read(cx).diagnostics(window)})
                );
            }
            println!(
                "{}",
                json!({"event":"ui-work","label":label,"serializeUs":self.work.serialize_us,"backgroundGroupUs":self.work.background_group_us,"timelineUs":self.work.timeline_us,"rowsUs":self.work.rows_us,"rowsMaxUs":self.work.rows_max_us,"rowBuilds":self.work.row_builds})
            );
            let (builds, micros, peak_bytes) = charts::raster_metrics();
            println!(
                "{}",
                json!({"event":"ui-chart-work","label":label,"rasterBuilds":builds,"rasterMicros":micros,"peakRasterBuildBytes":peak_bytes})
            );
            let frames = window.frame_duration_snapshot();
            let controls = window.window_control_regions();
            let control_matches = |area| {
                controls
                    .iter()
                    .find(|(kind, _)| *kind == area)
                    .is_some_and(|(_, bounds)| {
                        window.window_control_area_at(bounds.center()) == Some(area)
                    })
            };
            let drag_points = controls
                .iter()
                .filter(|(area, _)| *area == WindowControlArea::Drag)
                .map(|(_, bounds)| {
                    (0..(f32::from(bounds.size.width) / 8.) as usize)
                        .filter(|index| {
                            window.window_control_area_at(point(
                                bounds.left() + px(*index as f32 * 8.),
                                bounds.center().y,
                            )) == Some(WindowControlArea::Drag)
                        })
                        .count()
                })
                .sum::<usize>();
            // The search box (on pages that have one) and the page bar's end
            // controls take the pointer; the bar's stretch drags the window.
            let bar = *self.bar_regions.borrow();
            let actions_are_client = (!self.has_search()
                || window
                    .window_control_area_at(self.toolbar_regions.borrow()[1].center())
                    .is_none())
                && window.window_control_area_at(bar[0].center()).is_none();
            let stretch_drags =
                window.window_control_area_at(bar[2].center()) == Some(WindowControlArea::Drag);
            println!(
                "{}",
                json!({"event":"ui-caption","label":label,"registered":controls.len(),"dragPoints":drag_points,"actionsAreClient":actions_are_client,"stretchDrags":stretch_drags,
                "minimize":control_matches(WindowControlArea::Min),"maximize":control_matches(WindowControlArea::Max),"close":control_matches(WindowControlArea::Close)})
            );
            println!(
                "{}",
                json!({"event":"ui-frame-duration","label":label,
                "drawP50Ms":frames.draw_duration_histogram.value_at_quantile(0.5) as f64/1e6,
                "drawP95Ms":frames.draw_duration_histogram.value_at_quantile(0.95) as f64/1e6,
                "drawP99Ms":frames.draw_duration_histogram.value_at_quantile(0.99) as f64/1e6,
                "drawMaxMs":frames.draw_duration_histogram.max() as f64/1e6})
            );
            let temperature = self
                .timeline
                .points(model::CPU_TEMPERATURE_SERIES)
                .unwrap_or_default();
            let about_max = f32::from(self.about_scroll.max_offset().y);
            let about_offset = f32::from(self.about_scroll.offset().y).abs();
            let native_window = self.host.get_window("main").and_then(|native| {
                use windows::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};
                let hwnd = native.hwnd().ok()?;
                let mut client = RECT::default();
                unsafe { GetClientRect(hwnd, &mut client) }.ok()?;
                let viewport = window
                    .viewport_size()
                    .map(|length| length * window.scale_factor());
                Some(json!({
                    "visible": unsafe { IsWindowVisible(hwnd).as_bool() },
                    "maximized": unsafe { IsZoomed(hwnd).as_bool() },
                    "width": client.right, "height": client.bottom,
                    "viewportMatchesClient": (f32::from(viewport.width) - client.right as f32).abs() < 1.
                        && (f32::from(viewport.height) - client.bottom as f32).abs() < 1.
                }))
            });
            let mut layout = json!({"event":"ui-layout","label":label,"page":self.page,"device":self.device,
                "vitals":self.vitals_band_state(),
                "visibility":{"enabled":self.prefs.get::<bool>(visibility::preference(&self.page),false),
                    "pids":self.rows.iter().filter(|row|row.section.is_none()).flat_map(|row| if row.members.is_empty(){std::slice::from_ref(&row.raw)}else{row.members.as_slice()}).filter_map(|p|p["pid"].as_u64()).collect::<std::collections::BTreeSet<_>>()},
                "processTree":{"view":self.view,"visibleRows":self.rows.len(),"visibleChildren":self.rows.iter().filter(|row|row.depth > 0).count(),"expandedParents":self.rows.iter().filter(|row|row.section.is_none() && row.expandable && row.expanded).count(),"searching":!self.query.trim().is_empty(),"titles":self.rows.iter().map(|row|row.title.as_str()).collect::<Vec<_>>(),"heldOrder":self.held_order},
                "selectedRow":self.rows.iter().find(|row|self.selected.get(&self.page)==Some(&row.key)).map(|row|row.title.as_str()),
                "animations":{"ui":!cx.reduce_motion(),"window":crate::window_motion::enabled(),"charts":format!("{:?}",self.chart_clock.borrow().mode)},
                "cpuTemperatureHistory":{"recentSamples":temperature.len().min(60),"recentMissing":temperature.iter().rev().take(60).filter(|(_,value)|value.is_none()).count(),"last":temperature.last().and_then(|(_,value)|*value)},
                "systemBackdrop":crate::platform::supports_backdrop(),"backgroundAlpha":theme::Palette::current(cx).background.a,
                "graphics":{"softwareRequested":gpui_kit::gpui::windows_software_rendering_requested(),
                    "software":window.gpu_specs().map(|specs| specs.is_software_emulated)},
                "userGroups":{"mode":self.user_grouping().key(),"grouped":self.user_groups().is_some(),
                    "users":model::UserGroups::new(values(&self.snapshot["sessions"])).users(),
                    "headings":self.rows.iter().filter(|row|row.user.is_some()).map(|row|json!({"key":row.key,"title":row.title,"count":row.raw["entryCount"],"expanded":row.expanded})).collect::<Vec<_>>()},
                "dialog":self.dialog_test_state(),
                "tray":self.tray_test_state(cx),
                "monitors":self.monitors_test_state(cx),
                "toasts":self.ui.toasts.iter().filter(|toast| toast.leaving.is_none()).map(|toast| toast.text.as_str()).collect::<Vec<_>>(),
                "diagnosticCopy":if self.options.fixture.is_some() { self.data.get("diagnosticCopy") } else { None },
                "diagnosticCopyReady":self.options.fixture.is_some() && self.data.contains_key("diagnosticCopy"),
                "skippedRequest":self.data.get("skippedRequest"),
                "performance":self.performance_test_state(),
                "star":self.star_test_state(),
                "history":{"cursor":self.history_cursor,"requestedFrame":self.data.get("historyMomentAt"),"frame":self.data.get("historyMoment").map(|m| &m["system"]["ts"])},
                "sequence":self.sequence,"timestamp":self.snapshot["timestamp"],"processIcons":self.ui.icons.borrow().len(),
                "allocationHeadroomBytes":crate::memory_pressure::available_memory(),
                "nativeWindow":native_window,
                "width":f32::from(window.viewport_size().width),"height":f32::from(window.viewport_size().height),"scaleFactor":window.scale_factor(),"remSize":f32::from(window.rem_size()),
                "cpuPlot":self.chart_bounds("cpu-overall-plot").map(|b|[f32::from(b.left()),f32::from(b.top()),f32::from(b.size.width),f32::from(b.size.height)]),
                "performanceScrollY":f32::from(self.device_scroll.max_offset().y),
                "performanceCardHeight":self.perf_card_chrome.get().map(|chrome| f32::from(window.viewport_size().height - chrome)),
                "aboutScroll":{"max":about_max,"offset":about_offset,"canScroll":about_max > 0.5,
                    "atEnd":about_max > 0.5 && (about_offset-about_max).abs() < 0.5},
                "settingsScrollY":f32::from(self.settings_scroll.max_offset().y),"settingsTop":self.settings_scroll.top_item()});
            layout["watch"] = json!(self.data.get("processWatch").map(|watch|json!({"pid":watch["pid"],"state":watch["state"],"mode":watch["mode"],"runs":values(&watch["runs"]).len(),"liveRuns":watch["liveRuns"],"points":values(&watch["points"]).len(),"missing":values(&watch["points"]).iter().filter(|point|point["memory"].is_null()).count()})));
            layout["history"]["zoom"] = json!(self.history_zoom);
            layout["history"]["brush"] = json!(self.history_brush);
            layout["history"]["selection"] = json!(self.history_selection);
            layout["inspectPanel"] = match self.ui.inspect.as_ref() {
                Some(state) => json!({
                    "open": true,
                    "pid": state.pid,
                    "createTime": state.create_time,
                    "name": state.name,
                    "tab": state.tab.key(),
                    "height": self.inspect_height,
                    "revealed": state.revealed.len(),
                    "loading": state.tabs.iter().any(|tab| tab.loading),
                    "reply": state.tabs.iter().any(|tab| tab.reply.is_some()),
                }),
                None => json!({"open": false}),
            };
            layout["audio"] = json!({
                "available": self.audio.available,
                "playing": self.audio.processes.values().filter(|app| app.active).map(|app| app.pid).collect::<Vec<_>>(),
                "muted": self.audio.processes.values().filter(|app| app.active && app.muted).map(|app| app.pid).collect::<Vec<_>>(),
            });
            layout["fileHash"] = json!({
                "busy": self.file_hash_busy,
                "results": self.file_hash.keys().collect::<Vec<_>>(),
            });
            layout["watchAction"] = json!(self.data.get("watchLastAction"));
            layout["update"] = json!({
                "dot": self.update_dot_visible(),
                "navDot": self.update_dot_visible(),
                "settingsRailDot": self.update_dot_visible(),
                "trayDot": crate::shell::tray_update_dot(),
                "trayBadge": crate::shell::tray_badge_visible(),
                "state": self.data.get("updates").map(|status| text(status, "state")).unwrap_or(""),
                "version": self.data.get("updates").and_then(|status| status["version"].as_str()),
                "dismissed": self.prefs.get::<String>("updateDismissed", String::new()),
                "tooltip": crate::shell::tray_tooltip_snapshot(),
            });
            println!("{layout}");
        }
        if self.options.fixture.is_some()
            && let Some(key) = control["clickHeader"].as_str()
            && let Some(bounds) = self.header_bounds.borrow().get(key).copied()
        {
            // Exercise the real hit target, away from the text and sort indicator.
            let position = point(
                bounds.left() + bounds.size.width * 0.15,
                bounds.top() + bounds.size.height * 0.25,
            );
            window.defer(cx, move |window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: point(px(-1.), px(-1.)),
                        ..Default::default()
                    }),
                    cx,
                );
            });
        }
        if self.options.fixture.is_some()
            && let Some(data) = control["data"].as_object()
        {
            for (key, value) in data {
                self.data.insert(key.clone(), value.clone());
            }
            self.take_connections();
        }
        // A sample made up from the current one (fixture only), accepted as a
        // collected one: taken `at` ms from now on the wall clock, with `set`
        // replacing values by JSON pointer. The first one starts the chart
        // clock as in a live session, so that a test can watch curves scroll
        // while samples arrive (`chartTime` still stops it).
        if self.options.fixture.is_some()
            && let Some(sample) = control.get("sample")
        {
            let wall = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
                * 1000.;
            let mut snapshot = self.snapshot.clone();
            snapshot["timestamp"] = json!((wall + number(sample, "at")).round());
            snapshot["seq"] = json!(self.sequence + 1);
            if let Some(set) = sample["set"].as_object() {
                for (pointer, value) in set {
                    if let Some(slot) = snapshot.pointer_mut(pointer) {
                        *slot = value.clone();
                    }
                }
            }
            let full = self.snapshot.is_null()
                || self.snapshot["hardware"]["cpuSensors"]["state"]
                    != snapshot["hardware"]["cpuSensors"]["state"];
            self.accept_snapshot(snapshot, window, cx);
            if !self.fixture_samples {
                self.fixture_samples = true;
                self.chart_clock.borrow_mut().set_paused(false);
            }
            if control.as_object().is_some_and(|object| object.len() == 1) {
                self.notify_snapshot(full, window, cx);
                return;
            }
            cx.notify();
        }
        // A command in flight (fixture only): held and never dispatched, so the
        // view shows what it shows while waiting, until `resolve` answers it.
        if self.options.fixture.is_some()
            && let Some(command) = control["hold"]["command"].as_str()
        {
            self.next_request += 1;
            self.pending.insert(
                self.next_request,
                Pending {
                    command: command.to_owned(),
                    cache: control["hold"]["cache"].as_str().map(str::to_owned),
                    args: control["hold"]["args"].clone(),
                },
            );
        }
        // Answers a held command, or one made up here, through the normal
        // completion path (fixture only): nothing is ended or restarted.
        if self.options.fixture.is_some()
            && let Some(command) = control["resolve"]["command"].as_str()
        {
            let answer = &control["resolve"];
            let held = self
                .pending
                .iter()
                .find(|(_, pending)| pending.command == command)
                .map(|(id, _)| *id);
            let id = held.unwrap_or_else(|| {
                self.next_request += 1;
                self.pending.insert(
                    self.next_request,
                    Pending {
                        command: command.to_owned(),
                        cache: answer["cache"].as_str().map(str::to_owned),
                        args: answer["args"].clone(),
                    },
                );
                self.next_request
            });
            let value = answer["value"].clone();
            let result = if boolean(answer, "ok") {
                Ok(value)
            } else {
                Err(value)
            };
            self.complete(id, result, window, cx);
        }
        if let Some(text) = control["toast"].as_str() {
            self.notify_toast(widgets::ToastKind::Info, text.to_owned());
        }
        // The star request, whatever the day (tests never get it on their own).
        if control["starPrompt"].as_bool() == Some(true) {
            self.show_star();
        }
        // A portable copy's notice, which tests never get on their own either.
        if control["portableNotice"].as_bool() == Some(true) {
            self.show_portable_notice();
        }
        if self.options.fixture.is_some() && control["updateNotice"].as_bool() == Some(true) {
            let status = self.data.get("updates").cloned().unwrap_or_default();
            self.show_update_notice(text(&status, "state"), text(&status, "version"));
        }
        if control["recordHotkey"].as_bool() == Some(true) {
            self.begin_hotkey(widgets::HotkeyTarget::Main, window, cx);
        }
        if control["recordKillHotkey"].as_bool() == Some(true) {
            self.begin_hotkey(widgets::HotkeyTarget::Kill, window, cx);
        }
        if self.options.fixture.is_some()
            && let Some(keys) = control["keys"].as_array()
        {
            // Synthetic keys through the normal dispatch path, for dialogs and the recorder.
            let strokes = keys
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|k| Keystroke::parse_with_os(k, OperatingSystem::Windows).ok())
                .collect::<Vec<_>>();
            window.defer(cx, move |window, cx| {
                for stroke in strokes {
                    let modifiers = |modifiers| {
                        PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                            modifiers,
                            capslock: Default::default(),
                        })
                    };
                    window.dispatch_event(modifiers(stroke.modifiers), cx);
                    window.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: stroke.clone(),
                            is_held: false,
                            prefer_character_input: false,
                        }),
                        cx,
                    );
                    window
                        .dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: stroke }), cx);
                    window.dispatch_event(modifiers(Modifiers::default()), cx);
                }
            });
        }
        if self.options.fixture.is_some()
            && let Some(id) = control["clickSelect"].as_str()
            && let Some(bounds) = self.ui.anchors.borrow().get(id).copied()
        {
            let position = bounds.center();
            window.defer(cx, move |window, cx| {
                for event in [
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        ..Default::default()
                    }),
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                ] {
                    window.dispatch_event(event, cx);
                }
            });
        }
        if let Some(section) = control["settingsSection"].as_str() {
            self.preference("settingsSection", json!(section), window, cx);
        }
        if let (Some(section), Some(item)) = (
            control["locate"]["section"].as_str(),
            control["locate"]["item"].as_str(),
        ) {
            // Points out a settings card as a notice does (test only).
            self.locate_setting(section, item, window, cx);
        }
        if let Some(label) = control["inspectLayout"].as_str() {
            println!(
                "{}",
                json!({"event":"ui-render-counts","label":label,"desktop":self.render_count,"chartTicks":self.chart_frame,"sort":self.sort,"descending":self.descending})
            );
        }
        // The page's rows as built, to inspect titles and ordering.
        if let Some(label) = control["dumpRows"].as_str() {
            let rows: Vec<Value> = self
                .rows
                .iter()
                .map(|row| {
                    let count = if row.section.is_some() {
                        row.raw["entryCount"].clone()
                    } else {
                        json!(row.members.len())
                    };
                    json!({"key":row.key,"title":row.title,"detail":row.detail,"depth":row.depth,"count":count,"section":row.section,"nested":row.nested,"cpu":row.metric("cpu"),"gpu":row.metric("gpu")})
                })
                .collect();
            println!(
                "{}",
                json!({"event":"rows","label":label,"page":self.page,"view":self.view,"sort":self.sort,"descending":self.descending,"rows":rows})
            );
        }
        if let Some(key) = control["sort"].as_str() {
            self.act(Action::Sort(key.into()), window, cx);
        }
        if let Some(index) = control["foldRow"].as_u64()
            && let Some(row) = self.rows.get(index as usize)
        {
            self.act(Action::Fold(row.key.clone()), window, cx);
        }
        // Captured traffic as kept by the page, to inspect the list in tests.
        if let Some(label) = control["dumpTraffic"].as_str() {
            let rows: Vec<&Value> = self.traffic_rows.iter().take(20).collect();
            let splitter = self
                .ui
                .anchors
                .borrow()
                .get(&SharedString::from("traffic-detail-splitter"))
                .map(|bounds| {
                    json!({
                        "x": f32::from(bounds.center().x),
                        "y": f32::from(bounds.center().y),
                    })
                });
            let matched_ids =
                super::pages::traffic_kind::diagnosis_matched_ids(&self.traffic_diagnosis);
            let items: Vec<Value> = super::pages::traffic_kind::traffic_items_with(
                &self.traffic_rows,
                &self.query,
                &self.traffic_method,
                &self.traffic_status_class,
                &self.traffic_kind,
                &matched_ids,
                self.traffic_grouped,
                &self.traffic_collapsed,
            )
            .into_iter()
            .map(|item| match item {
                super::pages::traffic::TrafficItem::Group {
                    host,
                    count,
                    size,
                    start,
                    end,
                } => json!({"kind":"group","host":host,"count":count,"size":size,"start":start,"end":end}),
                super::pages::traffic::TrafficItem::Row { index, nested } => {
                    json!({"kind":"row","id":self.traffic_rows.get(index).and_then(|row| row["id"].as_u64()),"nested":nested})
                }
            })
            .collect();
            let collapsed: Vec<&String> = self.traffic_collapsed.iter().collect();
            let pane = |name: &str| {
                self.ui
                    .anchors
                    .borrow()
                    .get(&SharedString::from(name.to_owned()))
                    .map(|bounds| {
                        json!({
                            "x": f32::from(bounds.origin.x),
                            "width": f32::from(bounds.size.width),
                        })
                    })
            };
            println!(
                "{}",
                json!({"event":"traffic","label":label,"count":self.traffic_status["count"],"running":self.traffic_status["running"],"error":self.traffic_error,"guide":self.traffic_guide,"tab":self.traffic_tab,"pretty":self.traffic_pretty,"detailWidth":self.traffic_detail_width,"wide":self.traffic_wide(window),"requestPane":pane("traffic-request-pane"),"responsePane":pane("traffic-response-pane"),"method":self.traffic_method,"statusClass":self.traffic_status_class,"kind":self.traffic_kind,"grouped":self.traffic_grouped,"collapsed":collapsed,"items":items,"splitter":splitter,"rows":rows,"networkView":self.network_view,"debugSection":self.debug_section})
            );
        }
        if let Some(method) = control["trafficMethod"].as_str() {
            self.act(Action::Traffic("method".into(), json!(method)), window, cx);
        }
        if let Some(status) = control["trafficStatus"].as_str() {
            self.act(Action::Traffic("status".into(), json!(status)), window, cx);
        }
        if let Some(kind) = control["trafficKind"].as_str() {
            self.act(Action::Traffic("kind".into(), json!(kind)), window, cx);
        }
        if let Some(grouped) = control["trafficGrouped"].as_bool() {
            self.act(
                Action::Traffic("grouped".into(), json!(grouped)),
                window,
                cx,
            );
        }
        if let Some(host) = control["trafficToggleGroup"].as_str() {
            self.act(Action::Traffic("group".into(), json!(host)), window, cx);
        }
        if let Some(width) = control["trafficDetailWidth"].as_f64() {
            self.traffic_detail_width = self.clamp_traffic_detail_width(width as f32, window);
        }
        if let Some(tab) = control["trafficTab"].as_str() {
            self.traffic_tab = tab.to_owned();
            self.traffic_detail_scroll = ScrollHandle::new();
        }
        if let Some(pretty) = control["trafficPretty"].as_bool() {
            self.traffic_pretty = pretty;
        }
        // The details pane's width, as dragging its edge sets it (test only).
        if let Some(width) = control["detailsWidth"].as_f64() {
            self.details_width = Self::clamp_details_width(width as f32, window);
        }
        for key in [
            "navPosition",
            "navExpanded",
            "coreFilter",
            "diskPage",
            "uiMotion",
            "windowMotion",
            "historyRange",
            "netUnit",
            "fontSize",
            "uiScale",
        ] {
            if let Some(value) = control.get(key) {
                self.preference(key, value.clone(), window, cx);
            }
        }
        // Any preference, through the same path as the interface's own
        // controls: `{"preference": {"diskPage": "details"}}`.
        if let Some(preferences) = control["preference"].as_object() {
            for (key, value) in preferences {
                self.preference(key, value.clone(), window, cx);
            }
        }
        if let Some(mode) = control["motion"].as_str() {
            self.preference("motion.chartMode", json!(mode), window, cx);
        }
        if let Some(language) = control["language"].as_str() {
            self.request(
                "set_language",
                json!({"language":language}),
                Some("settings"),
                window,
                cx,
            );
        }
        if let Some(page) = control["page"].as_str() {
            self.act(Action::Page(page.into()), window, cx);
        }
        // The audit page's check, which only reads: `{"audit": "run"}`.
        if control["audit"] == "run" {
            self.act(Action::Audit(audit::AuditAction::Run), window, cx);
        }
        // Selects an audit item by number, showing the items view.
        if let Some(id) = control["auditItem"].as_str() {
            self.act(
                Action::Audit(audit::AuditAction::Item(id.to_owned())),
                window,
                cx,
            );
        }
        // Device read and watch states for layout tests: refresh, a change
        // signal, or the failure and timeout views.
        if let Some(action) = control["devices"].as_str() {
            match action {
                "refresh" => self.act(Action::Devices(devices::DevicesAction::Refresh), window, cx),
                "changed" => self.devices_changed(window, cx),
                "selectSlow" => {
                    if let Some(key) = self
                        .rows
                        .iter()
                        .find(|row| boolean(&row.raw, "slow"))
                        .map(|row| row.key.clone())
                    {
                        self.act(Action::Select(key), window, cx);
                    }
                }
                "selectFirst" => {
                    if let Some(key) = self.rows.first().map(|row| row.key.clone()) {
                        self.act(Action::Select(key), window, cx);
                    }
                }
                "clear" => {
                    self.selected.remove("devices");
                    cx.notify();
                }
                "viewCategory" => self.act(
                    Action::Devices(devices::DevicesAction::SetView("category".into())),
                    window,
                    cx,
                ),
                "viewTree" => self.act(
                    Action::Devices(devices::DevicesAction::SetView("tree".into())),
                    window,
                    cx,
                ),
                "ports" => self.act(
                    Action::Devices(devices::DevicesAction::ShowPorts(true)),
                    window,
                    cx,
                ),
                "closePorts" => self.act(
                    Action::Devices(devices::DevicesAction::ShowPorts(false)),
                    window,
                    cx,
                ),
                "dropouts" => {
                    self.selected.remove("devices");
                    self.devices.ports_open = false;
                    cx.notify();
                }
                "dropoutOn" => self.act(
                    Action::Devices(devices::DevicesAction::SetDropout(true)),
                    window,
                    cx,
                ),
                "dropoutOff" => self.act(
                    Action::Devices(devices::DevicesAction::SetDropout(false)),
                    window,
                    cx,
                ),
                "vm" => {
                    self.devices.system.virtual_machine =
                        Some(crate::commands::devices::VirtualMachineView {
                            kind: crate::commands::devices::VmView::HyperV,
                            name_key: "devices.virtualMachine.hyperV".into(),
                            meaning_key: "devices.reason.virtualMachine.meaning".into(),
                            check_key: "devices.reason.virtualMachine.check".into(),
                        });
                    cx.notify();
                }
                "noVm" => {
                    self.devices.system.virtual_machine = None;
                    cx.notify();
                }
                "partialLinks" => {
                    self.devices.links = goodgood_core::devices::LinkReadStatus::Partial;
                    cx.notify();
                }
                "fail" => {
                    self.devices.failed = true;
                    self.devices.unresponsive = false;
                    self.devices.read_started = None;
                    cx.notify();
                }
                "unresponsive" => {
                    self.devices.unresponsive = true;
                    cx.notify();
                }
                _ => {}
            }
        }
        if let Some(label) = control["dumpDevices"].as_str() {
            let groups: Vec<Value> = self
                .devices
                .groups
                .iter()
                .map(|group| {
                    json!({
                        "key": group.key,
                        "name": group.name,
                        "category": devices::category_key(group.category),
                        "connection": devices::bus_key(group.bus),
                        "status": group.status.key(),
                        "problem": group.problem,
                        "slow": group.slow,
                        "software": group.software,
                        "hiddenByDefault": group.hidden_by_default,
                        "judgment": group.judgment.as_ref().map(|judgment| json!({
                            "outcome": judgment.outcome,
                            "reason": judgment.reason,
                        })),
                        "problemCodes": group.problems.iter().map(|problem| problem.code).collect::<Vec<_>>(),
                        "members": group.members.len(),
                    })
                })
                .collect();
            let system = devices::system_summary(&self.devices.system)
                .into_iter()
                .map(|section| {
                    json!({
                        "title": section.title_key,
                        "fields": section.fields.iter().map(|(key, value)| json!({
                            "key": key,
                            "missing": value.is_none(),
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect::<Vec<_>>();
            let row_list: Vec<Value> = self
                .rows
                .iter()
                .map(|row| {
                    json!({
                        "key": row.key,
                        "name": row.title,
                        "depth": row.depth,
                        "expandable": row.expandable,
                        "expanded": row.expanded,
                        "dim": row.raw["dim"].as_bool().unwrap_or(false),
                    })
                })
                .collect();
            let dropouts = self
                .data
                .get("deviceDropouts")
                .and_then(|value| {
                    serde_json::from_value::<crate::commands::devices::DropoutListView>(
                        value.clone(),
                    )
                    .ok()
                })
                .unwrap_or_default();
            println!(
                "{}",
                json!({
                    "event": "devices",
                    "label": label,
                    "loaded": self.devices.loaded,
                    "failed": self.devices.failed,
                    "unresponsive": self.devices.unresponsive,
                    "hiddenSoftware": self.devices.hidden_software(),
                    "deviceCount": self.devices.device_count(),
                    "devnodes": self.devices.devnode_count(),
                    "problemCount": self.devices.problem_count(),
                    "slowCount": self.devices.slow_count(),
                    "counts": self.devices.counts,
                    "links": self.devices.links,
                    "linksPartial": self.devices.links_partial(),
                    "virtualMachine": self.devices.system.virtual_machine,
                    "memoryModules": self.devices.system.memory_modules.len(),
                    "system": system,
                    "groups": groups,
                    "rows": self.rows.len(),
                    "rowList": row_list,
                    "view": self.devices.view,
                    "portsOpen": self.devices.ports_open,
                    "selected": self.selected.get("devices"),
                    "ports": {
                        "connectors": self.devices.ports.connectors.len(),
                        "empty": self.devices.ports.empty,
                        "unconfirmed": self.devices.ports.unconfirmed,
                    },
                    "dropouts": {
                        "total": dropouts.total,
                        "shown": dropouts.records.len(),
                    },
                    "dropoutOn": self.device_dropout_target(),
                })
            );
        }
        // A saved event log, opened without the native file dialog.
        if let Some(path) = control["logsFile"].as_str() {
            self.logs_file_open(path.into(), window, cx);
        }
        if let Some(view) = control["networkView"].as_str() {
            self.act(Action::NetworkView(view.into()), window, cx);
        }
        if let Some(section) = control["apiDebugSection"].as_str() {
            self.act(
                Action::Traffic("debugSection".into(), json!(section)),
                window,
                cx,
            );
        }
        if let Some(port) = control["trafficPort"].as_u64()
            && let Some(input) = self.forms.get("trafficPort").cloned()
        {
            input.update(cx, |state, cx| {
                state.set_value(port.to_string(), window, cx)
            });
        }
        if let Some(action) = control["traffic"].as_str() {
            if action == "select" {
                if let Some(id) = self.traffic_rows.first().and_then(|row| row["id"].as_u64()) {
                    self.act(
                        Action::Traffic("select".into(), json!({"id": id})),
                        window,
                        cx,
                    );
                }
            } else {
                let key = match action {
                    "start" | "stop" => "toggle",
                    "clear" => "clear",
                    "ca" => "ca",
                    "guide" => "guide",
                    "collapseAll" => "collapseAll",
                    "expandAll" => "expandAll",
                    _ => "",
                };
                if !key.is_empty() {
                    self.act(Action::Traffic(key.into(), Value::Null), window, cx);
                }
            }
        }
        if let Some(query) = control["query"].as_str() {
            self.query = query.into();
            self.search
                .update(cx, |s, cx| s.set_value(query.to_owned(), window, cx));
            if self.page == "logs" {
                self.logs.conditions.query = query.into();
                self.logs_recompute(cx);
            }
            self.rebuild_rows(false, cx);
        }
        if let Some(index) = control["selectRow"].as_u64()
            && let Some(row) = self.rows.get(index as usize)
        {
            self.act(Action::Select(row.key.clone()), window, cx);
        }
        if let Some(key) = control["headerMenu"].as_str() {
            // As a right press at the start of that column's header would.
            let at = self
                .header_bounds
                .borrow()
                .get(key)
                .map(|bounds| point(bounds.left() + px(16.), bounds.bottom()));
            self.process_header_menu(Some(key.into()), at, window, cx);
        }
        // What a right press on that row does; `pointer` presses on it for real.
        if let Some(index) = control["rowMenu"].as_u64() {
            self.open_row_menu(index as usize, window, cx);
        }
        // Opens the row menu of the audit item with this number.
        if let Some(id) = control["auditRowMenu"].as_str()
            && let Some(index) = self.rows.iter().position(|row| row.key == id)
        {
            self.open_row_menu(index, window, cx);
        }
        if control["dismiss"].as_bool() == Some(true) {
            self.act(Action::CloseOverlay, window, cx);
        }
        if let Some(view) = control["view"].as_str() {
            self.act(Action::View(view.into()), window, cx);
        }
        if let Some(device) = control["device"].as_str() {
            self.act(Action::Device(device.into()), window, cx);
        }
        if let Some(kind) = control["deviceKind"].as_str() {
            let device = match kind {
                "cpu" | "memory" => Some(kind.to_owned()),
                "gpu" => self.snapshot["hardware"]["gpus"][0]["info"]["id"]
                    .as_str()
                    .map(|id| format!("gpu:{id}")),
                "disk" => self.snapshot["hardware"]["disks"][0]["info"]["index"]
                    .as_u64()
                    .map(|id| format!("disk:{id}")),
                "network" => self.snapshot["hardware"]["nics"][0]["info"]["id"]
                    .as_str()
                    .map(|id| format!("nic:{id}")),
                _ => None,
            };
            if let Some(device) = device {
                self.act(Action::Device(device), window, cx);
            }
        }
        if let Some(mode) = control["cpuMode"].as_str() {
            self.act(Action::CpuMode(mode.into()), window, cx);
        }
        if !control["details"].is_null() {
            self.details_mode = DetailsMode::parse(&control["details"]);
        }
        if let Some(dialog) = control["dialog"].as_str() {
            self.open_dialog(dialog, control["args"].clone(), window, cx);
        }
        if let Some(theme) = control["theme"].as_str() {
            self.request(
                "set_theme",
                json!({"theme":theme}),
                Some("settings"),
                window,
                cx,
            );
        }
        // A passive control stands for the input it dispatches alone: it draws
        // again only what the same input from the system would, so a frame
        // trace shows what a pointer move or a wheel notch invalidates.
        if control["passive"].as_bool() != Some(true) {
            cx.notify();
        }
    }
}
