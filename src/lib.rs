//! Latency tweaks for Windows 11, with an undo for every one of them.
//!
//! * `catalog/*.toml` says what each tweak changes. Add your own there.
//! * [`engine`] applies, undoes and checks tweaks.
//! * [`sys`] is the only place that touches Windows, which is what makes the rest testable.
//! * [`ui`] draws the window.

pub mod app;
pub mod backup;
pub mod catalog;
pub mod driver;
pub mod engine;
pub mod games;
pub mod hosts;
pub mod hw;
pub mod lasso;
pub mod nvidia;
pub mod power;
pub mod priority;
pub mod reg;
pub mod settings;
pub mod setup;
pub mod sys;
pub mod tasks;
pub mod timer;
pub mod ui;
pub mod update;
pub mod watch;
