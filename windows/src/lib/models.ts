import type { DoorRoute } from "../types/cloak";

export type CloudRoute = Exclude<DoorRoute, "local">;
export interface ModelRow { id: string; name: string; detail: string; }

const record = (v: unknown): Record<string, unknown> | null =>
  typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
const strings = (v: unknown): string[] | null =>
  Array.isArray(v) && v.every((x) => typeof x === "string") ? v.map((x: string) => x.toLowerCase()) : null;
const numeric = (v: unknown): number | null =>
  typeof v === "number" ? v : typeof v === "string" && v.trim() !== "" && Number.isFinite(Number(v)) ? Number(v) : null;
const lastSegment = (id: string) => id.split("/").filter(Boolean).pop() ?? id;
const usd = (min: number, max: number) =>
  new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", minimumFractionDigits: min, maximumFractionDigits: max });
const price = (inp: number, out: number) => {
  const f = usd(2, 4);
  return `${f.format(inp)} in · ${f.format(out)} out per 1M tokens`;
};

// NEAR
export interface NearModel {
  id: string; name: string; contextLength: number | null; input: number | null;
  output: number | null; images: boolean; tools: boolean; red: boolean;
}
export const NEAR_DEFAULT_MODEL = "Qwen/Qwen3.8-27B";
export const NEAR_CATALOG: NearModel[] = [
  { id: "Qwen/Qwen3.8-27B", name: "Qwen 3.8 27B", contextLength: 262_144, input: 0.04, output: 1.35, images: true, tools: true, red: false },
  { id: "z-ai/glm-5.3-flash", name: "GLM 5.3 Flash", contextLength: 1_048_576, input: 0.08, output: 0.5, images: true, tools: true, red: false },
  { id: "deepseek-ai/DeepSeek-V4.1-Flash-1017", name: "DeepSeek V4.1 Flash", contextLength: 1_048_576, input: 0.3, output: 1.2, images: true, tools: true, red: false },
  { id: "Qwen/Qwen3.6-35B-A3B-FP8", name: "Qwen 3.6 35B A3B", contextLength: 262_144, input: 0.17, output: 1.1, images: false, tools: true, red: false },
  { id: "Qwen/Qwen3.8-27B-abliterated", name: "Qwen 3.8 27B (Red)", contextLength: 262_144, input: 0.04, output: 1.35, images: true, tools: true, red: true },
  { id: "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated", name: "DeepSeek V4.1 Flash (Red)", contextLength: 1_048_576, input: 0.3, output: 1.2, images: true, tools: true, red: true },
];
const NEAR_EXCLUDED = ["privacy-filter", "whisper", "embedding", "reranker", "flux", "tts", "audio"];
const NEAR_ORDER = [
  "Qwen/Qwen3.8-27B", "z-ai/glm-5.3-flash", "deepseek-ai/DeepSeek-V4.1-Flash-1017",
  "Qwen/Qwen3.6-35B-A3B-FP8", "Qwen/Qwen3-VL-30B-A3B-Instruct",
  "Qwen/Qwen3.8-27B-abliterated", "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated",
];

export function parseNearModels(raw: unknown): NearModel[] {
  const root = record(raw);
  const items = Array.isArray(raw) ? raw : Array.isArray(root?.data) ? (root.data as unknown[]) : [];
  const seen = new Set<string>(), parsed: NearModel[] = [];
  for (const v of items) {
    const item = record(v), id = item?.id;
    if (!item || typeof id !== "string" || !id || seen.has(id)) continue;
    seen.add(id);
    if (typeof item.owned_by !== "string" || item.owned_by.toLowerCase() !== "nearai" || item.is_ready === false) continue;
    const lowerId = id.toLowerCase();
    if (NEAR_EXCLUDED.some((s) => lowerId.includes(s))) continue;
    const inputs = strings(item.input_modalities), outputs = strings(item.output_modalities);
    if ((inputs && !inputs.includes("text")) || (outputs && !outputs.includes("text"))) continue;
    const red = lowerId.includes("abliterated");
    const rawName = typeof item.name === "string" ? item.name.trim() : "";
    const known = NEAR_CATALOG.find((m) => m.id === id);
    const name = known?.name ?? (rawName ? (red && !rawName.toLowerCase().includes("red") ? rawName.replace(/ Abliterated/gi, " (Red)") : rawName) : lastSegment(id));
    const pricing = record(item.pricing), features = strings(item.supported_features) ?? [];
    parsed.push({
      id, name, contextLength: Number.isInteger(item.context_length) ? (item.context_length as number) : null,
      input: numeric(pricing?.input), output: numeric(pricing?.output),
      images: inputs?.includes("image") ?? false, tools: features.includes("tools"), red,
    });
  }
  if (!parsed.length) throw new Error("NEAR returned no ready Confidential TEE models");
  return parsed.sort((a, b) => {
    if (a.red !== b.red) return a.red ? 1 : -1;
    const ia = NEAR_ORDER.indexOf(a.id), ib = NEAR_ORDER.indexOf(b.id);
    if (ia >= 0 && ib >= 0) return ia - ib;
    if (ia >= 0) return -1;
    if (ib >= 0) return 1;
    return a.name.localeCompare(b.name, undefined, { numeric: true });
  });
}

