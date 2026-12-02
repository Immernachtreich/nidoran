//! This crate contains all shared UI for the workspace.

mod app;
mod browser;
mod configimport;
mod dataexport;
mod datepicker;
mod db;
mod export;
mod hero;
mod import;
mod importwizard;
mod json;
mod net;
mod palette;
mod prefs;
mod query;
mod querylog;
mod results;
mod saved;
mod schemacompare;
mod rowedit;
mod sidebar;
mod sql;
mod ssh;
mod store;
mod structure;
mod table;
mod update;
mod tableops;
#[cfg(feature = "desktop")]
mod winstate;
pub use app::App;
#[cfg(feature = "desktop")]
pub use winstate::restore_window;
pub use hero::Hero;
