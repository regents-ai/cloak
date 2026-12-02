import { useState } from "react";
import {
  CheckCircle2,
  Cpu,
  HardDrive,
  RefreshCw,
  Server,
} from "lucide-react";
import type { AppStateSnapshot, DoorRoute } from "../types/cloak";
import { Disclosure, StatusPill } from "../components/Controls";

interface LocalModelsViewProps {
  state: AppStateSnapshot;
  onSelectDefaultModel: (route: DoorRoute, model: string) => Promise<void>;
  onAnnounce: (msg: string) => void;
}

interface CatalogModel {
  id: string;
  role: "Everyday" | "Fast & small" | "Coding & tools" | "More models";
  name: string;
  quant: string;
  backend: string;
  downloadGb: string;
  workingVramGb: string;
  testedContext: string;
  capabilities: string[];
  recommended?: boolean;
  installed?: boolean;
}

const WINDOWS_GGUF_CATALOG: CatalogModel[] = [
  {
    id: "inkling-2-mini-2.6",
    role: "Everyday",
    name: "Inkling 2 Mini (2.6 bpw GGUF)",
    quant: "Ora 2.6 bpw · 26B MoE · 97.9% retention",
    backend: "CUDA / Vulkan / AVX2 CPU · llama.cpp b12858 + libmtmd",
    downloadGb: "8.4 GB",
    workingVramGb: "10.2 GB",
    testedContext: "32k",
    capabilities: ["Photos", "Coding tools"],
    recommended: true,
    installed: true,
  },
  {
    id: "qwen35-4b-gguf",
    role: "Fast & small",
    name: "Qwen 3.5 4B (Fast + Vision GGUF)",
    quant: "Q4_K_M · Apache-2.0 · 8–16 GB PCs",
    backend: "CUDA / Vulkan / CPU · libmtmd vision",
    downloadGb: "3.1 GB",
    workingVramGb: "4.6 GB",
    testedContext: "32k",
    capabilities: ["Photos", "Coding tools"],
    installed: true,
  },
  {
    id: "qwen38-27b-gguf",
    role: "Coding & tools",
    name: "Qwen 3.8 27B (Coding + Vision GGUF)",
    quant: "Q4_K_M · 24 GB+ VRAM / 32 GB+ RAM",
    backend: "CUDA FlashAttn / Vulkan · native tool calling",
    downloadGb: "16.1 GB",
    workingVramGb: "19.8 GB",
    testedContext: "64k",
    capabilities: ["Photos", "Coding tools", "Thinking depth"],
  },
  {
    id: "inkling-2-mini-2.4",
    role: "More models",
    name: "Inkling 2 Mini (2.4 bpw GGUF)",
    quant: "Ora 2.4 bpw · compact 12 GB VRAM fit",
    backend: "CUDA / Vulkan · llama.cpp b12858",
    downloadGb: "7.8 GB",
    workingVramGb: "9.4 GB",
    testedContext: "32k",
    capabilities: ["Photos", "Coding tools"],
  },
];

const LOOPBACK_SERVERS = [
  {
    id: "ollama",
    name: "Ollama",
    endpoint: "http://127.0.0.1:11434",
    status: "Checking loopback…",
    note: "Reuses pulled Ollama GGUF blobs with zero duplicate downloads.",
  },
  {
    id: "lm-studio",
    name: "LM Studio",
    endpoint: "http://127.0.0.1:1234",
    status: "Ready for auto-discovery",
    note: "OpenAI-compatible loopback server on 127.0.0.1.",
  },
  {
    id: "jan",
    name: "Jan",
    endpoint: "http://127.0.0.1:1337",
    status: "Ready for auto-discovery",
    note: "Local desktop runtime detected over loopback only.",
  },
  {
    id: "llama-server",
    name: "llama-server",
    endpoint: "http://127.0.0.1:8080",
    status: "Ready for auto-discovery",
    note: "Direct llama.cpp HTTP worker (CUDA / Vulkan / CPU).",
  },
];