export function nearRows(models: NearModel[]): ModelRow[] {
  return models.map((m) => {
    const parts: string[] = [];
    if (m.contextLength && m.contextLength > 0) {
      parts.push(m.contextLength >= 1_000_000
        ? `${Number.isInteger(m.contextLength / 1_048_576) ? m.contextLength / 1_048_576 : (m.contextLength / 1_048_576).toFixed(1)}M ctx`
        : `${Math.floor(m.contextLength / 1024)}K ctx`);
    }
    if (m.input !== null && m.output !== null) parts.push(`$${m.input.toFixed(2)} / $${m.output.toFixed(2)} per 1M`);
    if (m.images) parts.push("Vision");
    if (m.tools) parts.push("Tools");
    if (m.red) parts.push("NEAR AI Red");
    return { id: m.id, name: m.name, detail: parts.join(" · ") || "Confidential TEE" };
  });
}

// Venice
export type VeniceTier = "Anonymous" | "Private" | "TEE";
export interface VeniceModel { id: string; name: string; tier: VeniceTier; offline: boolean; remapped: boolean; input: number; output: number; }

export function parseVeniceModels(raw: unknown): VeniceModel[] {
  const data = record(raw)?.data;
  if (!Array.isArray(data)) throw new Error("the model list did not read");
  return data.flatMap((v): VeniceModel[] => {
    const entry = record(v), spec = record(entry?.model_spec), cap = record(spec?.capabilities), pricing = record(spec?.pricing);
    const input = record(pricing?.input)?.usd, output = record(pricing?.output)?.usd;
    const dep = spec?.deprecation == null ? null : record(spec.deprecation);
    if (!entry || !spec || typeof entry.id !== "string" || entry.type !== "text" || typeof spec.name !== "string"
      || (spec.privacy !== "private" && spec.privacy !== "anonymized") || typeof spec.offline !== "boolean"
      || !Number.isInteger(spec.availableContextTokens) || typeof cap?.supportsTeeAttestation !== "boolean"
      || typeof input !== "number" || typeof output !== "number" || (dep !== null && typeof dep.autoRemap !== "boolean")) return [];
    return [{
      id: entry.id, name: spec.name, offline: spec.offline, remapped: dep?.autoRemap === true, input, output,
      tier: cap.supportsTeeAttestation ? "TEE" : spec.privacy === "private" ? "Private" : "Anonymous",
    }];
  });
}

const veniceOffered = (models: VeniceModel[], allTiers: boolean) => models.filter((m) => !m.remapped && (m.tier !== "Anonymous" || allTiers));
export const veniceRows = (models: VeniceModel[], allTiers: boolean): ModelRow[] =>
  veniceOffered(models, allTiers).filter((m) => !m.offline).map((m) => ({ id: m.id, name: m.name, detail: `${m.tier} · ${price(m.input, m.output)}` }));
export function veniceDefault(models: VeniceModel[] | null, picked: string | undefined, allTiers: boolean): string | undefined {
  if (models === null) return picked;
  const offered = veniceOffered(models, allTiers);
  return picked && offered.some((m) => m.id === picked) ? picked : (offered.find((m) => !m.offline) ?? offered[0])?.id;
}

// Boundless
export interface BoundlessModel { id: string; input: number; output: number; }
export const BOUNDLESS_DEFAULT_MODEL = "deepseek/deepseek-v4-flash-0731";

export function parseBoundlessModels(raw: unknown): BoundlessModel[] {
  const data = record(raw)?.data;
  if (!Array.isArray(data)) throw new Error("the provider's models did not read");
  return data.flatMap((v): BoundlessModel[] => {
    const entry = record(v);
    if (!entry || typeof entry.id !== "string") throw new Error("the provider's models did not read");
    if (entry.pricing == null) return [];
    const pricing = record(entry.pricing);
    if (typeof pricing?.input !== "number" || typeof pricing.output !== "number") throw new Error("the provider's models did not read");
    return [{ id: entry.id, input: pricing.input, output: pricing.output }];
  });
}
export const boundlessRows = (models: BoundlessModel[]): ModelRow[] =>
  [...models].sort((a, b) => a.output - b.output).map((m) => ({ id: m.id, name: m.id, detail: price(m.input, m.output) }));

// zkAPI
export interface ZkapiModel { id: string; cap: number; }
const ZKAPI_PREFERRED = ["anthropic/claude-sonnet-5.5", "anthropic/claude-haiku-5.5", "openai/gpt-5.6-terra", "openai/gpt-5.6-luna", "x-ai/grok-4.7", "google/gemini-3.8-flash", "deepseek/deepseek-v4.1-flash", "qwen/qwen3.8-flash"];
const ZKAPI_RECOMMENDED = ["anthropic/claude-fable-5.2", "anthropic/claude-opus-5.5", "anthropic/claude-sonnet-5.5", "openai/gpt-5.6-terra-pro", "openai/gpt-5.6-sol", "openai/gpt-5.6-terra", "x-ai/grok-4.7", "qwen/qwen3.8-max-prime", "anthropic/claude-haiku-5.5", "openai/gpt-5.6-luna", "google/gemini-3.8-flash", "deepseek/deepseek-v4.1-flash"];

