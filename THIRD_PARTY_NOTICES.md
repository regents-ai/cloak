# Third-Party Notices & Attributions

Regents Cloak integrates with and bundles the following upstream projects, open-weight models, and decentralized inference protocols. All trademarks and brand marks belong to their respective owners.

---

## Upstream Cloud, Payment & Network Integrations

| Integration | Role in Cloak | Website | Source / Docs |
|---|---|---|---|
| **Venice AI** | Token Inference default provider (zero-data-retention inference, SIWE + HTTP x402 Base USDC) | https://venice.ai | https://docs.venice.ai · https://github.com/veniceai |
| **Boundless** | Token Inference open-weight provider over HTTP 402 MPP sessions | https://boundless.network | https://boundless.network/news/mpp-payments |
| **Tempo & Machine Payments Protocol (MPP)** | USDC.e payment channels & session vouchers (`mpp-rs` v0.20.0) | https://tempo.xyz · https://mpp.dev | https://github.com/tempoxyz/mpp-rs |
| **NEAR AI Cloud & Dstack** | Private Cloud Intel TDX + NVIDIA GPU hardware-attested enclaves | https://cloud.near.ai | https://github.com/nearai · https://github.com/Dstack-TEE/dstack |
| **Open Anonymity (zkAPI)** | Anon V unlinkable zero-knowledge ETH payments, inspired by Vitalik Buterin | https://zkapi.openanonymity.ai | https://github.com/ethereum/zkapi · https://github.com/vbuterin/zkapi |
| **Arc & Circle CCTP V2 / Gateway** | Public-ledger USDC-gas operating wallet (Arc chainID `5042`, domain `26`) & instant USDC cross-chain bridge to Base (`8453`) | https://arc.network · https://circle.com | https://developers.circle.com/gateway · https://developers.circle.com/cctp |
| **Darkbloom (Eigen Labs)** | Decentralized Apple Silicon inference serving runtime and network | https://darkbloom.dev | https://github.com/Layr-Labs/d-inference |

---

## Bundled Open-Source Software & Licenses

