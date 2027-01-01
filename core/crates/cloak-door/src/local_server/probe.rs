//! Local model discovery and health checks for both the desktop and the gateway.

use super::{
    HealthProbeInfo, classify_server_tag, is_cuda_basalt_props, parse_health_probe,
    uniform_models_owner,
};
use cloak_core::darkbloom_mcp::{
    LoopbackHttpError, LoopbackHttpLimits, LoopbackHttpResponse, loopback_http_request_raw,
};
use serde_json::Value;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const MAX_MODELS_BODY_BYTES: usize = 2 * 1024 * 1024;
const SERVER_PROBE_BUDGET: Duration = Duration::from_secs(2);
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_HEALTH_BODY_BYTES: usize = 64 * 1024;
pub const MAX_META_BODY_BYTES: usize = 512 * 1024;
const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_millis(180);
const PROBE_IO_TIMEOUT: Duration = Duration::from_millis(900);
const PROBE_READ_SLICE: Duration = Duration::from_millis(120);

pub fn response_json(resp: &LoopbackHttpResponse) -> Option<Value> {
    (200..300)
        .contains(&resp.status)
        .then(|| serde_json::from_slice(&resp.body).ok())
        .flatten()
}

/// Bounded, cancellable, zero-redirect loopback HTTP/1.1 probe shared across engine discovery
/// and managed MLX / Muse health polling.
pub struct LoopbackProbe<'a> {
    pub addr: SocketAddr,
    pub cancel: &'a AtomicBool,
    pub deadline: Instant,
    transport_dead: AtomicBool,
}

impl LoopbackProbe<'_> {
    fn with_deadline(
        addr: SocketAddr,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> LoopbackProbe<'_> {
        LoopbackProbe {
            addr,
            cancel,
            deadline,
            transport_dead: AtomicBool::new(false),
        }
    }

    pub fn discovery(addr: SocketAddr, cancel: &AtomicBool) -> LoopbackProbe<'_> {
        Self::with_deadline(addr, cancel, Instant::now() + SERVER_PROBE_BUDGET)
    }

    pub fn managed(addr: SocketAddr, cancel: &AtomicBool) -> LoopbackProbe<'_> {
        Self::with_deadline(addr, cancel, Instant::now() + PROBE_IO_TIMEOUT)
    }

    pub fn request(
        &self,
        path: &str,
        body: Option<&[u8]>,
        max_body: usize,
    ) -> Option<LoopbackHttpResponse> {
        if self.transport_dead.load(Ordering::Acquire) {
            return None;
        }
        let limits = LoopbackHttpLimits {
            max_header_bytes: MAX_HTTP_HEADER_BYTES,
            max_body_bytes: max_body,
            connect_timeout: PROBE_CONNECT_TIMEOUT,
            read_slice: PROBE_READ_SLICE,
            reject_redirects: true,
            deadline: self.deadline.min(Instant::now() + PROBE_IO_TIMEOUT),
        };
        let method = if body.is_some() { "POST" } else { "GET" };
        match loopback_http_request_raw(
            self.addr,
            method,
            path,
            &[("Accept", "application/json")],
            body.unwrap_or(&[]),
            limits,
            Some(self.cancel),
        ) {
            Ok(resp) => Some(resp),
            Err(
                LoopbackHttpError::Unreachable
                | LoopbackHttpError::Timeout
                | LoopbackHttpError::Cancelled,
            ) => {
                self.transport_dead.store(true, Ordering::Release);
                None
            }
            Err(_) => None,
        }
    }

    pub fn json(&self, path: &str, max_bytes: usize) -> Option<Value> {
        response_json(&self.request(path, None, max_bytes)?)
    }

    pub fn health(&self) -> HealthProbeInfo {
        let Some(resp) = self.request("/health", None, MAX_HEALTH_BODY_BYTES) else {
            return HealthProbeInfo::default();
        };
        parse_health_probe(
            resp.status,
            &resp.body,
            resp.server_header,
            resp.mlx_version_header,
        )
    }

    pub fn identify(&self, hint: &'static str, models: &Value) -> (&'static str, Option<Value>) {
        let Some(owner) = uniform_models_owner(models) else {
            return (hint, None);
        };
        match owner.as_str() {
            "basalt" => {
                let props = self.json("/props", MAX_META_BODY_BYTES);
                if props.as_ref().is_some_and(is_cuda_basalt_props) {
                    return ("Basalt CUDA", props);
                }
                if let Some(r) = self.json("/health/ready", MAX_HEALTH_BODY_BYTES)
                    && r["status"] == "ready"
                    && r["waiting"].is_array()
                {
                    return ("Basalt Mac", None);
                }
                ("Basalt", None)
            }
            "llamacpp" | "llama.cpp" | "llama-server" => {
                ("llama-server", self.json("/props", MAX_META_BODY_BYTES))
            }
            other => (classify_server_tag(other).unwrap_or(hint), None),
        }
    }
}
