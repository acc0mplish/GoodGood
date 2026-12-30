//! Native preferences keep stable preference keys and preserve unrecognized data.
//!
//! Values change in memory at once; a background thread writes them, so a
//! preference set from the interface (the page, a sort, a pane width) never
//! waits for the disk on the UI thread. Writes keep their order, and the queue
//! is drained before the application quits (`flush`). Each write's outcome
//! goes back to the interface (`outcomes`), which says when saving starts to
//! fail.
use serde_json::Value;
use smol::channel::{Receiver, Sender};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{OnceLock, mpsc},
    time::Duration,
};
pub struct Prefs {
    path: PathBuf,
    values: BTreeMap<String, Value>,
    report: Sender<bool>,
    outcomes: Option<Receiver<bool>>,
    failing: bool,
}
impl Prefs {
    pub fn load(path: PathBuf) -> Self {
        // The values of the shared preferences file (`goodgood_app::preferences`).
        let values = goodgood_app::preferences::load(&path).unwrap_or_default();
        let (report, outcomes) = smol::channel::unbounded();
        Self {
            path,
            values,
            report,
            outcomes: Some(outcomes),
            failing: false,
        }
    }
    pub fn get<T: serde::de::DeserializeOwned>(&self, key: &str, fallback: T) -> T {
        self.values
            .get(key)
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or(fallback)
    }

    /// Every preference value in memory, for exporting the configuration.
    pub fn values(&self) -> std::collections::BTreeMap<String, Value> {
        self.values.clone()
    }

    /// Replaces every preference value in memory and on disk, keeping the
    /// window placement; earlier queued writes finish first so they cannot
    /// overwrite the replacement.
    pub fn replace(
        &mut self,
        values: std::collections::BTreeMap<String, Value>,
    ) -> std::io::Result<()> {
        if values
            .keys()
            .any(|key| !goodgood_app::preferences::valid_key(key))
        {
            return Err(std::io::Error::other("invalid preference key"));
        }
        flush(Duration::from_secs(2));
        goodgood_app::preferences::replace(&self.path, &values)?;
        self.values = values;
        Ok(())
    }
    /// Copy the old shared choice once. A stored null keeps following Windows
    /// and distinguishes a new profile from a pre-split preference file.
    pub fn initialize_window_motion(&mut self) {
        if !self.values.contains_key("motion.window") {
            self.set("motion.window", self.get::<Option<bool>>("motion.ui", None));
        }
    }
    pub fn set(&mut self, key: &str, value: impl serde::Serialize) {
        let Ok(value) = serde_json::to_value(value) else {
            return;
        };
        if !goodgood_app::preferences::valid_key(key) {
            log::warn!("native preference key rejected");
            return;
        }
        self.values.insert(key.into(), value.clone());
        let _ = writer().send(Job::Set(
            self.path.clone(),
            key.into(),
            value,
            self.report.clone(),
        ));
    }
    /// The writer's outcomes, for the interface to take once: true for each
    /// write that reached the disk, false for each that failed.
    pub fn outcomes(&mut self) -> Option<Receiver<bool>> {
        self.outcomes.take()
    }
    /// Notes a write's outcome. True when saving has just started to fail: the
    /// notice shows once, and again only after a write has succeeded meanwhile.
    pub fn record(&mut self, saved: bool) -> bool {
        let started = !saved && !self.failing;
        self.failing = !saved;
        started
    }
}

enum Job {
    Set(PathBuf, String, Value, Sender<bool>),
    Flush(mpsc::SyncSender<()>),
}

/// A file's pending changes and who to tell how writing them went.
struct Batch {
    path: PathBuf,
    entries: Vec<(String, Value)>,
    reports: Vec<Sender<bool>>,
}

