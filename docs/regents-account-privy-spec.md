# Optional Regents Account Connection via Privy — Protocol & Security Specification (P0)

> **Status:** Frozen P0 wire contract (`regents-ai/cloak`).  
> **Scope:** Connects **Regents Web** (`regents-ai/regents`, `@privy-io/react-auth`), **Regents iOS** (`regents-ai/ios`, `@privy-io/privy-swift`), and **Desktop Cloak** (macOS SwiftUI, Windows Tauri v2, Linux Tauri v2) via an **optional**, **QR-code + browser PKCE** device-link protocol backed by **Privy** (verified server-side via Elixir/Phoenix Privy JWKS on `regents.sh`).

---

## 1. Non-Negotiable Privacy & Custody Invariants

1. **Strictly Optional (Zero Requirement):** Cloak Local AI, Local Library, Anon Inference (`zkAPI`), BYO cloud keys (NEAR, Venice, Surplus), and local wallets work 100% with **no Regents account**.
2. **`All modes` Only (`SecurityProfile.privateCloud`):**
   - Hard-blocked in UI and fail-closed in Rust/Swift core whenever `SecurityProfile` is `localOnly` or `anonCloud`.
   - Switching to `localOnly` or `anonCloud` immediately suspends all Regents/Privy network requests and strips any account headers — zero background refresh or phone-home.
3. **Zero Privy Secrets in Desktop Binaries:**
   - Desktop Cloak NEVER embeds `PRIVY_APP_SECRET` and NEVER runs an embedded Privy WebView SDK.
   - Desktop Cloak holds only a revocable, device-bound `deviceSessionToken` sealed in **macOS Keychain (`ThisDeviceOnly`)**, **Windows DPAPI**, or **Linux Freedesktop Secret Service (`oo7`)**.
4. **Strict Custody Isolation:**
   - Linked Privy embedded wallets (`linkedEvmAddress` / `linkedWallets`) are **read-only informational display** in v1.
   - Privy credentials and tokens NEVER touch Cloak's local **Shielded Wallet** (`CSW2`), **Sealed VM `zkAPI`** (LUKS2), or **`.cloaklibrary`** encryption keys.
5. **Single-Use Expiring QR Challenges with Cryptographic Device Binding:**
   - Every QR link request generates a fresh local **Ed25519** device signing keypair, a fresh **X25519** device pairing public key (for E2EE iOS ↔ Desktop handoff), and a 32-byte **PKCE S256** verifier/challenge.
   - Challenges expire after **300 seconds (5 minutes)** and are consumed atomically on first successful `poll`.
6. **Zero-Friction iOS ↔ Desktop Pairing:**
   - Privy authenticates mutual device discovery and Ed25519/X25519 public key exchange between paired iOS and Desktop devices; actual transcripts and screenshot OCR remain end-to-end encrypted between local device keys (manual Tailscale URL pairing remains available for accountless users).

---

## 2. Frozen v1 Scopes

| Scope | Description | v1 Default |
| :--- | :--- | :---: |
| `identity:read` | Read Privy user ID (`did:privy:...`), Regents handle/display name, and linked account status | Required |
| `devices:pair` | Register Desktop Ed25519/X25519 public keys and discover user's paired Regents iOS & Web devices | Required |
| `wallets:read` | Read-only display of linked Privy embedded EVM/Solana wallet addresses (zero signing/spending authority) | Required |

> Any future write/funding scope (e.g., triggering a Privy policy-gated Base USDC transfer) MUST introduce a separate explicit scope + Privy MFA step-up and is out of scope for v1.

---

## 3. Backend REST API Contract (`https://regents.sh/api/v1/cloak/...`)

All endpoints require HTTPS (`TLS 1.2+`), `Content-Type: application/json`, and zero HTTP redirects (Desktop Cloak fails closed on 3xx redirects). Backend verifies user sessions with `@privy-io/node` + Privy JWKS (`did:privy:...`).

### 3.1 `POST /api/v1/cloak/device-link/start` (Unauthenticated Desktop → Backend)

Starts a 5-minute device-link challenge bound to the Desktop's ephemeral PKCE challenge and device public keys.

**Request:**
```json
{
  "deviceLabel": "MacBook Pro (macOS)",
  "platform": "macos",
  "cloakVersion": "0.7.3",
  "deviceSigningPubKeyB64Url": "<32-byte Ed25519 raw pubkey, base64url no-pad>",
  "deviceBoxPubKeyB64Url": "<32-byte X25519 raw pubkey, base64url no-pad>",
  "pkceChallengeS256": "<BASE64URL(SHA256(pkceVerifier))>",
  "requestedScopes": ["identity:read", "devices:pair", "wallets:read"]
}
```

