# cloak-near

Slices 1 to 3 of Cloak's NEAR mode: the check of NEAR AI Cloud's hardware
proof, its Intel quotes and Intel Trust Authority's verdict on its GPUs,
made before anything is sent, and the chat requests that follow a passed
check, encrypted to the model key the check established. It also serves
a second service, Phala's private inference gateway (see "Phala"). It holds
no account: the caller gives the key for each request. `cloak-near`, the
helper the Mac app starts for NEAR and Phala, runs it one line at a time (see
"The helper"). app/build.sh builds the helper, puts it in the app at
`Contents/Resources/near/cloak-near` and pins it in the app's manifest; the
app checks that pin before each start of it. The crate is not part of the
guest image.

- `fetch_report` opens one TLS connection to `cloud-api.near.ai` on the
  caller's route (see "Routes"), with ordinary certificate checks against
  Mozilla's roots. It records the SHA-256 of the gateway certificate's
  SubjectPublicKeyInfo, and on that connection asks for one model's
  attestation report with a fresh 32-byte nonce, no Authorization header,
  `x-no-aliasing: true` and an uncompressed body of at most 4 MiB (about
  245 KB an instance on 19 November).
- `fetch_collateral` fetches, on the caller's route, the Intel collateral
  the report's quotes need, straight from Intel's servers
  (`api.trustedservices.intel.com` and `certificates.trustedservices.intel.com`).
- `fetch_ita_tokens` asks NEAR's gateway, with no account key and under
  the report's nonce, for the tokens Intel Trust Authority signs on the
  gateway's quote and on one of the model's servers' GPUs
  (`/v1/attestation/ita-token`, `signing_algo=ed25519`,
  `include_tls_fingerprint=true`). `fetch_ita_keys` fetches the keys Intel
  signs them with from `portal.trustauthority.intel.com/certs`, a host
  pinned in the code: neither the tokens' `jku` nor NEAR's `jwks_url` is
  followed. Both use ordinary certificate checks.
- `verify_intel` is pure: report bytes, nonce, the key hash seen, the model
  name, the collateral, the pins and `now` in; an `IntelProof` or one
  `Refusal` out.
- `verify_gpu` is pure: NEAR's answer of Intel's tokens, the nonce, the
  model name, the `IntelProof`, Intel's key list, the pins and `now` in; a
  `GpuProof` or one `Refusal` out.
- `check` gives a proof that passed and sends nothing to the chat
  endpoint: one taken from `Kept` if it passed for the same model no
  longer ago than the proof age the caller gives with the call (see "Proof
  age" below), or else a new one: a report is fetched under a fresh nonce;
  Intel's collateral is reused from `Kept` or fetched; the Intel quotes
  are verified; Intel Trust Authority's tokens are fetched from NEAR under
  the same nonce; Intel's keys are reused from `Kept` or fetched; and the
  GPU side is verified. There is no way to skip the GPU.
- `ask` sends one chat request, and is the only way to send one. In one
  call and in this order: the request is checked; `check` gives a proof
  that passed; and only then, holding a `Proof` with both halves, is the
  request sent. A step that fails before sending ends the call with its
  `Stop` and nothing is sent; `Stop::sent` says whether the request may
  have reached NEAR. NEAR's gateway and Intel's servers each go through a
  route of the caller's (`Routes`).

## Routes

Each of the two routes, to NEAR's gateway and to Intel's servers, is one
of:

- **Tor** (`Route::Tor`): through Tor's SOCKS5 port, at a TCP address or
  at a socket file (`SocksAddr`; the Mac app's tor listens on a socket
  file), names resolved by Tor, with a SOCKS user name of the caller's,
  so that each route has a
  circuit of its own. NEAR and Intel see a Tor exit's address. When a
  connection cannot be made (the SOCKS step or the TLS handshake fails,
  before any byte of a request is written), it is made again on a new
  circuit, asked for by the caller's user name with the attempt's number
  appended (`abc-2`, then `abc-3`), three attempts at most; then the last
  failure stops the call. Each new connection starts again from the
  caller's own user name, so a circuit that failed is tried first again.
- **Direct** (`Route::Direct`): an ordinary connection to the host on port
  443, its name looked up by the Mac's system, each address it has tried
  in turn. NEAR and Intel see the Mac's internet address. One attempt:
  there is no other path to try.

Either way the same timeouts, certificate checks, key pin and HTTP follow.
No request is sent twice: a connection is tried again only before any byte
of a request is written on it, and a request once written, the chat request
included, is never tried again. One answer is asked for again: NEAR's
answer of Intel Trust Authority's tokens, when NEAR answers 502 (its own
call to Intel failed), up to three asks in all under the same nonce; no
other status is.

## What `verify_intel` checks

For the gateway and for every model entry:

- the Intel TDX quote, with `dcap-qvl` (pure-Rust crypto): Intel's
  certificate chains, revocation lists, the quoting enclave, the quote's
  signature, and all collateral in date at `now`;
- Intel's verdict on the platform and its quoting enclave is `UpToDate`,
  nothing older. NEAR's servers are multi-socket platforms whose
  certificates say they can add sockets, have their keys cached by Intel's
  registration service and run with SMT on; those three are accepted;