/// The preference writer: each wake-up takes every queued change and writes
/// each file once.
fn writer() -> &'static mpsc::Sender<Job> {
    static WRITER: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("goodgood-preferences".into())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    let mut files: Vec<Batch> = Vec::new();
                    let mut flushed = Vec::new();
                    for job in std::iter::once(job).chain(receiver.try_iter()) {
                        match job {
                            Job::Set(path, key, value, report) => {
                                let index = match files.iter().position(|file| file.path == path) {
                                    Some(index) => index,
                                    None => {
                                        files.push(Batch {
                                            path,
                                            entries: Vec::new(),
                                            reports: Vec::new(),
                                        });
                                        files.len() - 1
                                    }
                                };
                                let file = &mut files[index];
                                file.entries.push((key, value));
                                if !file.reports.iter().any(|r| r.same_channel(&report)) {
                                    file.reports.push(report);
                                }
                            }
                            Job::Flush(done) => flushed.push(done),
                        }
                    }
                    for file in files {
                        let result = goodgood_app::preferences::set_many(&file.path, file.entries);
                        if let Err(error) = &result {
                            log::warn!(
                                "native preferences write failed: {}",
                                goodgood_core::diagnostics::failure(&error.to_string())
                            );
                        }
                        for report in file.reports {
                            let _ = report.try_send(result.is_ok());
                        }
                    }
                    for done in flushed {
                        let _ = done.send(());
                    }
                }
            })
            .expect("preference writer thread");
        sender
    })
}

