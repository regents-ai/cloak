//! GPUI Kit 1.0 cross-platform desktop shell for Regents Cloak.
//!
//! Boundary rules:
//! - Owns windows, routes, focus, selection, input drafts, presentation, accessible actions, and
//!   bounded subscriptions to `DesktopService`.
//! - Never opens custody stores, creates execution tickets, authorizes amounts independently,
//!   performs network calls from render, uses `Dialog` Enter-to-confirm, or uses `NumberInput` f64.

extern crate gpui_kit as gpui;

pub mod integration_shell;
pub mod macos_shell_bridge;
pub(crate) mod onboarding;
pub mod preferences_ui;
pub mod router;
pub(crate) mod runtime_packs;
pub mod shared_shell;
pub mod spheres;
pub mod state;
pub mod updater;
pub use shared_shell::window_frame;
mod window_menu;
pub mod workspace;

pub use spheres::chat::saved_work::request_quit;
pub use state::{
    AppSession, ChatStore, CloakSphere, FundsStore, HostReadOnlyStore, InboxStore, LocalSubTab,
    LocalWorkIntegration, PreferencesStore, ReviewSession,
};
pub use window_menu::install_window_actions;
pub use workspace::WorkspaceWindow;

#[cfg(all(
    test,
    feature = "fixture-pilot",
    feature = "pack-regents-network",
    feature = "pack-work-markets"
))]
mod workspace_journey;
