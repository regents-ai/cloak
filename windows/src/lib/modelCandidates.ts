import type { GgufModelStatusDto, LocalModelCategory } from "../types/cloak";

export interface LocalModelCategoryMeta {
  id: LocalModelCategory;
  label: string;
  description: string;
}

export const LOCAL_MODEL_CATEGORIES: readonly LocalModelCategoryMeta[] = [
  { id: "fastDecisions", label: "Fast Decisions", description: "Fast routing, tool selection, triage, decision models, and compact low-latency helpers." },
  { id: "everydayAgentic", label: "Everyday, Agentic", description: "Daily-driver chat, coding, tool calling, multimodal vision, and specialist GGUFs." },
  { id: "smarterSlower", label: "Smarter, Slower", description: "Frontier high-memory reasoning and large coding models that trade speed for depth." },
  { id: "scientific", label: "Scientific", description: "Local biology, protein dynamics, sequence embeddings, and biomedical literature models." },
  { id: "uncensoredAbliterated", label: "Uncensored / Abliterated", description: "Models the catalog labels as uncensored or abliterated." },
] as const;

export const isGgufRunnable = (m: Pick<GgufModelStatusDto, "filename">): boolean => m.filename.toLowerCase().endsWith(".gguf");
export const isExternalDecisionModel = (m: Pick<GgufModelStatusDto, "id" | "engine">): boolean =>
  m.id === "nvidia-nemotron-3.5-decision-8b-nvfp4" || (m.engine ?? "").toLowerCase() === "vllm/sglang";
export const isCatalogVisibleOnDesktop = (m: Pick<GgufModelStatusDto, "id" | "engine" | "filename" | "installed" | "isUserOverride">): boolean =>
  Boolean(m.installed || m.isUserOverride || isGgufRunnable(m) || isExternalDecisionModel(m));
export const isFeatured32GbModel = (m: Pick<GgufModelStatusDto, "id">): boolean => m.id === "qwen4-35b-a3b-ud-q3";

export function resolveLocalModelCategory(m: Pick<GgufModelStatusDto, "id" | "role" | "catalogCategory">): LocalModelCategory {
  if (m.catalogCategory) return m.catalogCategory;
  const id = m.id.toLowerCase();
  if (id.includes("nemotron-3.5-decision") || m.role === "fastSmall") return "fastDecisions";
  if (id.includes("deepseek-v41-flash") || id.includes("flash-next")) return "smarterSlower";
  if (m.role === "science") return "scientific";
  return "everydayAgentic";
}

export function externalDecisionLaunchCommands(
  model: Pick<GgufModelStatusDto, "id" | "repo" | "installed">,
  modelsDir?: string | null,
): { vllm: string; sglang: string } {
  const sep = modelsDir && modelsDir.includes("\\") ? "\\" : "/";
  const target = model.installed && modelsDir ? `${modelsDir.replace(/[\\/]+$/, "")}${sep}${model.id}` : model.repo;
  const quoted = /\s/.test(target) ? `"${target}"` : target;
  return {
    vllm: `vllm serve ${quoted} --port 8000`,
    sglang: `python3 -m sglang.launch_server --model-path ${quoted} --port 30000`,
  };
}

export interface ModelCandidate {
  id: string; name: string; role: string; catalogCategory: LocalModelCategory; repo: string; engine: string;
  experimental: boolean; downloadGb: number; memoryGb: number; contextTokens: number; needsMemoryGb: number; evidence: string;
}

