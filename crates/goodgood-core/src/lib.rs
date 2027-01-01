//! GoodGood core: system data collection and process control for Windows.
//!
//! This crate is deliberately UI-agnostic. Everything here can later move into
//! a privileged service process and be driven over IPC without changes to the
//! data model.

#![cfg(windows)]

pub mod actions;
pub mod alerts;
pub mod app_windows;
pub mod audio;
pub mod audio_endpoints;
pub mod audit;
pub mod collector;
pub mod connections;
mod cpu;
pub mod details;
pub mod device_problems;
pub mod devices;
pub mod diagnostics;
pub mod disk_process;
pub mod disk_usage;
pub mod docker;
pub mod dump;
pub mod editors;
pub mod event_log;
pub mod file_hash;
pub mod filelock;
pub mod gpu_process;
pub mod handles;
pub mod hardware;
pub mod history;
pub mod i18n;
pub mod image_state;
pub mod inspect;
pub mod installed_apps;
pub mod meta;
pub mod net_process;
mod nt;
mod package;
mod paths;
mod pdh;
pub mod power;
pub mod privilege;
pub mod process;
pub mod query;
pub mod rules;
pub mod services;
pub mod sessions;
pub mod signatures;
pub mod smbios;
pub mod standby;
pub mod startup;
pub mod state_snapshot;
pub mod system;
pub mod text_log;
pub mod theme;
pub mod thresholds;
mod util;
pub mod watch;
mod webview;
pub mod window_pick;

pub use collector::{Collector, Snapshot};
pub use meta::MetaStore;
pub use process::ProcessRow;
pub use signatures::{Signature, SignatureStore};
pub use system::SystemStats;
pub use webview::{WebViewInfo, WebViewRole};