- not in debug mode (and the other TD attributes dcap-qvl refuses);
- the report data in the verified quote is SHA-256 of the server's Ed25519
  key and its TLS key's fingerprint, then our nonce. For the gateway the TLS
  key is the one seen on our connection, and the fingerprint it names must
  be that one too;
- the nonce sent back is ours;
- the event log replays to the quoted RTMR3, and MRCONFIGID is 01, the
  SHA-256 of the exact compose file, then 15 zero bytes;
- for the gateway: MRTD, RTMR0-2, MRCONFIGID and the RTMR3 events `app-id`,
  `key-provider`, `mr-kms` and `os-image-hash` equal one accepted gateway
  set in `reference/near-pins.json`, every value alike;
- for a model server: the same, but in place of MRCONFIGID, the SHA-256 of
  its compose file with its host's label dropped. Every model server's
  compose file names its host, `INSTANCE_LABEL=gpu04` on one and
  `INSTANCE_LABEL=gpu23` on another, so the whole file's hash would refuse
  every server NEAR adds. The label must appear exactly once, followed by
  one to four ASCII digits, or the server is refused; only those digits
  are dropped, from the exact text MRCONFIGID binds, so anything else in
  or after the label, or anywhere in the file, still has to match. A
  compose file with another telemetry address is another set.

And for the model list: it is not empty, every entry names the requested
model, every entry's `signing_public_key` is the `signing_address` its quote
binds, every entry holds the same key, and every instance id, read from
RTMR3, appears once.

Anything missing or malformed is refused.

## What `verify_gpu` checks

NEAR's answer holds the gateway's token and, for the model asked, one
token on one model server's GPUs. Both come from one request NEAR's gateway
makes to Intel on its own account: it takes a nonce from Intel (`val`,
`iat` and Intel's signature over them), makes a quote whose report data is
SHA-512 of that nonce and its runtime data, which holds our nonce, asks one
of the model's servers for its GPU evidence under SHA-256 of Intel's nonce,
and has Intel appraise the quote alone and the quote with the GPU evidence.

Every token must:

- name, in its header, `PS384` and a key Intel's key list holds as an RSA
  key for PS384, and its signature must verify with that key (ring);
- have `iss` equal to `https://portal.trustauthority.intel.com`;
- be valid at `now`: `nbf` and `iat` not after it, `exp` after it, with no
  leeway.

In each token, the TDX half (Intel's appraisal of the gateway's quote)
must have:

- Intel's nonce issued no later than the token and less than five minutes
  before `now`;
- report data equal to SHA-512 of Intel's nonce (`val`, then `iat`) and the
  gateway's runtime data, rebuilt here as compact JSON from the gateway key
  and TLS key the Intel check established and our nonce:
  `{"signing_algo":"ed25519","signing_address":…,"caller_nonce":…,"tls_cert_fingerprint":…}`;
- MRTD, RTMR0-2 and MRCONFIGID equal to one pinned gateway set. RTMR3 and
  its events are not compared: no event log goes to Intel, and each gateway
  machine's RTMR3 differs;
- Intel's verdict `attester_tcb_status` equal to `UpToDate`, and
  `tdx_is_debuggable` false.

There must be exactly one model token, labelled with the model asked, and
its GPU half must have `x-nvidia-ver` equal to `3.0`, the same Intel nonce
as its TDX half, `eat_nonce` equal to SHA-256 of that nonce, Intel's
verdict `x-nvidia-overall-att-result` true, and at least one GPU. Each GPU
must have:

- `eat_nonce` equal to SHA-256 of Intel's nonce;
- `measres` equal to `success`, `secboot` true and `dbgstat` `disabled`;
- `true` for `x-nvidia-gpu-arch-check`,
  `x-nvidia-gpu-attestation-report-cert-chain-fwid-match`,
  `x-nvidia-gpu-attestation-report-parsed`,
  `x-nvidia-gpu-attestation-report-nonce-match`,
  `x-nvidia-gpu-attestation-report-signature-verified`,
  `x-nvidia-gpu-driver-rim-fetched`, `x-nvidia-gpu-driver-rim-schema-validated`,
  `x-nvidia-gpu-driver-rim-signature-verified`,
  `x-nvidia-gpu-driver-rim-version-match`,
  `x-nvidia-gpu-driver-rim-measurements-available`,
  `x-nvidia-gpu-vbios-rim-fetched`, `x-nvidia-gpu-vbios-rim-schema-validated`,
  `x-nvidia-gpu-vbios-rim-signature-verified`,
  `x-nvidia-gpu-vbios-rim-version-match`,
  `x-nvidia-gpu-vbios-rim-measurements-available` and
  `x-nvidia-gpu-vbios-index-no-conflict`;
- for each of its attestation report's, driver's and firmware's
  certificate chains: `x-nvidia-cert-status` `valid`,
  `x-nvidia-cert-ocsp-status` `good`, and the OCSP answer valid and for the
  nonce asked.

The GPU claims are NVIDIA's appraisal policy (`NVGPURemotePolicyExample.json`
in github.com/NVIDIA/nvtrust), with secure boot and debugging added; in
this version of the claims the policy's three certificate claims are the
chain objects. All were present on every GPU on 19 November.
`x-nvidia-attestation-warning` (empty on every GPU seen), the TDX half's
`cvm_compliance_status` (`not_provided`: NEAR asks for no policy) and the
per-GPU `hwmodel`, driver and firmware versions are not read. Anything
missing, malformed or false is refused.