export const MODEL_CANDIDATES: ModelCandidate[] = (
  [
    ["inkling-mini-prime", "Inkling 2 Mini Prime", "Everyday", "everydayAgentic", "nokeepai/Inkling-2-Mini-Prime", "llama.cpp / vmlx-swift", false, 10.5, 11.5, 19456, 16, "Faster everyday reasoning with shorter thought chains (cut median reasoning tokens 318 → 174 while keeping standard safety behavior). Under head-to-head evaluation for Cloak."],
    ["inkling-mini-majorana-1", "Inkling 2 Mini (Majorana 1 · 1.72bpw)", "Everyday", "everydayAgentic", "SyzygyResearch/Majorana-1", "Majorana1Metal (macOS) · CUDA/GGUF pending (Win/Linux)", true, 5.62, 6.2, 19456, 8, "Ultra-compact edition built to fit on 8 GB machines (5.6 GB download, 97.6% quality retention). Running on macOS; tracked for Windows and Linux once native GPU/GGUF kernels land."],
    ["ternary-bonsai-2.5-27b", "Ternary Bonsai 2.5 27B", "Everyday", "everydayAgentic", "prism-ml/Ternary-Bonsai-2.5-27B-GGUF", "llama.cpp (Q2_0 + Hadamard)", false, 7.7, 11.0, 16384, 16, "Compact 27B model that fits in 16 GB RAM (7.7 GB download). Being verified for compatibility with Cloak's llama.cpp engine."],
    ["aion-1.0-instruct-2.3b", "Aion 1.0 Instruct 2.3B", "Fast & small", "fastDecisions", "microsoft/Aion-1.0-Instruct-2.3B", "llama.cpp / vmlx-swift (aion arch pending)", false, 1.6, 2.8, 32768, 8, "Tiny, fast 2.3B text model with a 32K context window (MIT license). Waiting on upstream llama.cpp architecture support."],
    ["qwen3.6-35b-a3b", "Qwen3.6-35B-A3B (Fast MoE)", "Coding & tools", "everydayAgentic", "mlx-community/Qwen3.6-35B-A3B-4bit", "Splash / mlx-serve", false, 20.0, 22.0, 32768, 32, "High-speed coding and tool model that activates only 3B parameters per token (180–261 tok/s on M4 Max). Stays responsive on 32 GB machines."],
    ["daisyrose-27b", "DaisyRose-27B", "Coding & tools", "everydayAgentic", "mlx-community/DaisyRose-27B-4bit", "vmlx-swift (52fdb628 · MLXVLM)", false, 16.1, 26.7, 32768, 36, "Vision, coding, and tool-capable 27B model (passed 7/7 benchmark suites with tighter coding answers; slightly slower than Qwen 3.8 27B on throughput)."],
    ["qwen3.8-27b-super-adapter", "Qwen3.8-27B Super-Adapter", "Coding & tools", "everydayAgentic", "harness-hub/Qwen3.8-27B-super-adapter-GGUF", "llama.cpp (requires Qwen3.8-27B Q8 base)", false, 0.96, 31.0, 32768, 48, "Small 956 MB coding add-on for Qwen 3.8 27B (requires the Q8 base model). Pending validation with Cloak coding apps on llama.cpp."],
    ["inkling-mini-unbound", "Inkling 2 Mini Unbound", "More models…", "everydayAgentic", "nokeepai/Inkling-2-Mini-Unbound", "llama.cpp", false, 10.5, 11.5, 19456, 16, "Optional community variant kept separate from Prime so you can opt in to different response behavior explicitly."],
    ["inkling-mini-exl3", "Inkling 2 Mini EXL3 (Experimental)", "More models…", "everydayAgentic", "grantoverton/Inkling-2-Mini-EXL3", "TensorFold (PR #5610 fork)", true, 10.1, 13.5, 19456, 24, "Experimental fast-drafting edition (up to ~260 tok/s code on high-end hardware). Requires a custom engine fork and is tracked separately from Prime."],
    ["kolibri-1.1", "Kolibri 1.1 (64 GB+ Specialist)", "More models…", "smarterSlower", "Aleph-Alpha/Kolibri-1.1-GGUF", "llama.cpp (upstream pending)", false, 40.2, 48.0, 32768, 64, "Large specialist model for 64 GB+ workstations (40.2 GB download). Waiting on mainstream llama.cpp support."],
    ["bioemu2-mlx", "BioEmu2-MLX (Protein Ensembles & MD)", "Science", "scientific", "bios-labs/BioEmu2-MLX", "Python / marimo (Apple Silicon MLX; PyTorch CUDA for PC/Linux)", false, 2.0, 10.7, 0, 16, "Equilibrium protein conformational sampling & local molecular dynamics (~2 GB weights). Supply a local alignment so unpublished sequences stay on your machine; not a chat GGUF model."],
    ["esmc-300m", "ESMC-300M (Protein Embeddings)", "Science", "scientific", "biohub/ESMC-300M", "PyTorch CUDA / MPS (Python / marimo)", false, 0.7, 2.5, 0, 16, "Open-weight ESM Cambrian 300M encoder (~0.7 GB weights, ~2.5 GB working RAM) for local protein sequence embeddings, homology clustering, and conservation analysis."],
    ["esm2-650m-mlx", "ESM-2 650M (Sequence Embeddings)", "Science", "scientific", "facebook/esm2_t33_650M_UR50D", "PyTorch CUDA / MLX (Python / marimo)", false, 2.6, 4.5, 0, 16, "MIT-licensed 650M protein language model (~2.6 GB weights, ~4.5 GB working RAM) for offline evolutionary embeddings and contact analysis."],
    ["biomistral-7b", "BioMistral 7B (PubMed Literature)", "Science", "scientific", "BioMistral/BioMistral-7B", "llama.cpp (GGUF · external/custom)", false, 4.4, 6.2, 8192, 16, "Apache-2.0 7B biomedical language model pre-trained on PubMed Central (~4.4 GB Q4_K_M GGUF) for offline clinical paper Q&A and literature synthesis."],
    ["medgemma-4b", "MedGemma 4B (Biomedical Evidence & Imaging)", "Science", "scientific", "google/medgemma-4b-it", "llama.cpp / PyTorch (external/custom)", false, 3.2, 5.0, 32768, 16, "Google Health open-weight 4B multimodal biomedical model (~3.2 GB quantized) for local clinical trial extraction and biomedical imaging Q&A with zero cloud uploads."],
  ] as const
).map(([id, name, role, catalogCategory, repo, engine, experimental, downloadGb, memoryGb, contextTokens, needsMemoryGb, evidence]) => ({ id, name, role, catalogCategory, repo, engine, experimental, downloadGb, memoryGb, contextTokens, needsMemoryGb, evidence }));

export const SCIENTIFIC_CANDIDATES = MODEL_CANDIDATES.filter((m) => m.catalogCategory === "scientific");
export const NON_SCIENTIFIC_CANDIDATES = MODEL_CANDIDATES.filter((m) => m.catalogCategory !== "scientific");

export const candidateResources = (m: ModelCandidate) =>
  `${m.downloadGb < 1 ? `${Math.round(m.downloadGb * 1000)} MB` : `${m.downloadGb.toFixed(1)} GB`} download · ~${m.memoryGb.toFixed(1)} GB RAM${m.contextTokens > 0 ? ` · ${m.contextTokens >= 1000 ? `${Math.floor(m.contextTokens / 1000)}K ctx` : `${m.contextTokens} ctx`}` : ""}`;
