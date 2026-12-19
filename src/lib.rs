//! Adamite's installer. See HANDOFF.md.

pub mod beside;
pub mod disk;
pub mod editor;
pub mod export;
mod firmware;
pub mod icons;
pub mod install;
mod interrupted;
pub mod keys;
pub mod lists;
pub mod luks;
pub mod machine;
pub mod model;
pub mod network;
pub mod pad;
pub mod progress;
pub mod recovery;
mod source;
#[cfg(feature = "gtk")]
pub mod ui;
pub mod user;
pub mod words;