export function parseZkapiModels(raw: unknown): ZkapiModel[] {
  const data = record(raw)?.data;
  if (!Array.isArray(data)) throw new Error("the model list did not read");
  return data.map((v) => {
    const entry = record(v), cap = entry?.oaRequestLimitMicroUsd;
    if (!entry || typeof entry.id !== "string" || typeof cap !== "number" || !Number.isInteger(cap) || cap < 0) throw new Error("the model list did not read");
    return { id: entry.id, cap };
  });
}
export function zkapiRows(models: ZkapiModel[]): ModelRow[] {
  const rec = ZKAPI_RECOMMENDED.flatMap((id) => models.filter((m) => m.id === id).slice(0, 1));
  const rest = models.filter((m) => !ZKAPI_RECOMMENDED.includes(m.id));
  const f = usd(2, 2);
  return [...rec, ...rest].map((m) => ({ id: m.id, name: m.id, detail: `${f.format(m.cap / 1_000_000)} temporary hold` }));
}
export function zkapiDefault(models: ZkapiModel[] | null, picked: string | undefined): string | undefined {
  if (models === null) return undefined;
  if (picked && models.some((m) => m.id === picked)) return picked;
  return ZKAPI_PREFERRED.find((id) => models.some((m) => m.id === id))
    ?? models.reduce<ZkapiModel | undefined>((least, m) => (!least || m.cap < least.cap ? m : least), undefined)?.id;
}

// Surplus Intelligence
export interface SurplusModel { id: string; name: string; input: number | null; output: number | null; discountPct: number | null; zdr: boolean; contextLength: number | null; }
export const SURPLUS_DEFAULT_MODEL = "openai/gpt-4o-mini";
export const SURPLUS_CATALOG: SurplusModel[] = [
  { id: "openai/gpt-4o-mini", name: "GPT-4o Mini", input: 0.09, output: 0.36, discountPct: 40, zdr: true, contextLength: 128_000 },
  { id: "anthropic/claude-sonnet-4", name: "Claude Sonnet 4", input: 1.95, output: 9.75, discountPct: 35, zdr: true, contextLength: 200_000 },
  { id: "deepseek/deepseek-r1", name: "DeepSeek R1", input: 0.28, output: 1.1, discountPct: 49, zdr: true, contextLength: 128_000 },
  { id: "meta-llama/llama-3.3-70b-instruct", name: "Llama 3.3 70B Instruct", input: 0.16, output: 0.24, discountPct: 60, zdr: true, contextLength: 131_072 },
  { id: "qwen/qwen3-235b-a22b", name: "Qwen3 235B A22B", input: 0.22, output: 0.9, discountPct: 51, zdr: true, contextLength: 131_072 },
];

export function parseSurplusModels(raw: unknown): SurplusModel[] {
  const root = record(raw);
  const items = Array.isArray(raw) ? raw : Array.isArray(root?.data) ? (root.data as unknown[]) : [];
  const seen = new Set<string>(), parsed: SurplusModel[] = [];
  for (const v of items) {
    const item = record(v), id = item?.id;
    if (!item || typeof id !== "string" || !id || seen.has(id)) continue;
    seen.add(id);
    const pricing = record(item.pricing);
    const rawName = typeof item.displayName === "string" ? item.displayName.trim() : typeof item.name === "string" ? item.name.trim() : "";
    parsed.push({
      id, name: rawName || lastSegment(id),
      input: numeric(item.surplusInputUsdPerMtok) ?? numeric(item.surplus_input_usd_per_mtok) ?? numeric(pricing?.input) ?? numeric(pricing?.prompt),
      output: numeric(item.surplusOutputUsdPerMtok) ?? numeric(item.surplus_output_usd_per_mtok) ?? numeric(pricing?.output) ?? numeric(pricing?.completion),
      discountPct: numeric(item.discountPct) ?? numeric(item.discount_pct),
      zdr: typeof item.zdrSupported === "boolean" ? item.zdrSupported : typeof item.zdr === "boolean" ? item.zdr : true,
      contextLength: Number.isInteger(item.contextLength) ? (item.contextLength as number) : Number.isInteger(item.context_length) ? (item.context_length as number) : null,
    });
  }
  return parsed.length ? parsed : SURPLUS_CATALOG;
}

export const surplusRows = (models: SurplusModel[]): ModelRow[] =>
  models.map((m) => {
    const parts: string[] = [];
    if (m.discountPct && m.discountPct > 0) parts.push(`${Math.round(m.discountPct)}% off`);
    if (m.zdr) parts.push("ZDR");
    if (m.input !== null && m.output !== null) parts.push(price(m.input, m.output));
    return { id: m.id, name: `${m.name} (${m.id})`, detail: parts.join(" · ") || "Surplus Intelligence" };
  });

export const localModelName = (model: string) => lastSegment(model).replace(/\.gguf/gi, "").replaceAll("_", " ");
