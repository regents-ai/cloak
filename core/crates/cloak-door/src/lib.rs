//! Regents Cloak localhost-only (`127.0.0.1`) dual-protocol OpenAI + Anthropic gateway.

pub mod anthropic;
mod asked;
pub use asked::answer as chat_completion_answer;
pub mod chat_stream;
pub mod cloud;
pub mod colony_ws;
pub mod context_api;
pub mod cover;
pub mod decisions;
pub mod delegate_mcp;
pub mod error;
pub mod failover;
mod hold;
pub use hold::MIN_HOLD_MICRO_USD;
pub mod llama_runtime;
pub mod local_server;
pub mod openai_compat;
pub mod provider_stream;
pub mod providers;
pub mod responses;
pub mod rewrite;
pub mod sender;
pub mod server;
pub mod serving_router;
pub mod zkapi;

pub use anthropic::{AnthropicBridge, TranslatedAnthropic};
pub use chat_stream::{ChatStreamError, StreamToolCall, StreamedReply, Tokens, VeniceCost};
pub use openai_compat::{CompatTransport, DispatchOutcome, OpenAiCompatAdapter, OpenAiCompatHooks, build_pinned_direct_client, default_http_error};
pub use provider_stream::{IncrementalSseTranslator, StreamEvent, encode_openai_sse_chunk, failure_to_stream_event, stream_error_event};
pub use providers::{
    AKASHML_API_BASE, AkashMlHooks, BOUNDLESS_KEY_API_BASE, BoundlessKeyHooks,
    BoundlessX402Client, BoundlessX402Outcome, CHUTES_API_BASE, CHUTES_STANDARD_HTTPS_WARNING,
    CHUTES_WINDOWS_UNSUPPORTED_NOTE, ChutesStandardHttpsHooks, DEEPINFRA_API_BASE,
    DOLPHIN_API_BASE, DOLPHIN_DEFAULT_MODEL, DOLPHIN_METRICS_MODELS_URL, DOLPHIN_METRICS_STATS_URL,
    DeepInfraHooks, DolphinHooks, DolphinModelMetric, DolphinPoolStats, ENGY_API_BASE, EngyHooks,
    FIREWORKS_CONSOLE_URL, FIREWORKS_DEFAULT_MODEL, FIREWORKS_DEFAULT_US_MODEL,
    FIREWORKS_GLOBAL_API_BASE, FIREWORKS_TRUST_CENTER_URL, FIREWORKS_US_API_BASE,
    FIREWORKS_ZDR_POLICY_URL, FireworksHooks, FireworksResidency,
    LUTHEOS_API_BASE, LUTHEOS_DEFAULT_MODEL, LUTHEOS_DOCS_URL, LUTHEOS_PRIVACY_URL,
    LUTHEOS_PUBLIC_MODELS_URL, LUTHEOS_SIGN_IN_URL, LutheosHooks,
    MALIBU_API_BASE, MALIBU_DEFAULT_MODEL, MalibuHooks, preflight_gray_chat_body,
    preflight_malibu_chat_model,
    MORPH_API_BASE, MORPH_DASHBOARD_URL, MORPH_DEFAULT_MODEL, MORPH_DOCS_URL,
    MORPH_PRIVILEGED_ACCESS_URL, MORPH_PUBLIC_MODELS_URL, MorphHooks,
    OPENROUTER_API_BASE, OPENROUTER_AUTH_URL, OpenRouterHooks, OpenRouterPkceSession,
    OpenRouterZdrStatus, PearlHooks, PreparedCompatRequest, PrimeHooks, ReviewedBoundlessQuote,
    TOPLOC_UNVERIFIED_NOTE, boundless_base_network, compat_complete, compat_list_models,
    compat_postprocess, compat_postprocess_with_evidence, compat_prepare_request, compat_stream,
    compat_stream_preflighted,
    ensure_prompt_cache_prefix_stable, exchange_and_inspect_pkce_key, extract_toploc_evidence,
    normalize_boundless_x402_body, parse_dolphin_models_metrics, parse_dolphin_pool_stats,
    parse_openrouter_key_info,
};
pub use serving_router::{
    AdaptiveConcurrencyController, RouteSelection, ServingRouter, ThermalLevel, WorkerDescriptor,
    WorkerKind, WorkerState, prefix_affinity_key,
};
pub use cloud::{
    CloudRouteSettings, CompositeUpstreamAdapter, DEFAULT_NEAR_MODEL, NEAR_KEY_WORDS, NearAskStop,
    NearAttestationProof, NearCompletionResult, NearResponseSignature, NearRoute,
    NearSidecarClient, NearSignatureBlock, NearSigner, NearStreamFinal, NearStreamHandle, DEFAULT_PHALA_MODEL, PHALA_KEY_WORDS, PhalaAskStop,
    PhalaCompletionResult, PhalaProof, PhalaReceipt, PhalaUpstream, SURPLUS_WALLET_WORDS, SurplusClient,
    SurplusCompletionResult, SurplusGuardReader, SurplusGuardWriter, SurplusStreamHandle, VENICE_KEY_WORDS,
    VENICE_WALLET_WORDS, VeniceCatalogModel, VeniceClient, VeniceDispatchCheck,
    VeniceKeyCreditBalance, VeniceModelRateLimit, VeniceModelsResult, VenicePrivacyTier, cloak_stopped,
    locate_handoff_sidecar, locate_near_sidecar, locate_sender_sidecar, parse_near_ask_answer, parse_near_check_answer,
    parse_near_models_answer, parse_phala_ask_answer, parse_phala_check_answer, parse_phala_models_answer,
    parse_venice_text_catalog, shutdown_near_helper, validate_venice_model_admission,
};
pub use context_api::{
    ContextBackend, ContextDraftRequest, ContextDraftResult, ContextMemorySnapshot,
    ContextPermissionDecision, ContextPermissionPrompt, ContextSearchHit,
};
pub use cover::{
    CoverEntry, CoverLog, CoverLogClear, cover_fetch_wait, cover_idle_wait, fetch_cover_page,
    pick_cover_page, pick_cover_pages,
};
pub use decisions::{
    DecisionEngine, DecisionRequest, DecisionResponse, McpSemanticAssessment,
    PrivacyShieldV2Assessment, SmartRouteDecision, SystemOneResponse,
};
pub use delegate_mcp::{
    DelegateTarget, PreparedDelegation, parse_delegation_response, prepare_delegation,
};
pub use error::DoorFailure;
pub use failover::{
    CancellationStage, ModelCooldownSnapshot, NormalizedRoutingOutcome, ProviderCooldownSnapshot,
    ProviderHealth, RoutingOutcomeKind, classify_routing_outcome, select_auto_routes,
};
pub use llama_runtime::{
    ChatTemplate, LlamaRuntimeError, ManagedLlamaConfig, ManagedLlamaRuntime, ManagedLlamaStatus,
    build_llama_server_args, locate_llama_server,
};
pub use local_server::{
    ApprovedDeviceScope, CloakMeshClient, DiscoveredLocalServer, EvidenceSource, ExecutionLocality,
    ExecutionRequirements, ExposureScope, InputModality, LocalLoopbackClient, LocalServerError,
    MeshPeerConfig, MeshPeerRegistry, NetworkExposureGuard, PeerAuthority, RemoteExecutionClass,
    RequirementMode, TargetEvidence, TargetRejection, TargetSelectionDecision,
    apply_llama_server_props_metadata, apply_lm_studio_v0_metadata, apply_ollama_show_metadata,
    canonicalize_loopback_to_numeric, check_external_capability_guard,
    classify_discovered_model_capabilities, discover_loopback_servers,
    discover_loopback_servers_with_custom, early_health_status, evaluate_target_candidates,
    external_loopback_locality_note, extract_execution_requirements, is_discovered_server_ready,
    is_loopback_url, is_numeric_loopback_url, parse_health_probe, parse_semver_triple,
    parse_target_evidence_from_models_list, verify_strict_model_echo,
};
pub use responses::{ResponsesBridge, TranslatedResponses};
pub use rewrite::RewriteStop;
pub use sender::{
    ArcBalanceSnapshot, ArcTransferReceipt, BoundlessWithdrawReceipt, CircleCctpAttestation,
    CircleCctpBurnReceipt, CircleCctpMintReceipt, CircleGatewayDepositReceipt,
    CircleGatewayEstimate, CircleGatewayStatus, CircleGatewayTransferReceipt,
    SENDER_FRAME_ANSWER, SENDER_FRAME_HEAD, SENDER_FRAME_KEEP, SENDER_FRAME_KEPT,
    SENDER_FRAME_PIECE, SENDER_FRAME_REQUEST, SENDER_FRAME_TURN, SENDER_IO_TIMEOUT,
    SENDER_MAX_FRAME_BYTES, SenderSidecarClient, SenderStreamOpener, SurplusPaymentNonceStatus,
    TempoWalletSnapshot, ValidatedBridgeExecution, VeniceOnChainTokens, VeniceStop, VeniceStopKind,
    VeniceTopUp, VeniceWalletBalance, exchange_sender_frames, fresh_64_hex_identity,
    is_nonzero_evm_address, is_tx_hash, read_wire_frame, recommended_cctp_max_fee,
    recommended_gateway_max_fee, write_wire_frame,
};
pub use server::{
    BoundlessApprovalChoice, BoundlessReview, BoundlessReviewStep, BoundlessTaskSession,
    BoxFuture, DoorRoutingEvent, DoorRoutingOutcome, DoorServer, DoorState, DoorTransportKind,
    GuestDoor, GuestLine, LiveParanoidReadiness, LoopbackUpstreamAdapter, MAX_ACTIVITY_ENTRIES,
    MAX_REQUEST_BODY_BYTES, Reworder, SkippedRouteAttempt, UpstreamAdapter, build_router,
    effective_transport_for_route, verify_door_connection,
};
pub use zkapi::{
    PAY_FRAME_ANSWER, PAY_FRAME_HELD, PAY_MAX_FRAME_BYTES, PAY_VSOCK_PORT, PayAnswerPayload,
    PayAsk, PayCallPayload, PayConnection, PayEvent, PayFrameClient, PayHeldEvent, PayPress,
    PayQuote, PayRequestPayload, PayRoute, PayStream, PayStreamOpener, PayViewPayload,
    WithdrawalFeeEstimate, ZkApiClient, ZkApiState, ZkApiWallet, press_stop_words,
    quote_went_stale, read_pay_frame, read_stop_words, write_pay_frame,
};