**Response (`201 Created`):**
```json
{
  "linkId": "lnk_01J...",
  "shortCode": "RGT-4821",
  "qrUrl": "https://regents.sh/link?id=lnk_01J...&c=RGT-4821",
  "pollIntervalSeconds": 2,
  "expiresAtUnix": 1796615000
}
```

### 3.2 `POST /api/v1/cloak/device-link/approve` (Authenticated iOS / Web → Backend)

Called by **Regents iOS (`@privy-io/privy-swift`)** after scanning `qrUrl` or **Regents Web (`@privy-io/react-auth`)** at `https://regents.sh/link?id=...` after explicit user confirmation.

**Headers:**
- `Authorization: Bearer <Privy Access Token JWT>`

**Request:**
```json
{
  "linkId": "lnk_01J...",
  "shortCode": "RGT-4821",
  "approvedScopes": ["identity:read", "devices:pair", "wallets:read"]
}
```

**Backend Verification Requirements:**
1. Verify Privy Access Token JWT signature & `aud`/`iss`/`exp` against Privy JWKS (`@privy-io/node`).
2. Confirm `linkId` exists, matches `shortCode`, is still `pending`, and `now < expiresAtUnix`.
3. Atomically mark `linkId` as `approved` and bind it to the verified `did:privy:...` user.

**Response (`200 OK`):**
```json
{
  "approved": true,
  "deviceId": "dev_01J...",
  "deviceLabel": "MacBook Pro (macOS)"
}
```

### 3.3 `POST /api/v1/cloak/device-link/poll` (Desktop → Backend)

Polled by Desktop Cloak until `approved`, `denied`, or `expired`. Requires both `pkceVerifier` AND an Ed25519 signature over the canonical domain string `"cloak-regents-link-v1:" + linkId + ":" + pkceVerifier`.

**Request:**
```json
{
  "linkId": "lnk_01J...",
  "pkceVerifier": "<43-128 char URL-safe random string>",
  "deviceSignatureB64Url": "<64-byte Ed25519 signature, base64url no-pad>"
}
```

**Response (`200 OK` — still waiting):**
```json
{
  "status": "pending",
  "expiresAtUnix": 1796615000
}
```

**Response (`200 OK` — approved, single-use consumption):**
```json
{
  "status": "approved",
  "deviceId": "dev_01J...",
  "deviceSessionToken": "clkdev_...",
  "sessionExpiresAtUnix": 1799207000,
  "account": {
    "privyUserId": "did:privy:...",
    "handle": "founder.regents",
    "displayName": "Regents User",
    "linkedWallets": [
      {
        "chainType": "ethereum",
        "address": "0x...",
        "walletClientType": "privy",
        "readOnly": true
      }
    ],
    "linkedDevices": [
      {
        "deviceId": "dev_ios_1",
        "platform": "ios",
        "label": "iPhone",
        "boxPubKeyB64Url": "<32-byte X25519 pubkey>",
        "lastSeenAtUnix": 1796614700
      }
    ]
  }
}
```

**Response (`410 Gone` / `403 Forbidden`):**
- `{"status": "expired"}` or `{"status": "denied"}` or `{"status": "consumed"}` (replay blocked).

### 3.4 `GET /api/v1/cloak/account/summary` (Authenticated Desktop → Backend)

**Headers:**
- `Authorization: Bearer <deviceSessionToken>`

**Response (`200 OK`):** Returns the `account` object above (`privyUserId`, `handle`, `displayName`, `linkedWallets`, `linkedDevices`).

### 3.5 `POST /api/v1/cloak/device-link/revoke` (Authenticated Desktop / Web / iOS → Backend)

**Headers:**
- `Authorization: Bearer <deviceSessionToken>` (or Privy JWT + `{"deviceId": "..."}` from Web/iOS).

**Response (`200 OK`):** `{"revoked": true}`. Desktop Cloak wipes its local `deviceSessionToken` from Keychain / DPAPI / `oo7` unconditionally, even if the network revoke request fails offline.

---

## 4. Client State Machine & Formal Invariants (`formal/models/RegentsAccountLink.tla`)

1. **`NoNetworkInRestrictedProfiles`:** Zero calls to `/device-link/*` or `/account/summary` whenever `securityProfile ∈ {"localOnly", "anonCloud"}`.
2. **`NoReplayOrExpiredApproval`:** A QR `linkId` can transition to `connected` at most once and never after `expired`.
3. **`DisconnectClearsLocalToken`:** Clicking **Disconnect** always removes the local OS-sealed token regardless of network reachability.
4. **`StrictCustodyIsolation`:** Linked Privy state (`account`, `deviceSessionToken`) never reads, derives, or writes Shielded Wallet (`CSW2`), `zkAPI` VM disk, or `.cloaklibrary` keys.