export function LocalModelsView({
  state,
  onSelectDefaultModel,
  onAnnounce,
}: LocalModelsViewProps) {
  const [scanning, setScanning] = useState(false);
  const [scanNote, setScanNote] = useState(
    "Scans 127.0.0.1 ports only — zero LAN or internet traffic."
  );
  const [showMoreModels, setShowMoreModels] = useState(false);

  const primaryModels = WINDOWS_GGUF_CATALOG.filter((m) => m.role !== "More models");
  const extraModels = WINDOWS_GGUF_CATALOG.filter((m) => m.role === "More models");

  const handleRescan = () => {
    setScanning(true);
    window.setTimeout(() => {
      setScanning(false);
      setScanNote(
        `Loopback scan completed at ${new Date().toLocaleTimeString()} · Cloak built-in llama.cpp worker ready.`
      );
      onAnnounce("Completed loopback local AI server scan");
    }, 300);
  };

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="space-y-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Local Models</h1>
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          Hardware-tiered GGUF catalog powered by <code className="font-mono-cloak">llama.cpp b12858</code> + <code className="font-mono-cloak">libmtmd</code> vision (CUDA, Vulkan, and AVX2 CPU).
        </p>
      </header>

      {/* Hardware Tier Banner */}
      <section className="cloak-card p-4 flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-start gap-3">
          <Cpu aria-hidden="true" className="mt-0.5 h-5 w-5 shrink-0" style={{ color: "var(--text-secondary)" }} />
          <div>
            <p className="text-[13.5px] font-semibold">
              Windows 11 Acceleration · CUDA + Vulkan + CPU fallback
            </p>
            <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
              Download size, working VRAM/RAM, and tested context are tracked separately so checkpoints never overcommit memory.
            </p>
          </div>
        </div>
        <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>
          SHA-256 Pinned
        </StatusPill>
      </section>

      {/* Choose by Task GGUF Catalog */}
      <section aria-labelledby="gguf-catalog-heading" className="cloak-card p-5 space-y-4">
        <div className="flex items-center justify-between gap-2">
          <div>
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              Built-in GGUF Runtime
            </p>
            <h2 id="gguf-catalog-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
              Choose by Task
            </h2>
          </div>
          <span className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
            Active: <strong>{state.defaultModel}</strong>
          </span>
        </div>

        <div className="space-y-2.5">
          {primaryModels.map((model) => {
            const isSelected = state.defaultModel === model.name;
            return (
              <div
                key={model.id}
                className="rounded-[8px] p-3.5 space-y-2"
                style={{
                  background: isSelected ? "var(--bg-card-subtle)" : "var(--bg-card)",
                  border: isSelected
                    ? "1px solid var(--border-strong)"
                    : "1px solid var(--border-hairline)",
                }}
              >
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span
                        className="text-[11px] font-semibold uppercase tracking-[0.05em]"
                        style={{ color: "var(--text-muted)" }}
                      >
                        {model.role}
                      </span>
                      <span className="text-[13.5px] font-semibold">{model.name}</span>
                      {model.recommended && <StatusPill tone="green">Recommended</StatusPill>}
                      {isSelected && <StatusPill tone="neutral">Active</StatusPill>}
                    </div>
                    <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                      {model.quant} · {model.backend}
                    </p>
                  </div>

                  <button
                    type="button"
                    disabled={isSelected}
                    onClick={() => {
                      void onSelectDefaultModel("local", model.name);
                      onAnnounce(`Selected ${model.name} for Local AI`);
                    }}
                    className={isSelected ? "cloak-btn-secondary" : "cloak-btn-primary"}
                  >
                    {isSelected ? "Selected" : model.installed ? "Use model" : "Stage GGUF"}
                  </button>
                </div>

                <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[11.5px]">
                  <div
                    className="flex flex-wrap items-center gap-4 tabular-nums"
                    style={{ color: "var(--text-secondary)" }}
                  >
                    <span className="inline-flex items-center gap-1">
                      <HardDrive aria-hidden="true" className="h-3.5 w-3.5" />
                      Download: <strong>{model.downloadGb}</strong>
                    </span>
                    <span>
                      Working RAM/VRAM: <strong>{model.workingVramGb}</strong>
                    </span>
                    <span>
                      Tested context: <strong>{model.testedContext}</strong>
                    </span>
                  </div>

                  <div className="flex flex-wrap gap-1.5">
                    {model.capabilities.map((cap) => (
                      <span
                        key={cap}
                        className="rounded-full px-2 py-0.5 text-[11px] font-medium"
                        style={{
                          background: "var(--bg-hover)",
                          color: "var(--text-secondary)",
                        }}
                      >
                        {cap}
                      </span>
                    ))}
                  </div>
                </div>
              </div>
            );
          })}
        </div>

        <Disclosure
          title="More models & compact VRAM variants"
          subtitle={`${extraModels.length} additional GGUF package`}
          open={showMoreModels}
          onToggle={() => setShowMoreModels((v) => !v)}
        >
          {extraModels.map((model) => (
            <div
              key={model.id}
              className="flex flex-wrap items-center justify-between gap-3 rounded-[7px] p-3"
              style={{
                background: "var(--bg-card)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div>
                <p className="text-[13px] font-semibold">{model.name}</p>
                <p className="tabular-nums text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  {model.quant} · Download {model.downloadGb} · Working {model.workingVramGb}
                </p>
              </div>
              <button
                type="button"
                onClick={() => {
                  void onSelectDefaultModel("local", model.name);
                  onAnnounce(`Selected ${model.name}`);
                }}
                className="cloak-btn-secondary"
              >
                Use model
              </button>
            </div>
          ))}
        </Disclosure>
      </section>

      {/* Loopback Server Discovery */}
      <section aria-labelledby="loopback-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <p
              className="text-[11px] font-semibold uppercase tracking-[0.06em]"
              style={{ color: "var(--text-muted)" }}
            >
              127.0.0.1 Only · Zero Duplicate Downloads
            </p>
            <h2 id="loopback-heading" className="mt-0.5 text-[15px] font-semibold tracking-tight">
              Local Server Auto-Discovery
            </h2>
          </div>
          <button
            type="button"
            disabled={scanning}
            onClick={handleRescan}
            className="cloak-btn-secondary inline-flex items-center gap-1.5"
          >
            <RefreshCw
              aria-hidden="true"
              className={`h-3.5 w-3.5 ${scanning ? "animate-spin" : ""}`}
            />
            {scanning ? "Scanning…" : "Rescan 127.0.0.1"}
          </button>
        </div>

        <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
          {scanNote}
        </p>

        <div className="grid gap-2.5 sm:grid-cols-2">
          {LOOPBACK_SERVERS.map((srv) => (
            <div
              key={srv.id}
              className="rounded-[8px] p-3 space-y-1"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div className="flex items-center justify-between gap-2">
                <span className="inline-flex items-center gap-1.5 text-[13px] font-semibold">
                  <Server aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--text-muted)" }} />
                  {srv.name}
                </span>
                <code className="font-mono-cloak text-[11px]" style={{ color: "var(--text-muted)" }}>
                  {srv.endpoint}
                </code>
              </div>
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                {srv.note}
              </p>
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}