[fm-rs 0.4.0](https://github.com/blacktop/fm-rs/tree/0aceb0e66dc303039ba4bfea04a6d90ba8c4a808) connects the optional Apple Silicon helper to the on-device Foundation Models framework. [MIT license](desktop/helpers/apple-fm/NOTICE.txt).

**FluidAudio 0.18.5** powers the optional Supertonic 3 read-aloud voice. [Source and Apache-2.0 license](https://github.com/FluidInference/FluidAudio/tree/84f3724aa6fd7b53cb90360270acdf0276665fb4).

### 1. llama.cpp (`b12858`)
- **Source:** https://github.com/ggml-org/llama.cpp
- **License:** MIT License
- **Notice:**
```text
MIT License

Copyright (c) 2023-2026 The ggml authors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### 2. vmlx-swift (OsaurusAI) & Apple MLX Swift
- **Website:** https://osaurus.ai
- **Source:** https://github.com/osaurus-ai/vmlx-swift · https://github.com/ml-explore/mlx-swift
- **Pinned Revision:** `52fdb628936dda1e87a315252e62524ee301b778`
- **License:** MIT License
- **Notice:**
```text
MIT License

Copyright (c) 2023 ml-explore
Copyright (c) OsaurusAI / vmlx-swift contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### 3. Open Anonymity / zkAPI (`zkapi-clientd` & `zkapi-walletd`)
- **Website:** https://zkapi.openanonymity.ai
- **Source:** https://github.com/ethereum/zkapi · https://github.com/vbuterin/zkapi · https://github.com/mingyech/zkapi
- **License:** MIT License
- **Notice:**
```text
MIT License

Copyright (c) 2026 Open Anonymity Team

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### 4. Machine Payments Protocol Rust Toolkit (`mpp` `v0.20.0`)
- **Website:** https://mpp.dev · https://tempo.xyz
- **Source:** https://github.com/tempoxyz/mpp-rs
- **License:** Dual-licensed under MIT License OR Apache License, Version 2.0 (Copyright Tempo / mpp-rs contributors).

### 5. The Tor Project (`tor 0.4.9.16`, Tor Expert Bundle `16.0.1`) & `libevent`
- **Website:** https://www.torproject.org
- **Source:** https://gitlab.torproject.org/tpo/core/tor
- **License:** 3-Clause BSD License
- **Notice:**
```text
Copyright (c) 2001-2004, Roger Dingledine
Copyright (c) 2004-2006, Roger Dingledine, Nick Mathewson
Copyright (c) 2007-2026, The Tor Project, Inc.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

    * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.

    * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.

    * Neither the names of the copyright owners nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### 6. Pi Coding Agent (`@earendil-works/pi-coding-agent` `v1.3.0`)
- **Source:** https://github.com/earendil-works/pi
- **License:** MIT License (Copyright Mario Zechner and contributors)

### 7. Node.js (`v24.22.2`)
- **Website:** https://nodejs.org
- **Source:** https://github.com/nodejs/node
- **License:** MIT License (Copyright OpenJS Foundation and Node.js contributors)

### 8. Sparkle (`v2.8.1`)
- **Website:** https://sparkle-project.org
- **Source:** https://github.com/sparkle-project/Sparkle
- **License:** MIT License (with bundled `bsdiff` 2-Clause BSD, `sais-lite` MIT, and `orlp/ed25519` zlib/public-domain components)
- **Notice:**
```text
Copyright (c) 2006-2013 Andy Matuschak.
Copyright (c) 2009-2013 Elgato Systems GmbH.
Copyright (c) 2011-2014 Kornel Lesiński.
Copyright (c) 2015-2017 Mayur Pawashe.
Copyright (c) 2014 C.W. Betts.
Copyright (c) 2014 Petroules Corporation.
Copyright (c) 2014 Big Nerd Ranch.
All rights reserved.

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

### 9. Swift Argument Parser (`v1.8.2`)
- **Source:** https://github.com/apple/swift-argument-parser
- **License:** Apache License, Version 2.0 (Copyright Apple Inc. and the Swift project authors)

### 10. NewmeanPII (`v1.7.2`)
- **Source:** https://github.com/newmean-ai/pii
- **Pinned Revision:** `6e0d1376dbced7f1173eadd1cda3cbdeb5468a46`
- **License:** Apache License, Version 2.0 (Copyright Newmean AI and contributors)
- **Role:** Optional pure-C on-device neural PII NER detector behind Cloak Incognito's Privacy Shield.

### 11. Everystate (`v0.4.4`)
- **Source:** https://github.com/mattzcarey/everystate
- **License:** MIT License (Copyright Matt Carey)
- **Role:** Native statically-linked Linux arm64 TLA+ model checker, PlusCal translator, and trace conformance verifier bundled read-only inside the Pi guest microVM (`/usr/local/bin/everystate` and `/usr/local/share/cloak/skills/formal-verification/`) and used by `formal/` to check Cloak's bounded privacy and payment state-machine specifications.

### 12. nanoattention (`v0.3.4`)
- **Source:** https://github.com/justrach/nanoattention
- **Pinned Binary SHA-256 (`nano`):** `8367fff7c5be0f1293aa563a8d1c36eda6b6d97974c453235ea71e34ccb0e4af`
- **License:** MIT License
- **Role:** Sandboxed Zig + Metal local inference engine with Single-Sync DFlash 2 speculative decoding, persistent KV prefix reuse, and native Metal vision for Inkling 2 Mini.
- **Notice:**
```text
MIT License

Copyright (c) 2026 nanoattention contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### 13. NVlabs/SoL-Pi (`097fad01`)
- **Source:** https://github.com/NVlabs/SoL-Pi
- **License:** MIT License
- **Role:** Standalone Pi 1.3.0 harness efficiency extension (`actionFusion` + `observationPack`, local-only profile with zero external model calls) bundled read-only into the guest microVM under `/usr/local/lib/node_modules/sol-pi`.

### 14. OpenShell Policy Prover (`ai-openshell/openshell`, `openshell-prover`)
- **Source:** https://github.com/ai-openshell/openshell
- **License:** Apache License, Version 2.0
- **Role:** Z3 SMT policy containment verifier used by `formal/check.py` to formally check Cloak's Pi guest containment policy boundaries (`formal/policies/`) alongside Everystate TLA+ specifications.

---

## On-device speech recognition

Cloak uses [TinyASR](https://github.com/dkaraush/tinyasr/tree/c2e03f26442ab2e4b9e14c3919a85eede2f86d84)
via the [code-only Rust package](https://crates.io/crates/fswtch-rs-tinyasr-src/0.20.0)
([Apache 2.0](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/LICENSE)).
The optional [speech, language identification and voice activity models](https://huggingface.co/TelegramMessenger/TinyASR/tree/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models)
download separately. WAV input uses [hound](https://github.com/ruuda/hound) (Apache 2.0).

## Optional Downloaded Open-Weight Local Models

Local model weights are downloaded directly from HuggingFace on user request and verified by SHA-256 against `reference/models.json`.

The optional **Supertonic 3** English voice is by Supertone, with Core ML conversion by FluidInference for macOS ([Model source and OpenRAIL-M license](https://huggingface.co/FluidInference/supertonic-3-coreml/tree/2b5b939dfa1bca362c5212dcafeb8aadde90b1bc)). On Windows and Linux, the optional **Supertonic 3** offline voice downloads the pinned ONNX bundle from [Supertone/supertonic-3](https://huggingface.co/Supertone/supertonic-3/tree/3cadd1ee6394adea1bd021217a0e650ede09a323) (OpenRAIL-M) and synthesizes locally through [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT License, via `ort`).

| Model | Maintainer / Quantizer | Repository | License |
|---|---|---|---|
| **Inkling 2 Mini (Base & Native NVFP4)** | Thinking Machines | https://huggingface.co/thinkingmachines/Inkling-2-Mini | Apache-2.0 |
| **Inkling 2 Mini DFlash 2 Draft** | incoai | https://huggingface.co/incoai/Inkling-2-Mini-DFlash2 | Apache-2.0 |
| **Inkling 2 Mini (Fast / JANGH2)** | OsaurusAI | https://huggingface.co/OsaurusAI/Inkling-2-Mini-JANGH2 | Apache-2.0 |
| **Inkling 2 Mini (Compact Ora 2.6bpw & 2.4bpw GGUF)** | Ora Computing | https://huggingface.co/oracomputing/Inkling-2-Mini-Ora-GGUF | Apache-2.0 |
| **Inkling 2 Mini (GGUF tiers)** | Unsloth · Xylolabs · ggml-org | https://huggingface.co/unsloth/Inkling-2-Mini-GGUF · https://huggingface.co/Xylolabs/Inkling-2-Mini-GGUF | Apache-2.0 |
| **Inkling 2 Mini Uncensored LoRA** | AtomicChat | https://huggingface.co/AtomicChat/Inkling-2-Mini-Uncensored-GGUF | Apache-2.0 |
| **Qwen 3.8 Flash Next (64 GB+ JANG_2L & 128 GB+ JANG_4M)** | Qwen · OsaurusAI · JANGQ-AI | https://huggingface.co/Qwen/Qwen3.8-Flash-Next · https://huggingface.co/OsaurusAI/Qwen3.8-Flash-Next-JANG_2L · https://huggingface.co/JANGQ-AI/Qwen3.8-Flash-Next-JANG_4M | `qwen-community-1.0` |
| **Qwen 3.8 27B (Coding + Vision)** | Qwen · lmstudio-community | https://huggingface.co/Qwen/Qwen3.8-27B · https://huggingface.co/lmstudio-community/Qwen3.8-27B-MLX-4bit | Apache-2.0 |
| **Qwen 3.5 4B (Fast + Vision)** | Qwen · mlx-community | https://huggingface.co/Qwen/Qwen3.5-4B · https://huggingface.co/mlx-community/Qwen3.5-4B-MLX-4bit | Apache-2.0 |
| **Qwen 3.5 9B (Prompt Rewriter)** | Qwen · Unsloth | https://huggingface.co/Qwen/Qwen3.5-9B · https://huggingface.co/unsloth/Qwen3.5-9B-GGUF | Apache-2.0 |
| **Newmean PII Medium (`v1.1.0`)** | Newmean AI | https://huggingface.co/newmean-ai/pii-medium | Apache-2.0 |
| **Supertonic 3 (Offline Voice · ONNX)** | Supertone | https://huggingface.co/Supertone/supertonic-3 | OpenRAIL-M |

Full text of the Apache License, Version 2.0 is available at https://www.apache.org/licenses/LICENSE-2.0.

## Phone handoff QR encoder

The local invitation QR generator uses [rsc.io/qr](https://pkg.go.dev/rsc.io/qr) v0.2.0.

Copyright (c) 2009 The Go Authors. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * Neither the name of Google Inc. nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

---

## nearai/op-broker

- Repository: https://github.com/nearai/op-broker
- License: MIT License
- Copyright (c) 2026 op-broker contributors

Regents Cloak's native Secrets & SSH Broker (`SecretsBroker.swift`, `SecretsBrokerService.swift`, `SecretsBrokerPane.swift`, and embedded `op-remote` / `git-ssh-sign` helpers) is adapted from the architecture, security model, and wire protocol of `nearai/op-broker`.

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

---

## librqbit (`v9.1.0`), OpenFace (`5bb9edb9`) & ModelTorrent (`c60bef3`) Interoperability

- **librqbit:** https://github.com/ikatson/rqbit — Apache License, Version 2.0 (pinned `=9.1.0`, `default-features = false`, `features = ["disable-upload", "rust-tls"]` inside Cloak's confined `cloak-share-worker` helper; no built-in HTTP API or Web UI).
- **OpenFace protocol & catalog interoperability:** https://github.com/openface-ai/openface · https://openface.co (MIT License, reviewed baseline `5bb9edb98e476f164ab42009bf8acd7b228e8cd9`) — Hybrid BitTorrent v1+v2 (BEP-52 SHA-256 Merkle + BEP-47 `.pad` alignment), `openface.manifest.v1` Ed25519 witness verification, pickle safety auditing, and forkable mirror catalog API interoperability implemented cleanly in Rust inside `cloak-model-share` under Cloak's OS confinement, verified-first `disable-upload` transport, and SPDX redistribution gates.
- **ModelTorrent format interoperability:** https://github.com/TheFreeIntelligenceCompany/modeltorrent (MIT License, reviewed baseline `c60bef3c26a5ea795f938103a9f0ca8f50ba911b`) — standard BitTorrent v1 `.torrent` and `modeltorrent.json` schema interoperability; Cloak runs its own confined worker, TUF-style trust verifier (not wire-compatible with TUF), and redistribution rights gates instead of bundling ModelTorrent's auto-seeding daemon.

## Voice Dust

Quill’s native voice animation takes inspiration from the Tile style in
[Voice Dust](https://github.com/linziyan0410-crypto/voice-dust/tree/c6d0b39661f8cd72261124e076160049bc2aa23d)
by the Voice Dust contributors ([MIT](https://github.com/linziyan0410-crypto/voice-dust/blob/c6d0b39661f8cd72261124e076160049bc2aa23d/LICENSE)).
Cloak draws the tiles in Rust and uses its own audio and transcription services.