/// Waits (at most `timeout`) until every preference set so far is on disk.
pub fn flush(timeout: Duration) {
    let (done, wait) = mpsc::sync_channel(1);
    if writer().send(Job::Flush(done)).is_ok() {
        let _ = wait.recv_timeout(timeout);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_motion_migrates_once_and_remains_independent_after_restart() {
        let file = path("window-motion");
        std::fs::write(
            &file,
            br#"{"values":{"motion.ui":false,"motion.chartMode":"balanced"}}"#,
        )
        .unwrap();
        let mut prefs = Prefs::load(file.clone());
        prefs.initialize_window_motion();
        assert_eq!(
            prefs.get::<Option<bool>>("motion.window", None),
            Some(false)
        );
        prefs.set("motion.ui", true);
        prefs.initialize_window_motion();
        assert_eq!(
            prefs.get::<Option<bool>>("motion.window", None),
            Some(false)
        );
        flush(Duration::from_secs(2));
        let mut restored = Prefs::load(file.clone());
        restored.initialize_window_motion();
        assert_eq!(
            restored.get::<Option<bool>>("motion.window", None),
            Some(false)
        );
        assert_eq!(restored.get::<Option<bool>>("motion.ui", None), Some(true));
        assert_eq!(
            restored.get::<String>("motion.chartMode", String::new()),
            "balanced"
        );
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_new_profile_keeps_system_window_motion_after_changing_interface_motion() {
        let file = path("window-motion-system");
        let _ = std::fs::remove_file(&file);
        let mut prefs = Prefs::load(file.clone());
        prefs.initialize_window_motion();
        prefs.set("motion.ui", false);
        flush(Duration::from_secs(2));
        let mut restored = Prefs::load(file.clone());
        restored.initialize_window_motion();
        assert!(restored.values.contains_key("motion.window"));
        assert_eq!(restored.get::<Option<bool>>("motion.window", None), None);
        restored.set("motion.window", true);
        assert_eq!(restored.get::<Option<bool>>("motion.ui", None), Some(false));
        flush(Duration::from_secs(2));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn the_containers_page_is_off_unless_a_stored_true_says_otherwise() {
        use crate::frontend::CONTAINERS_PREFERENCE as KEY;
        let file = path("containers-page");
        // Nothing stored, then every kind of value a hand-edited or damaged
        // file may hold: only a real `true` turns the page on.
        for (stored, expected) in [
            (None, false),
            (Some("true"), true),
            (Some("false"), false),
            (Some("\"true\""), false),
            (Some("1"), false),
            (Some("null"), false),
            (Some("{}"), false),
            (Some("[true]"), false),
        ] {
            let body = match stored {
                Some(value) => format!(r#"{{"values":{{"{KEY}":{value}}}}}"#),
                None => r#"{"values":{}}"#.to_owned(),
            };
            std::fs::write(&file, body).unwrap();
            let prefs = Prefs::load(file.clone());
            assert_eq!(prefs.get(KEY, false), expected, "{stored:?}");
        }
        // A file that is not JSON at all leaves the default.
        std::fs::write(&file, b"{ not json").unwrap();
        assert!(!Prefs::load(file.clone()).get(KEY, false));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn ai_access_is_off_by_default_and_survives_a_restart() {
        let file = path("ai-access");
        let _ = std::fs::remove_file(&file);
        let prefs = Prefs::load(file.clone());
        assert!(!prefs.get("aiAccess", false));
        let mut prefs = prefs;
        prefs.set("aiAccess", true);
        flush(Duration::from_secs(2));
        assert!(Prefs::load(file.clone()).get("aiAccess", false));
        // A hand-edited value that is not a boolean reads as off.
        std::fs::write(&file, br#"{"values":{"aiAccess":"true"}}"#).unwrap();
        assert!(!Prefs::load(file.clone()).get("aiAccess", false));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn ai_action_switches_are_off_by_default_and_survive_a_restart() {
        let file = path("ai-action-switches");
        let _ = std::fs::remove_file(&file);
        let mut prefs = Prefs::load(file.clone());
        assert!(!prefs.get("aiAccessProcessSettings", false));
        assert!(!prefs.get("aiAccessTerminate", false));
        prefs.set("aiAccessProcessSettings", true);
        prefs.set("aiAccessTerminate", true);
        prefs.set("aiAccessProtectedProcesses", vec!["game.exe".to_owned()]);
        flush(Duration::from_secs(2));
        let restored = Prefs::load(file.clone());
        assert!(restored.get("aiAccessProcessSettings", false));
        assert!(restored.get("aiAccessTerminate", false));
        assert_eq!(
            restored.get::<Vec<String>>("aiAccessProtectedProcesses", Vec::new()),
            vec!["game.exe".to_owned()]
        );
        // A hand-edited value that is not a boolean reads as off.
        std::fs::write(
            &file,
            br#"{"values":{"aiAccessProcessSettings":"true","aiAccessTerminate":1}}"#,
        )
        .unwrap();
        let damaged = Prefs::load(file.clone());
        assert!(!damaged.get("aiAccessProcessSettings", false));
        assert!(!damaged.get("aiAccessTerminate", false));
        std::fs::remove_file(file).unwrap();
    }

    fn path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "goodgood-native-prefs-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn replace_drops_old_values_and_wins_over_earlier_queued_writes() {
        let file = path("replace");
        let _ = std::fs::remove_file(&file);
        let mut prefs = Prefs::load(file.clone());
        prefs.set("sort", serde_json::json!({"key":"name","desc":false}));
        let next = BTreeMap::from([
            ("navPosition".into(), serde_json::json!("side")),
            ("uiScale".into(), serde_json::json!(110)),
        ]);
        prefs.replace(next.clone()).unwrap();
        assert_eq!(prefs.values(), next);
        assert_eq!(goodgood_app::preferences::load(&file).unwrap(), next);
        assert!(!prefs.values().contains_key("sort"));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn the_notice_shows_once_per_run_of_failures() {
        let mut prefs = Prefs::load(path("record"));
        assert!(prefs.record(false));
        assert!(!prefs.record(false));
        assert!(!prefs.record(true));
        assert!(!prefs.record(true));
        assert!(prefs.record(false));
    }

    #[test]
    fn write_outcomes_reach_the_interface() {
        let file = path("outcomes");
        // Malformed data is never overwritten, so the write fails.
        std::fs::write(&file, b"{broken").unwrap();
        let mut prefs = Prefs::load(file.clone());
        let outcomes = prefs.outcomes().expect("outcomes");
        assert!(prefs.outcomes().is_none());
        prefs.set(
            "tableSort.services",
            serde_json::json!({"id":"name","desc":true}),
        );
        assert_eq!(outcomes.recv_blocking(), Ok(false));
        assert_eq!(std::fs::read(&file).unwrap(), b"{broken");
        std::fs::remove_file(&file).unwrap();
        prefs.set("services.filter", "running");
        assert_eq!(outcomes.recv_blocking(), Ok(true));
        let saved = goodgood_app::preferences::load(&file).unwrap();
        assert_eq!(saved["services.filter"], "running");
        std::fs::remove_file(&file).unwrap();
    }
}