## What the GPU verdict rests on

- **Intel Trust Authority's signature and its key list.** The key list is
  trusted because it comes over TLS, with Mozilla's roots, from Intel's
  host; the certificate chain in the list (`x5c`) is not checked. On 19
  November the list held one RSA-3072 key, listed for PS384 and RS256.
- **Intel's verifier for NVIDIA GPUs** (each GPU's claims are issued by
  `LOCAL_GPU_VERIFIER`), which checks the GPUs' evidence against NVIDIA's
  certificates and reference values, and NVIDIA's revocation answers as
  that verifier saw them. Cloak does not see the GPU evidence itself.
- **The tie to our nonce.** Our nonce is in the gateway's runtime data, which
  a pinned gateway's quote commits to together with Intel's nonce; the GPU
  evidence was made under SHA-256 of the same Intel nonce. All of these are
  values in Intel's signed token, and every hash is recomputed here; NEAR's
  word is not taken for any link.
- **Freshness.** The GPU evidence was made after Intel issued its nonce,
  which must be less than five minutes old at `now`, by Cloak's clock
  against Intel's date. The GPU evidence may be older than our nonce: the
  gateway's quote, made after our nonce, can name an Intel nonce issued up
  to five minutes before, so one server's evidence could serve several
  requests in that time. How long Intel itself accepts its nonces is not
  documented. All of this holds at the moment the proof passes. A request
  sent under a kept proof (see "Proof age") goes on hardware checked up to
  the proof age before, up to an hour, not at the moment of sending:
  nothing about Intel's tokens, the five minutes included, is looked at
  again.

## The chat request

- **The connection.** A new TLS connection on the route to NEAR, with the
  ordinary certificate checks against Mozilla's roots, and accepted only if
  the SHA-256 of its certificate key equals the one seen when the report was
  fetched, the key the gateway's quote is tied to (for a kept proof, the
  report that proof was checked on). The comparison is made after the
  handshake and before any byte of the request is written. The request is
  written once; a connection that cannot be made is tried again through
  Tor before that (see "Routes"), and another certificate key is not. When
  it still cannot be made, the request stops (`Stop::Connect`) with no
  byte of it written.
- **Kept between requests.** `Kept` holds Intel's collateral and Intel
  Trust Authority's key list. The caller chooses their age, at most a day.
  The collateral is fetched again when older, or when a report names a
  platform family it does not cover; the key list when older, or when a
  token names a key it does not hold (about 12 KB on 19 November). Intel's
  tokens are never kept: each proof check fetches its own, for its own
  nonce.
- **Proof age.** `Kept` also holds, for each model, the proof of the last
  check made for it, when that check passed under a proof age above zero,
  with the gateway TLS key hash it was checked with and the second it
  passed. The caller gives the proof age with each call to `ask` or
  `check`, at most an hour; a longer one is refused before anything is
  fetched. Zero, the probe's default, uses and keeps no proof: every
  request fetches and checks its own. Within the proof age, a request for
  that model fetches and checks nothing and goes straight to sending under
  the kept proof, pinned to the TLS key it was checked with and sealed for
  the model key it checked. The limit: with a kept proof, the hardware was
  checked up to the proof age before, not at the moment of sending. A
  proof older than the call's proof age is not used, nor one whose second
  is after the clock's (the clock went back), and a proof kept for one
  model is never used for another. A new check takes the place of the
  model's kept proof, by its own proof when it passes and by nothing when
  it fails, so a proof is never used after a later check for the model
  failed. When the gateway shows another TLS key, or the reply does not
  open, the model's proof is forgotten and the next request checks afresh;
  nothing is tried again within the request. `Answered` says when the
  proof it was sent under passed.
- **The request.** `POST /v1/chat/completions` with the key as a Bearer
  token, `X-Signing-Algo: ed25519`, `X-Client-Pub-Key`, `X-Model-Pub-Key`
  (the key the proof checked), `X-Encryption-Version: 4`,
  `x-no-aliasing: true` and `Accept-Encoding: identity`. Replies are not streamed: a request with
  `stream: true` is refused.
- **The key.** It is used only in the Authorization header. It is never
  kept or logged, and if NEAR's answer quotes it back, it is replaced in the
  whole answer before the answer's start goes into a `Stop`, so no part of
  it is left where the start is cut.
- **Reply identity.** A fresh Ed25519 public key identifies each request.
  The client also uses a fresh request nonce and X25519 ephemeral key.

## What is encrypted

The v4 request seals the whole normalized chat JSON, including messages,
roles, tools, and generation settings. The outer body carries the model,
`stream: false`, and `encrypted_request`. An X25519 exchange with the
attested model key supplies the shared secret. HKDF-SHA256 and
XChaCha20-Poly1305 protect the padded request. The envelope authenticates
the reply public key, endpoint, model and stream flag, and includes a
timestamp and unique request nonce for the proxy's replay check.

