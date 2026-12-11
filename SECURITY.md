# Security Policy

## Beta, Audit & Cryptographic Eligibility Status

Regents Cloak (`v0.9.x Beta`) is public beta software and has **not** undergone an independent third-party security audit. Upstream audits of underlying circuits or SDKs do **not** automatically extend to Rust ports or Cloak's host/worker integration. Treat Cloak wallets as small working balances only and review [docs/wallet-security.md](docs/wallet-security.md) before depositing or transferring crypto.

### Dec 6, 2026 BN254 Cryptography Advisory & Experimental Setup Limits

- **BN254 release gate:** On December 6, 2026, the Ethereum Foundation advised treating BN254 as insecure against classical attackers and explicitly named RAILGUN and Privacy Pools ([advisory](https://blog.ethereum.org/2026/12/06/bn254-security-warning)). Cloak's RAILGUN v2 (`kohaku-rs`), Privacy Pools v2 (`@0xbow/privacy-pools-v2-sdk`), and pinned zkAPI (`groth16_bn254`) rails all rely on Groth16 over BN254.
- **Soundness vs. historical confidentiality:** Proof soundness (whether an invalid spend claim could pass verification) and historical anonymity (recovering deposit-withdrawal links or private witnesses) are separate properties. Tor routing, uniform snapshot sync, and artifact pinning remain necessary, but cannot repair an underlying curve assumption.
- **Eligibility & recovery:** None of Cloak's BN254 rails or the pinned `zkapi-v2-note-bound-v1` single-party development setup are marked production-hardened (`productionHardenedEligible: false`). Autonomous private funding stays fail-closed on live chains, while balance discovery, encrypted backups, reconciliation, and recovery remain unconditionally available.
- **External local inference servers:** Reaching an external OpenAI-compatible server over `127.0.0.1` (`LM Studio`, `Ollama`, `Jan`, etc.) does not by itself prove computation stays on-device (for example, LM Link or remote MCP servers can forward requests remotely). Cloak classifies external loopback servers as `externalLoopbackUnverified` separately from Cloak's owned managed runtime.

## Supported Versions

Security fixes are released for the latest signed release on [GitHub Releases](https://github.com/regents-ai/cloak/releases):

| Version | Supported |
| :--- | :--- |
| Latest `0.9.x` | Yes |
| Older releases | No |

## Reporting a Vulnerability

**Please do not report security vulnerabilities in public GitHub issues, pull requests, or forum posts.**

Report vulnerabilities privately through either of these channels:

1. **GitHub Security Advisories (preferred):** Open a private report at [github.com/regents-ai/cloak/security/advisories/new](https://github.com/regents-ai/cloak/security/advisories/new).
2. **Email:** Send details to `build@regents.sh` with `[SECURITY]` in the subject line.

Please include:
- A clear description of the vulnerability and its impact.
- Step-by-step reproduction instructions, proof-of-concept inputs, or affected file/line references.
- Your macOS version and Cloak version/build number.

We aim to acknowledge reports within 48 hours and coordinate disclosure once a fix is verified and released.

## Scope

High-priority security areas include:
- **Network & Tor isolation:** Any path that leaks user prompts, wallet traffic, or DNS outside Tor when Tor routing is active, or allows the guest VM / Pi agent sandbox to bypass Tor.
- **VM & sandbox boundaries:** Escapes from the NIC-less Linux microVM (`guest/`), App-Sandboxed inference workers (`llama-worker/`, `vmlx-worker/`), or Cloak Incognito (`127.0.0.1:8742/v1`).
- **Cryptographic verification & payments:** Flaws in NEAR Intel TDX / NVIDIA GPU attestation or E2EE, or Phala gateway attestation and receipt checks (`guest/near/`), zkAPI (`guest/pay/`), Boundless/Tempo (`guest/sender/`), Venice x402, or local wallet/chat encryption and Keychain handling (`app/`).
- **Release & update integrity:** Code signing, Sparkle EdDSA update verification, and pinned build/model hash checks (`reference/models.json`, `reference/sources.json`, `reference/near-pins.json`, `reference/phala-pins.json`).

## Verifying Releases

Every official Cloak release is Developer ID signed, notarized by Apple (`Team ID: 367G3Z7G3J`), and published with `SHA256SUMS.txt` and `checksums.json` directly on [GitHub Releases](https://github.com/regents-ai/cloak/releases/latest). When a post-quantum release signing key (`pq_release_public_key`) is enrolled, releases also publish detached FIPS 204 `ML-DSA-65` signatures (`checksums.json.mldsa65.sig` and `SHA256SUMS.txt.mldsa65.sig`) verifiable offline via the bundled `cloak verify-release` command using native Apple CryptoKit. Verification instructions are available at [regents.sh/cloak/install](https://regents.sh/cloak/install#verify-your-download) and inside the app under **Settings → Verify Release**.
