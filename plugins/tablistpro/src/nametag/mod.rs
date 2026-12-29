//! Merged multi-line `minecraft:text_display` nametag module (replaces standalone `nametagdisplay`
//! / `UnlimitedNameTags 2.0.1` without `packetevents`).
//!
//! Scoreboard team nameplate hiding (`nametag_visibility = Visibility::Never`) is owned solely by
//! `crate::engine::TabEngine` so there is never a duplicate team or race condition.

pub mod commands;
pub mod config;
pub mod manager;
pub mod nameplates;
pub mod render;
pub mod service;
pub mod visibility;

pub use config::NameTagSettings;
pub use manager::{ManagerStats, NameTagManager, PERM_SHOW_NAMETAGS, PERM_SHOW_OWN_NAMETAG};
pub use nameplates::{ChatBubbleConfig, ChatBubbleManager};

#[cfg(test)]
mod tests;