The model derives a reply key from the request secret and a fresh response
salt. Cloak accepts the complete authenticated JSON in `encrypted_response`
and ignores outer routing and billing fields. If it verifies a receipt, it
uses the authenticated reply's ID and checks the signature over the exact
encrypted request and response bytes.

Cloak still limits the helper to non-streaming chat and function tools.
Failed requests or replies stop without a protocol downgrade.

## What NEAR's gateway still sees

- the account and its API key;
- the model, stream flag, model public key and client public key;
- the padded message sizes and timing;
- the response ID, model and the routing and usage fields the proxy
  exposes for billing;
- the Tor exit's address or the Mac's internet address on the direct route.

## What Intel sees

From Cloak: the Tor exit's address (on the direct route, the Mac's
internet address) and the timing of each collateral fetch and each fetch
of the key list. From NEAR's gateway, for each
proof check: the gateway's quote and runtime data (our nonce, the gateway's
key and TLS key fingerprint) and one model server's GPU evidence. A request
sent under a kept proof causes none. Never the prompt, the reply or the
account key. Intel Trust Authority is an online dependency through NEAR:
when NEAR cannot get a token, no proof passes and nothing is sent, unless
a proof for the model is kept within its age.

## What it does not check

- **Which model server the GPUs are in.** NEAR's gateway picks one of the
  model's servers and passes only its GPU evidence to Intel. The GPU token
  carries the gateway's quote, not that server's, so nothing ties the GPUs
  to any of the report's instances, or to the machine whose quote holds
  the model key. The model label beside the token is NEAR's, outside
  Intel's signature, and how many GPUs there are is not compared with the
  report. Each GPU's `ueid` in Intel's token was its device certificate's
  serial number in the report's GPU evidence for the one `Qwen/Qwen3.8-27B`
  server on 19 November, so the GPUs could be matched to an instance's
  evidence; that evidence is outside the instance's quote, so the match
  would rest on NEAR's word, and it is not made.
- **The model's other servers.** One server's GPUs are appraised for each
  proof check. On 19 November `z-ai/glm-5.3-flash` had three servers in its
  report and one token on eight GPUs; `Qwen/Qwen3.8-27B` had one server and
  one token on eight GPUs.
- **That the GPUs and any Intel quote are one machine.** The GPUs, the
  gateway's quote and the model servers' quotes share only nonces.
- **The GPUs' firmware and driver against values of Cloak's own.** Intel's
  verifier compares them with NVIDIA's reference values and says whether
  they match; Cloak trusts that verdict, signed by a key Intel publishes.
