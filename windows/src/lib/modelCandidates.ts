/**
 * The models still being tried, which Cloak does not download or run yet: the entries of the
 * Mac's catalogue that are not built in (`CloakChat/LocalModelCatalog.swift:217`, those with
 * `builtInModelName: nil`), word for word. Local Models lists them under Candidates.
 */
export interface ModelCandidate {
  id: string;
  name: string;
  /** The job the model is for, as the Mac's `LocalModelRole.title`. */
  role: string;
  /** The Hugging Face repository. */
  repo: string;
  engine: string;
  /** True for a model that needs an engine Cloak does not ship; the rest are candidates. */
  experimental: boolean;
  downloadGb: number;
  memoryGb: number;
  contextTokens: number;
  /** The least memory, in GB, the model needs. */
  needsMemoryGb: number;
  evidence: string;
}

export const MODEL_CANDIDATES: ModelCandidate[] = [
  {
    "id": "inkling-mini-prime",
    "name": "Inkling 2 Mini Prime",
    "role": "Everyday",
    "repo": "nokeepai/Inkling-2-Mini-Prime",
    "engine": "llama.cpp / vmlx-swift",
    "experimental": false,
    "downloadGb": 10.5,
    "memoryGb": 11.5,
    "contextTokens": 19456,
    "needsMemoryGb": 16,
    "evidence": "Author SGLang eval cut median reasoning tokens 318 → 174 while preserving stock refusal behavior. Needs pinned macOS head-to-head eval inside Cloak; retains reasoning budgets and stall recovery."
  },
  {
    "id": "ternary-bonsai-2.5-27b",
    "name": "Ternary Bonsai 2.5 27B",
    "role": "Everyday",
    "repo": "prism-ml/Ternary-Bonsai-2.5-27B-GGUF",
    "engine": "llama.cpp (Q2_0 + Hadamard)",
    "experimental": false,
    "downloadGb": 7.7,
    "memoryGb": 11.0,
    "contextTokens": 16384,
    "needsMemoryGb": 16,
    "evidence": "7.67 GB GGUF / 8.86 GB multimodal MLX download (working RAM is higher). Evaluate on Cloak's llama.cpp path first after confirming Q2_0 Hadamard transform compatibility."
  },
  {
    "id": "aion-1.0-instruct-2.3b",
    "name": "Aion 1.0 Instruct 2.3B",
    "role": "Fast & small",
    "repo": "microsoft/Aion-1.0-Instruct-2.3B",
    "engine": "llama.cpp / vmlx-swift (aion arch pending)",
    "experimental": false,
    "downloadGb": 1.6,
    "memoryGb": 2.8,
    "contextTokens": 32768,
    "needsMemoryGb": 8,
    "evidence": "2.29B MIT-licensed text model with 32K context. Requires upstream `aion` / `aion_instruct` architecture support (not yet in llama.cpp b12858 or vmlx-swift 52fdb628)."
  },
  {
    "id": "qwen3.6-35b-a3b",
    "name": "Qwen3.6-35B-A3B (Fast MoE)",
    "role": "Coding & tools",
    "repo": "mlx-community/Qwen3.6-35B-A3B-4bit",
    "engine": "Splash / mlx-serve",
    "experimental": false,
    "downloadGb": 20.0,
    "memoryGb": 22.0,
    "contextTokens": 32768,
    "needsMemoryGb": 32,
    "evidence": "Measured on M4 Max 48 GB: 180 tok/s on mlx-serve and 261 tok/s BS=1 / 519 tok/s BS=4 on Splash 1.7.3 (18.4 GB RSS). Sparse 3B-active MoE stays snappy even on 32 GB Base/Pro Macs."
  },
  {
    "id": "daisyrose-27b",
    "name": "DaisyRose-27B",
    "role": "Coding & tools",
    "repo": "mlx-community/DaisyRose-27B-4bit",
    "engine": "vmlx-swift (52fdb628 · MLXVLM)",
    "experimental": false,
    "downloadGb": 16.1,
    "memoryGb": 26.7,
    "contextTokens": 32768,
    "needsMemoryGb": 36,
    "evidence": "Measured on M4 Max 48 GB: 7/7 suites PASS (10.77 s load, 13.2–14.5 tok/s, 26.70 GB peak, Photos 1.65 s, Tools 15.04 s, 0 loops). Tighter coding answer (14.26 s vs 16.51 s), trailed Qwen 3.8 27B on 6/8 speed metrics."
  },
  {
    "id": "qwen3.8-27b-super-adapter",
    "name": "Qwen3.8-27B Super-Adapter",
    "role": "Coding & tools",
    "repo": "harness-hub/Qwen3.8-27B-super-adapter-GGUF",
    "engine": "llama.cpp (requires Qwen3.8-27B Q8 base)",
    "experimental": false,
    "downloadGb": 0.96,
    "memoryGb": 31.0,
    "contextTokens": 32768,
    "needsMemoryGb": 48,
    "evidence": "956 MB adapter only (needs base model; authors recommend Q8). Published scores used BF16/vLLM — needs CloakDoor OpenCode/pi validation on llama.cpp."
  },
  {
    "id": "inkling-mini-unbound",
    "name": "Inkling 2 Mini Unbound",
    "role": "More models…",
    "repo": "nokeepai/Inkling-2-Mini-Unbound",
    "engine": "llama.cpp",
    "experimental": false,
    "downloadGb": 10.5,
    "memoryGb": 11.5,
    "contextTokens": 19456,
    "needsMemoryGb": 16,
    "evidence": "Deliberately opt-in community variant kept separate from Prime so users get efficiency gains without mandatory behavioral changes."
  },
  {
    "id": "inkling-mini-exl3",
    "name": "Inkling 2 Mini EXL3 (Experimental)",
    "role": "More models…",
    "repo": "grantoverton/Inkling-2-Mini-EXL3",
    "engine": "TensorFold (PR #5610 fork)",
    "experimental": true,
    "downloadGb": 10.1,
    "memoryGb": 13.5,
    "contextTokens": 19456,
    "needsMemoryGb": 24,
    "evidence": "10.10 GB package + DFlash2 drafter (259.8 tok/s 1-stream code / 154.3 tok/s chat on 64-core M5 Ultra). Requires TensorFold PR #5610 fork; evaluate independently from Prime."
  },
  {
    "id": "kolibri-1.1",
    "name": "Kolibri 1.1 (64 GB+ Specialist)",
    "role": "More models…",
    "repo": "Aleph-Alpha/Kolibri-1.1-GGUF",
    "engine": "llama.cpp (upstream pending)",
    "experimental": false,
    "downloadGb": 40.2,
    "memoryGb": 48.0,
    "contextTokens": 32768,
    "needsMemoryGb": 64,
    "evidence": "40.2 GB IQ4_XS / 45.5 GB Q4_K_M weights before KV cache & buffers — starts at 64 GB tier once mainstream llama.cpp integration lands."
  }
];

/** Download size, working memory and context as one line (`TestedModelRecord.resourceSummary`). */
export function candidateResources(model: ModelCandidate): string {
  const download =
    model.downloadGb < 1 ? `${Math.round(model.downloadGb * 1000)} MB` : `${model.downloadGb.toFixed(1)} GB`;
  const context =
    model.contextTokens >= 1000 ? `${Math.floor(model.contextTokens / 1000)}K ctx` : `${model.contextTokens} ctx`;
  return `${download} download · ~${model.memoryGb.toFixed(1)} GB RAM · ${context}`;
}
