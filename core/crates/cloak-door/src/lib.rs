//! Regents Cloak localhost-only (`127.0.0.1`) dual-protocol OpenAI + Anthropic gateway.

pub mod anthropic;
pub mod error;
pub mod local_server;
pub mod server;

pub use anthropic::{AnthropicBridge, TranslatedAnthropic};
pub use error::DoorFailure;
pub use local_server::{
    DiscoveredLocalServer, LocalLoopbackClient, LocalServerError, discover_loopback_servers,
    is_loopback_url,
};
pub use server::{
    BoxFuture, DoorServer, DoorState, LoopbackUpstreamAdapter, MAX_ACTIVITY_ENTRIES,
    MAX_REQUEST_BODY_BYTES, UpstreamAdapter, build_router, verify_door_connection,
};
