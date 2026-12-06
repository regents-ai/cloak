//! Why Tor or the Sealed VM stopped, named as the Mac's `Reason`
//! (`app/Sources/CloakControl/Status.swift`). The window says each one in words.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    /// A file Cloak needs isn't where it should be.
    PartMissing,
    /// Tor didn't connect when it started.
    TorUnavailable,
    /// Tor quit after it had connected.
    TorStopped,
    /// The Sealed VM didn't boot, or powered off on its own.
    GuestFailed,
    /// The Sealed VM booted, but its startup check didn't pass in time.
    CheckFailed,
}
