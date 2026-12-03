//! This crate contains all shared UI for the workspace.

mod activity;
mod app;
mod browser;
mod cellview;
mod chart;
mod configimport;
mod datacompare;
mod dataexport;
mod dump;
mod datepicker;
mod db;
mod dbsearch;
mod export;
mod hero;
mod import;
mod importwizard;
mod json;
mod net;
mod palette;
mod prefs;
mod plan;
mod query;
mod querylog;
mod results;
mod saved;
mod snippets;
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