- **The gateway's RTMR3 events in the token.** The gateway the token
  appraised has pinned firmware, kernel and compose file, but its
  `app-id`, `key-provider`, `mr-kms` and `os-image-hash` are not checked
  there (they are, in the report's quote).
- **The model workload.** A measured launcher fetches the model and its
  server after boot; they are not in the hardware measurement, and the
  launcher's own record (`compose_manager_attestation`) is not checked.
- **Where the images came from.** The pins are what NEAR's servers presented
  on 19 November 2026; NEAR publishes no signed list of expected values, and
  no container signatures are checked.
- **Streaming.** Cloak requests complete replies. The protocol can
  authenticate streamed chunks and their terminal events, which this
  helper does not use.
- Also not checked: the OHTTP key's signature (Cloak will not use OHTTP), and
  NEAR's key service, which decides which machines get the model's key.

## Known and not solved

- **NVIDIA's own service refuses most Tor exits.** The GPU check first
  posted each server's evidence to NVIDIA's attestation service
  (`nras.attestation.nvidia.com`). On 19 November, through a tor started
  for the purpose, it answered 403 Forbidden (a "Your client does not have
  permission to get URL" page, before any check of the evidence) on 7 of 8
  circuits, to the evidence post and to its public key list alike. That
  route is gone; the GPU verdict now comes from Intel Trust Authority
  through NEAR.
- **Intel's hosts are often out of reach through Tor.** On 19 November
  many exits could not connect to Intel at all (Tor's SOCKS answer 4, host
  unreachable, with no answer from Intel):
  `portal.trustauthority.intel.com` on 9 of 13 circuits tried for it
  alone, `certificates.trustedservices.intel.com` on 4 of 4, and
  `api.trustedservices.intel.com` in 1 of 8 probe runs.
  Intel did not refuse any connection that reached it, and in every probe
  run whose collateral came, the key list came on the same circuit. Later
  that day, on ten separate circuits each, Intel's three hosts answered 10
  of 10. A connection that cannot be made is now tried on up to three
  circuits (see "Routes"); how often a check still stops this way has not
  been measured with this build.
- **NEAR's call to Intel fails at times.** NEAR's gateway answered 502
  (`ITA upstream error: ITA transport error`) to 2 of 8 token requests for
  `z-ai/glm-5.3-flash` on 19 November; all 5 for `Qwen/Qwen3.8-27B` were
  answered. A 502 is now asked again, up to three asks in all.
- **A second `Qwen/Qwen3.8-27B` server is not pinned.** On 19 November a
  report for `Qwen/Qwen3.8-27B` listed a new server (label `gpu04`) whose
  compose file differs from the pinned `gpu23` one in its label and its
  telemetry address. The only saved report with it has no fetch time, so
  it was not checked and not pinned: until it is, a report that lists that
  server is refused, naming its compose hash without the label.

## Dependencies

Each already in the tree through another crate; two are direct, both
permissively licensed and pinned by Cargo.lock: `ring` 0.17.14 (Apache-2.0
AND ISC), for PS384, and `base64` 0.23.1 (MIT OR Apache-2.0), for Intel's
tokens. No dependency was added for Intel Trust Authority.

For Phala, `k256` 0.14.0 and `sha3` 0.12.0 (both MIT OR Apache-2.0, with
`keccak` 0.2.2 and `sponge-cursor` 0.1.0 under them) recover the secp256k1
signatures, over Keccak-256, of the chain behind Phala's receipt key.

## Pins

`reference/near-pins.json` says how they were obtained. When NEAR deploys a
new gateway or model image, its servers stop matching and every check is
refused until the pins are updated from a reviewed live report. On 19
November one model (`z-ai/glm-5.3-flash`) ran on three measured
configurations (two OS images, three compose files), and one machine served
two models, so the model sets are a list not tied to a model. A model set
pins the compose file without its host's label, so a new server whose
compose file differs from a pinned one only in the label's digits passes;
the gateway set pins the whole compose file through MRCONFIGID.

`reference/phala-pins.json` holds Phala's: `repo_url`, the source the
gateway must declare; `kms_roots`, the key-service roots its receipt keys
may come from (compressed secp256k1, hex); and `gateway`, the measurement
sets it may run as (MRTD, RTMR0-2, app-id, key-provider, mr-kms,
os-image-hash). The compose file is not pinned, so a new gateway release
with the same measured OS and app passes. Every value was read from the live
report of 11 December 2026 kept in `tests/fixtures/phala`, which passes the
whole check against them.

## The helper

`cloak-near` (`src/bin/cloak-near.rs`, its lines in `src/helper.rs`) is
the helper the Mac app starts for NEAR and Phala. It runs on the Mac, not in
the guest, and takes no arguments: the account key never goes on its
command line. It reads one request a line on standard input, each one JSON
object, and writes one answer a line on standard output for each, in
order. It takes one line at a time: the next is read once the last is
answered, so an `ask` holds the lines after it until NEAR replies (up to
five minutes) or it stops. It ends when standard input closes. Nothing
else goes to standard output; standard error gets only a failure to read
or write those two, never the key, a message or a reply.

One `Kept` lasts as long as the helper: Intel's collateral and keys for an
hour, and a proof kept by one line can serve a later one (see "Proof
age"). The pins are compiled in from `reference/near-pins.json` and
`reference/phala-pins.json`, as the probe's are.

### Requests

Every field is required, and any other field is refused.

- `request`: `check` or `ask` (Phala's lines are under "Phala").
- `model`: the model's name on NEAR AI Cloud.
- `route`: `{"via":"direct"}` or
  `{"via":"tor","socket":PATH,"service_identity":NAME,"intel_identity":NAME}`.
  **Direct** is an ordinary connection from the Mac: the service and Intel
  see the Mac's internet address. **Tor** goes through tor's SOCKS port at
  the socket file PATH, the service's connections (NEAR's or Phala's) under
  the SOCKS user name `service_identity` and Intel's under
  `intel_identity`, so each has a circuit of its own (the SOCKS password is
  always `cloak`).
- `proof_age`: seconds, at most 3600. A proof kept for the model that
  passed no longer ago than this is used; 0 uses and keeps none.
- For `ask` only: `key`, the account key, and `body`, the OpenAI-shaped
  chat request, a JSON object for the same model, not streamed.

A `check` runs `check`: it finds a kept proof within the proof age, or
fetches and checks a new one, and sends nothing to the chat endpoint. It
needs no key, so the app can run it before the person types. An `ask`
runs `ask`: the same check, then the request.

    {"request":"check","model":"Qwen/Qwen3.8-27B","route":{"via":"tor","socket":"/var/folders/xy/abc123/T/cloak-tor.Ab12Cd/socks","service_identity":"5f0c9a1e","intel_identity":"b7d24e60"},"proof_age":600}
    {"request":"ask","model":"Qwen/Qwen3.8-27B","route":{"via":"direct"},"proof_age":600,"key":"sk-example","body":{"model":"Qwen/Qwen3.8-27B","messages":[{"role":"user","content":"ping"}]}}

### Answers

Every answer has `answer` and `sent`. `sent` says whether the chat request
may have reached NEAR: false when no byte of it was written (a `check`, or
a stop before sending), true once writing it began.

- `passed`, for a `check`: `sent` false and `proof`.
- `replied`, for an `ask`: `sent` true, `proof`, and `reply`, NEAR's chat
  completion with every encrypted field opened.
- `stopped`: `sent`, `stop` (the step that stopped, below), and `text`,
  the plain-English reason (`Stop`'s words); with `stop` `status`, also
  `code`, NEAR's HTTP status.

`proof` holds `passed_at`, when the proof passed, in seconds since 1970
(for a kept proof, during an earlier line: the hardware was checked then,
not when the request went); `model_servers`, how many of the model's
servers the Intel check covered; `gpus`, how many GPUs of one server Intel
Trust Authority passed; `model_key`, the model key the request is sealed
for; and `gateway_tls_key_sha256`, the SHA-256 of the gateway TLS key the
request's connection must show. Both keys are in hex.

| `stop` | Step | `sent` |
| --- | --- | --- |
| `line` | The line is not JSON, or not a request in this format | false |
| `request` | The request cannot go as given, or the proof age is over an hour | false |
| `fetch` | Fetching the report, Intel's collateral, Intel Trust Authority's tokens or Intel's keys | false |
| `refused` | The proof was refused | false |
| `connect` | The proof passed; the chat request's connection could not be made | false |
| `pin` | The proof passed; the gateway showed another TLS key | false |
| `send` | Writing the request or reading NEAR's answer failed: NEAR may have it | true |
| `status` | NEAR answered with a status other than 200 | true |
| `reply` | NEAR's reply was refused: a field did not open, or it is not the completion asked for | true |

A `line` stop never quotes the line. No answer holds the key: it goes only
into the request's Authorization header, and is replaced if NEAR's answer
quotes it back.

    {"answer":"passed","sent":false,"proof":{"passed_at":1795125440,"model_servers":1,"gpus":8,"model_key":"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff","gateway_tls_key_sha256":"ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100"}}
    {"answer":"replied","sent":true,"proof":{"passed_at":1795125440,"model_servers":1,"gpus":8,"model_key":"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff","gateway_tls_key_sha256":"ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100"},"reply":{"id":"chatcmpl-example","object":"chat.completion","created":1795125452,"model":"Qwen/Qwen3.8-27B","choices":[{"index":0,"message":{"role":"assistant","content":"pong"},"finish_reason":"stop"}],"usage":{"prompt_tokens":9,"completion_tokens":2,"total_tokens":11}}}
    {"answer":"stopped","sent":false,"stop":"fetch","text":"fetching the proof: could not connect: Connection reset by peer (os error 54)"}
    {"answer":"stopped","sent":true,"stop":"status","code":401,"text":"NEAR answered 401: invalid key"}
    {"answer":"stopped","sent":false,"stop":"line","text":"the line is not JSON"}

## Phala

Phala's private inference gateway, `inference.phala.com`, follows the open
ACI rules (`aci/1`, spec/aci.md in github.com/Dstack-TEE/private-ai-gateway).
The helper lists its models, proves its gateway under a fresh nonce before
anything is sent, sends a chat request only on a connection showing the
proven TLS key, and returns the reply only with a signed receipt that
matches the bytes sent and received. Every Phala request (models,
attestation, chat, receipt, session) goes on the service route, and Intel's
collateral on the Intel route, as NEAR's do. A failed check stops; there is
no other mode.

### Lines

The route is the same as NEAR's, `require_pq` (false when not given) asks
for post-quantum TLS on every connection, and any other field is refused.

- `{"request":"phala_models","route":R}` answers `models` (`sent` false)
  with Phala's `GET /v1/models` answer, kept to the models that run in
  sealed hardware (`is_tee` true), answer `/v1/chat/completions` and give
  text. 30 of the 36 listed on 11 December did.
- `{"request":"phala_check","route":R,"proof_age":N}` answers `passed`
  (`sent` false) with `proof`. It sends nothing to the chat endpoint and
  needs no key.
- `{"request":"phala_ask","route":R,"proof_age":N,"key":K,"body":B}`
  answers `replied` (`sent` true) with `proof`, `reply` (Phala's JSON
  reply) and `receipt`.

`proof` holds `passed_at`, `keyset_digest` (`sha256:` and hex), `not_after`
(when the keyset expires), `tls_key_sha256`, `app_id`, `compose_sha256`,
`repo_url`, `repo_commit`, and the TLS facts of the proof's connection
(`tls_protocol`, `tls_cipher_suite`, `tls_key_exchange`). `receipt` holds
`id`, `served_at`, `key_id`, `request_sha256` and `response_sha256` (of the
exact bytes sent and received), and `upstream`, one entry per verified hop:
`session_id`, `model_id`, `host` (the session's upstream name) and
`tee_source`.

Stops have the same steps as NEAR's (see "Answers"), plus one: `receipt`,
`sent` true, when the receipt did not check out. The reply is
then withheld; the text says so and that the message was already sent and
may have been charged.

    {"request":"phala_check","route":{"via":"direct"},"proof_age":600}
    {"answer":"passed","sent":false,"proof":{"passed_at":1797015256,"keyset_digest":"sha256:d9abe2187d6258e4a3e45bbcf3a39684bf015c5ca45af92d0f4a6452739eb14f","not_after":1799306181,"tls_key_sha256":"506c4c558fb9e1c9555c773777838196f04ccdaab012709306eddeee85e17775","app_id":"89c51ab856bee41efe78c40309a4deb277a02a0f","compose_sha256":"86024c7ab23ad594a0dd03dbb89868e028b048f6819f6863c03c7f15acefacc1","repo_url":"https://github.com/Dstack-TEE/private-ai-gateway.git","repo_commit":"be2eb4164b775d6e52e8a9badb02a1a9232442bf","tls_protocol":"TLS 1.3","tls_cipher_suite":"TLS13_AES_128_GCM_SHA256","tls_key_exchange":"X25519MLKEM768"}}

### The proof

`proof_age` is at most 3600. A kept proof is used when it passed no longer
ago than the proof age, its keyset has not expired, it was made on the same
kind of route and under the same pins; 0 uses and keeps none. Otherwise:

- A new connection to `inference.phala.com` (Mozilla's roots), recording
  the SHA-256 of the certificate's key, then
  `GET /v1/aci/attestation?nonce=<32 fresh bytes, hex>`, with no key.
- The report must say `aci/1` and Intel TDX. The keyset's canonical JSON
  (RFC 8785) must hash to the digest the report names, and the quote's
  report data must be the SHA-256 of the statement over that digest and
  our nonce.
- The quote passes the same hardware check as NEAR's gateway: Intel's chain
  and collateral, not debug, the event log replays to RTMR3, the compose
  file matches MRCONFIGID, and exactly one compose-hash event names it. The
  measurements must be a pinned set.
- The declared source must be the pinned repository, its commit 40
  lowercase hex digits, and the measured compose file must set
  `PRIVATE_AI_GATEWAY_REPO_URL` and `PRIVATE_AI_GATEWAY_REPO_COMMIT` to
  exactly those values, once each.
- The keyset must not have expired nor claim more than 366 days. Every
  receipt key is a 32-byte Ed25519 key and none is also an encryption key.
- Every receipt key has a `dstack-kms` custody entry: the app's key signed
  its purpose and key-service key, and a key-service root signed the
  measured app id with the app's key. That root must be pinned.
- The TLS key the report binds for `inference.phala.com`, in its evidence
  and in its keyset, must be the key of the connection it came on.

### The request and its receipt

The body must be a JSON object. `stream` is set to false and `provider`
gets `zdr` and `aci_verified` set to true (its other members kept); it is
serialized once, and those bytes are sent and hashed. A new connection must
show the proven TLS key, or nothing is sent. Then `POST
/v1/chat/completions` with the key as a bearer token, never retried. A
status other than 2xx, a compressed reply or one that is not JSON stops.

The receipt named by `X-Receipt-Id` is fetched with the same key, and the
sessions it cites without one, on connections showing the proven TLS key
(a 404 is asked again three times, briefly; through Tor a failed exit is
tried on a new circuit). The receipt must be for this request, signed
(Ed25519, over its canonical JSON without the signature) by a receipt key
of a keyset this helper proved (up to three new proofs are made to find
one), within that keyset's life and ten minutes of this computer's clock.
Its events must hold exactly one request over the bytes sent, exactly one
response over the bytes received, and at least one upstream hop, every one
verified, required and naming a session. Each session record must hash to
its id, hold evidence that hashes to its digest, cover the receipt's time
and assert attested hardware.

### What the Phala check does not prove

- **That the images were built from the declared commit.** The check proves
  that the measured deployment declares that commit, not that its images
  were built from it.
- **The upstream hosts' own hardware.** Cloak checks that each session
  record is the one the receipt cites and is internally consistent; it
  does not check the upstream hosts' hardware evidence itself. That rests
  on the gateway's verifier, which runs in the measured deployment.
- **That the key service holds the receipt key.** The custody chain is
  signed over the app's secp256k1 key and the key-service key the entry
  names; the Ed25519 receipt key is bound by the hardware quote through the
  keyset. That the two come from the same key service rests on the measured
  gateway code.
- **What the upstream does with the message** beyond what its session
  record asserts.

### Refreshing the Phala fixture and pins

    cargo run --locked --bin cloak-near-probe -- --direct --phala --save tests/fixtures/phala

The probe fetches a new report and Intel's collateral, saves them with the
nonce, TLS key hash and time, then runs the whole check against the pins and
prints the outcome. When Phala deploys a new gateway the check is refused
at the pins: read the new measurements from the saved report, review them,
update `reference/phala-pins.json`, and run the probe again until it passes
and `cargo test --locked` passes on the new fixture.

## Running it

    cargo build --locked
    cargo build --locked --release --bin cloak-near   # the helper, for the Mac
    cargo test --locked            # the gate checks, offline
    cargo run --locked --bin cloak-near-probe -- --socks 127.0.0.1:9050 --model Qwen/Qwen3.8-27B
    cargo run --locked --bin cloak-near-probe -- --direct --model Qwen/Qwen3.8-27B
    cargo run --locked --bin cloak-near-probe -- --socks 127.0.0.1:9050 --model Qwen/Qwen3.8-27B --key-file FILE
    cargo run --locked --bin cloak-near-probe -- --socks 127.0.0.1:9050 --model Qwen/Qwen3.8-27B --key-file FILE --proof-age 600 --repeat 3
    cargo run --locked --bin cloak-near-probe -- --direct --phala
    cargo test --locked --lib -- --ignored phala::live   # Phala, live and read-only, no key

The gate checks:

- `tests/proof.rs`: the Intel check against a saved live report; and the
  GPU check against one set fetched together through Tor by the probe's
  `--save` (`tests/fixtures/ita`): a report for `Qwen/Qwen3.8-27B`, its
  nonce, TLS key hash and collateral, NEAR's answer of Intel's tokens under
  the same nonce, and Intel's key list. The Intel side of that set is
  checked first, as `ask` does. The real set passes at its fetch time, and
  is refused for another nonce, a changed signature on either token, a key
  Intel does not list, a failed GPU claim, a revoked certificate, a false
  overall verdict, a missing GPU token, a token without its GPU half or
  with no GPU, GPU evidence under another nonce, an Intel nonce over five
  minutes old, an unpinned gateway and an expired token. Changes Intel's
  signature forbids are signed again with a key made for these checks alone
  (`tests/fixtures/ita/test-key.der`) and added to the key list; the real
  tokens signed again unchanged that way pass, so each refusal comes from
  its change.
- `src/verify.rs`: the host's label, on the real compose file of a pinned
  model server (`gpu23`). The same file with other label digits (`gpu04`,
  `gpu7`, `gpu1234`) gives the same pin; a label with letters or more
  than four digits, no label and two labels are refused; so are another
  telemetry address and one byte more before or after the label.
- `src/chat.rs`: the proof age. A passed proof is put in `Kept` by hand and
  `ask` is pointed at a proxy on this machine that closes every
  connection, so its `Stop` shows whether it went to fetch a new report or
  straight to sending. A proof within the age is sent under; one a second
  older than the age, one too old for a call with a shorter age, one whose
  second is after the clock's, one kept for another model and one whose
  new check failed are not, and a new report is fetched; under a proof age
  of zero nothing is used or kept; a proof age over an hour is refused
  before anything is fetched, with a proof kept or not.
- `src/helper.rs`: a `check` line with a proof kept for the model passes
  and opens no connection at all (the route's socket file counts every
  connection), while an `ask` line with the same kept proof goes to the
  chat request's connection, which is closed at once, and says nothing
  was sent.
- `tests/helper.rs`: the `cloak-near` binary itself, given an `ask` line
  and then a `check` line, through tor at a socket file whose listener
  closes every connection: both answers say the line stopped while
  fetching the proof, with `sent` false, and neither standard output nor
  standard error holds the key or the message's words.
- `tests/phala.rs`: Phala's check against the saved live report of 11
  December 2026 (`tests/fixtures/phala`), which passes at its fetch time
  and is refused for another nonce, another connection key, a changed
  keyset member, a receipt key without custody, an unpinned key-service
  root, an unpinned measurement, a commit the measured compose file does
  not name, an expired keyset and one valid for more than 366 days.
- `src/phala.rs`: the ACI spec's published vectors (keyset digest, report
  data, session id, receipt signature and body hashes) and its custody
  root; the model filter; the compose file naming the commit once, not
  twice or with a longer value. Against a stand-in gateway on this machine
  with a proof kept by hand: a matching receipt returns the reply; a wrong
  request or response hash, a bad signature, no receipt id, a failed or
  optional upstream hop, an unknown keyset and a session that does not
  hash to its id each stop at `receipt` with `sent` true and no reply;
  another connection key stops at `pin` with nothing sent; a `phala_check`
  line with a kept proof opens no connection, and under a proof age of
  zero neither line uses it. The `live` tests, ignored by default, run
  `phala_check`, `phala_models`, every listed session's recompute and a
  `phala_ask` with a fake key (which must stop at `status` 401) against
  the real gateway.
- `src/gate.rs`: matches NEAR's published v4 Ed25519 request and reply
  vector. The offline gateway exercises the SOCKS and TLS path, opens the
  complete request, and returns a sealed response and a wire-byte receipt.
  Cloak refuses changed or truncated ciphertext, unencrypted replies,
  invalid padding and replies bound to another request nonce.

The probe is for development. It takes exactly one route: `--socks
HOST:PORT` (Tor's SOCKS5 port, one circuit for NEAR and one for Intel) or
`--direct` (no Tor: NEAR and Intel see the Mac's internet address), and
its first line says which. Without `--key-file` it makes only the
report GET, Intel's collateral GETs, the GET of Intel's tokens from NEAR
and the GET of Intel's key list, and prints each outcome, with timings, in
plain words; `--save DIR` keeps what it fetched, as `tests/fixtures` is
kept. With `--key-file` it reads the account key from FILE and makes one
chat request through `ask`, the message "ping", after the proof check. It
never prints the key. `--repeat N` makes N such requests with one `Kept`,
and `--proof-age SECONDS` (0 when not given) is the proof age it keeps a
passed proof for; for each request it says how long it took and how long
before the reply its proof passed. `--phala` (with `--save DIR` or not)
checks Phala's gateway instead, with no key (see "Refreshing the Phala
fixture and pins").

[NEAR AI proxy's v4 wire specification](https://github.com/nearai/inference-proxy/blob/main/docs/e2ee.md)
defines the encryption used here. The Ed25519 known-answer data in
`tests/fixtures/near-inference-sdk/e2ee-v4-ed25519.json` records its upstream
revision and source digest.
NEAR's `cloud-api` (PolyForm Strict) was read, to learn how its gateway
builds Intel's evidence; nothing is copied from it. Intel's
`trustauthority-client-for-go` and its token documentation, and NVIDIA's
`nvtrust` attestation SDK and appraisal policy, were read; the claim names
they document are used. The ACI spec and test vectors of
`Dstack-TEE/private-ai-gateway` at commit
7a129d44256ad1e532754a0e8942c81371c6c560 were read, and its published test
values are used in the tests; none of its code is used.
