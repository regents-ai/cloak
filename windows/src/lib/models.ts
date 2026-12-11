import type { DoorRoute } from "../types/cloak";

export type CloudRoute = Exclude<DoorRoute, "local">;
export interface ModelRow { id: string; name: string; detail: string; }
export type VeniceTier = "Anonymous" | "Private" | "TEE";
export interface NearModel { id: string; name: string; contextLength: number | null; input: number | null; output: number | null; images: boolean; tools: boolean; red: boolean; }
export interface VeniceModel { id: string; name: string; tier: VeniceTier; offline: boolean; remapped: boolean; input: number; output: number; }
export interface BoundlessModel { id: string; input: number; output: number; }
export interface ZkapiModel { id: string; cap: number; }
export interface SurplusModel { id: string; name: string; input: number | null; output: number | null; discountPct: number | null; zdr: boolean; contextLength: number | null; }

const rec = (v: unknown): Record<string, unknown> | null => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : null);
const strs = (v: unknown): string[] | null => (Array.isArray(v) && v.every((x) => typeof x === "string") ? v.map((x: string) => x.toLowerCase()) : null);
const num = (v: unknown): number | null => (typeof v === "number" ? v : typeof v === "string" && v.trim() !== "" && Number.isFinite(Number(v)) ? Number(v) : null);
const lastSeg = (id: string) => id.split("/").filter(Boolean).pop() ?? id;
const usd = (min: number, max: number) => new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", minimumFractionDigits: min, maximumFractionDigits: max });
const price = (inp: number, out: number) => `${usd(2, 4).format(inp)} in · ${usd(2, 4).format(out)} out per 1M tokens`;
const requireData = (raw: unknown, msg: string): unknown[] => { const d = rec(raw)?.data; if (!Array.isArray(d)) throw new Error(msg); return d; };
const row = (id: string, name: string, parts: Array<string | false | 0 | null | undefined>, fallback = ""): ModelRow => ({ id, name, detail: parts.filter(Boolean).join(" · ") || fallback });
function uniqueItems(raw: unknown): Array<[string, Record<string, unknown>]> {
  const items = Array.isArray(raw) ? raw : Array.isArray(rec(raw)?.data) ? (rec(raw)!.data as unknown[]) : [], seen = new Set<string>(), out: Array<[string, Record<string, unknown>]> = [];
  for (const v of items) { const item = rec(v), id = item?.id; if (item && typeof id === "string" && id && !seen.has(id)) { seen.add(id); out.push([id, item]); } }
  return out;
}

export const NEAR_DEFAULT_MODEL = "Qwen/Qwen3.8-27B";
export const NEAR_CATALOG: NearModel[] = (
  [["Qwen/Qwen3.8-27B", "Qwen 3.8 27B", 262_144, 0.04, 1.35, true, false], ["z-ai/glm-5.3-flash", "GLM 5.3 Flash", 1_048_576, 0.08, 0.5, true, false], ["deepseek-ai/DeepSeek-V4.1-Flash-1017", "DeepSeek V4.1 Flash", 1_048_576, 0.3, 1.2, true, false], ["Qwen/Qwen3.6-35B-A3B-FP8", "Qwen 3.6 35B A3B", 262_144, 0.17, 1.1, false, false], ["Qwen/Qwen3.8-27B-abliterated", "Qwen 3.8 27B (Red)", 262_144, 0.04, 1.35, true, true], ["deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated", "DeepSeek V4.1 Flash (Red)", 1_048_576, 0.3, 1.2, true, true]] as const
).map(([id, name, contextLength, input, output, images, red]) => ({ id, name, contextLength, input, output, images, tools: true, red }));
const NEAR_EXCLUDED = ["privacy-filter", "whisper", "embedding", "reranker", "flux", "tts", "audio"];
const NEAR_ORDER = ["Qwen/Qwen3.8-27B", "z-ai/glm-5.3-flash", "deepseek-ai/DeepSeek-V4.1-Flash-1017", "Qwen/Qwen3.6-35B-A3B-FP8", "Qwen/Qwen3-VL-30B-A3B-Instruct", "Qwen/Qwen3.8-27B-abliterated", "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated"];

export function parseNearModels(raw: unknown): NearModel[] {
  const parsed = uniqueItems(raw).flatMap(([id, item]): NearModel[] => {
    const lowerId = id.toLowerCase(), inputs = strs(item.input_modalities), outputs = strs(item.output_modalities);
    if (typeof item.owned_by !== "string" || item.owned_by.toLowerCase() !== "nearai" || item.is_ready === false || NEAR_EXCLUDED.some((s) => lowerId.includes(s)) || (inputs && !inputs.includes("text")) || (outputs && !outputs.includes("text"))) return [];
    const red = lowerId.includes("abliterated"), rawName = typeof item.name === "string" ? item.name.trim() : "", known = NEAR_CATALOG.find((m) => m.id === id);
    const name = known?.name ?? (rawName ? (red && !rawName.toLowerCase().includes("red") ? rawName.replace(/ Abliterated/gi, " (Red)") : rawName) : lastSeg(id));
    const pricing = rec(item.pricing), features = strs(item.supported_features) ?? [];
    return [{ id, name, contextLength: Number.isInteger(item.context_length) ? (item.context_length as number) : null, input: num(pricing?.input), output: num(pricing?.output), images: inputs?.includes("image") ?? false, tools: features.includes("tools"), red }];
  });
  if (!parsed.length) throw new Error("NEAR returned no ready Confidential TEE models");
  return parsed.sort((a, b) => a.red !== b.red ? (a.red ? 1 : -1) : ((ia, ib) => ia >= 0 && ib >= 0 ? ia - ib : ia >= 0 ? -1 : ib >= 0 ? 1 : a.name.localeCompare(b.name, undefined, { numeric: true }))(NEAR_ORDER.indexOf(a.id), NEAR_ORDER.indexOf(b.id)));
}
export const nearRows = (models: NearModel[]): ModelRow[] => models.map((m) => row(m.id, m.name, [
  m.contextLength && m.contextLength > 0 && (m.contextLength >= 1_000_000 ? `${Number.isInteger(m.contextLength / 1_048_576) ? m.contextLength / 1_048_576 : (m.contextLength / 1_048_576).toFixed(1)}M ctx` : `${Math.floor(m.contextLength / 1024)}K ctx`),
  m.input !== null && m.output !== null && `$${m.input.toFixed(2)} / $${m.output.toFixed(2)} per 1M`,
  m.images && "Vision", m.tools && "Tools", m.red && "NEAR AI Red",
], "Confidential TEE"));

export const parseVeniceModels = (raw: unknown): VeniceModel[] => requireData(raw, "the model list did not read").flatMap((v): VeniceModel[] => {
  const entry = rec(v), spec = rec(entry?.model_spec), cap = rec(spec?.capabilities), pricing = rec(spec?.pricing);
  const input = rec(pricing?.input)?.usd, output = rec(pricing?.output)?.usd, dep = spec?.deprecation == null ? null : rec(spec.deprecation);
  if (!entry || !spec || typeof entry.id !== "string" || entry.type !== "text" || typeof spec.name !== "string" || (spec.privacy !== "private" && spec.privacy !== "anonymized") || typeof spec.offline !== "boolean" || !Number.isInteger(spec.availableContextTokens) || typeof cap?.supportsTeeAttestation !== "boolean" || typeof input !== "number" || typeof output !== "number" || (dep !== null && typeof dep.autoRemap !== "boolean")) return [];
  return [{ id: entry.id, name: spec.name, offline: spec.offline, remapped: dep?.autoRemap === true, input, output, tier: cap.supportsTeeAttestation ? "TEE" : spec.privacy === "private" ? "Private" : "Anonymous" }];
});
const veniceOffered = (models: VeniceModel[], allTiers: boolean) => models.filter((m) => !m.remapped && (m.tier !== "Anonymous" || allTiers));
export const veniceRows = (models: VeniceModel[], allTiers: boolean): ModelRow[] => veniceOffered(models, allTiers).filter((m) => !m.offline).map((m) => row(m.id, m.name, [m.tier, price(m.input, m.output)]));
export const veniceDefault = (models: VeniceModel[] | null, picked: string | undefined, allTiers: boolean): string | undefined => {
  if (models === null) return picked;
  const offered = veniceOffered(models, allTiers);
  return picked && offered.some((m) => m.id === picked) ? picked : (offered.find((m) => !m.offline) ?? offered[0])?.id;
};

export const BOUNDLESS_DEFAULT_MODEL = "deepseek/deepseek-v4-flash-0731";
export const PHALA_DEFAULT_MODEL = "qwen/qwen3.8-27b";
export const parseBoundlessModels = (raw: unknown): BoundlessModel[] => {
  const err = "the provider's models did not read";
  return requireData(raw, err).flatMap((v): BoundlessModel[] => {
    const entry = rec(v);
    if (!entry || typeof entry.id !== "string") throw new Error(err);
    if (entry.pricing == null) return [];
    const pricing = rec(entry.pricing);
    if (typeof pricing?.input !== "number" || typeof pricing.output !== "number") throw new Error(err);
    return [{ id: entry.id, input: pricing.input, output: pricing.output }];
  });
};
export const boundlessRows = (models: BoundlessModel[]): ModelRow[] => [...models].sort((a, b) => a.output - b.output).map((m) => row(m.id, m.id, [price(m.input, m.output)]));

const ZKAPI_PREFERRED = ["anthropic/claude-sonnet-5.5", "anthropic/claude-haiku-5.5", "openai/gpt-5.6-terra", "openai/gpt-5.6-luna", "x-ai/grok-4.7", "google/gemini-3.8-flash", "deepseek/deepseek-v4.1-flash", "qwen/qwen3.8-flash"];
const ZKAPI_RECOMMENDED = ["anthropic/claude-fable-5.2", "anthropic/claude-opus-5.5", "anthropic/claude-sonnet-5.5", "openai/gpt-5.6-terra-pro", "openai/gpt-5.6-sol", "openai/gpt-5.6-terra", "x-ai/grok-4.7", "qwen/qwen3.8-max-prime", "anthropic/claude-haiku-5.5", "openai/gpt-5.6-luna", "google/gemini-3.8-flash", "deepseek/deepseek-v4.1-flash"];
export const parseZkapiModels = (raw: unknown): ZkapiModel[] => requireData(raw, "the model list did not read").map((v) => {
  const entry = rec(v), cap = entry?.oaRequestLimitMicroUsd;
  if (!entry || typeof entry.id !== "string" || typeof cap !== "number" || !Number.isInteger(cap) || cap < 0) throw new Error("the model list did not read");
  return { id: entry.id, cap };
});
export const zkapiRows = (models: ZkapiModel[]): ModelRow[] => {
  const f = usd(2, 2);
  return [...ZKAPI_RECOMMENDED.flatMap((id) => models.filter((m) => m.id === id).slice(0, 1)), ...models.filter((m) => !ZKAPI_RECOMMENDED.includes(m.id))].map((m) => row(m.id, m.id, [`${f.format(m.cap / 1_000_000)} temporary hold`]));
};
export const zkapiDefault = (models: ZkapiModel[] | null, picked: string | undefined): string | undefined =>
  models === null ? undefined : picked && models.some((m) => m.id === picked) ? picked
    : ZKAPI_PREFERRED.find((id) => models.some((m) => m.id === id)) ?? models.reduce<ZkapiModel | undefined>((least, m) => (!least || m.cap < least.cap ? m : least), undefined)?.id;

export const SURPLUS_DEFAULT_MODEL = "openai/gpt-4o-mini";
export const SURPLUS_CATALOG: SurplusModel[] = (
  [["openai/gpt-4o-mini", "GPT-4o Mini", 0.09, 0.36, 40, 128_000], ["anthropic/claude-sonnet-4", "Claude Sonnet 4", 1.95, 9.75, 35, 200_000], ["deepseek/deepseek-r1", "DeepSeek R1", 0.28, 1.1, 49, 128_000], ["meta-llama/llama-3.3-70b-instruct", "Llama 3.3 70B Instruct", 0.16, 0.24, 60, 131_072], ["qwen/qwen3-235b-a22b", "Qwen3 235B A22B", 0.22, 0.9, 51, 131_072]] as const
).map(([id, name, input, output, discountPct, contextLength]) => ({ id, name, input, output, discountPct, zdr: true, contextLength }));
export const parseSurplusModels = (raw: unknown): SurplusModel[] => {
  const parsed = uniqueItems(raw).map(([id, item]): SurplusModel => {
    const p = rec(item.pricing), rawName = typeof item.displayName === "string" ? item.displayName.trim() : typeof item.name === "string" ? item.name.trim() : "";
    return {
      id, name: rawName || lastSeg(id),
      input: num(item.surplusInputUsdPerMtok) ?? num(item.surplus_input_usd_per_mtok) ?? num(p?.input) ?? num(p?.prompt),
      output: num(item.surplusOutputUsdPerMtok) ?? num(item.surplus_output_usd_per_mtok) ?? num(p?.output) ?? num(p?.completion),
      discountPct: num(item.discountPct) ?? num(item.discount_pct),
      zdr: typeof item.zdrSupported === "boolean" ? item.zdrSupported : typeof item.zdr === "boolean" ? item.zdr : true,
      contextLength: Number.isInteger(item.contextLength) ? (item.contextLength as number) : Number.isInteger(item.context_length) ? (item.context_length as number) : null,
    };
  });
  return parsed.length ? parsed : SURPLUS_CATALOG;
};
export const surplusRows = (models: SurplusModel[]): ModelRow[] => models.map((m) => row(m.id, `${m.name} (${m.id})`, [m.discountPct && m.discountPct > 0 && `${Math.round(m.discountPct)}% off`, m.zdr && "ZDR", m.input !== null && m.output !== null && price(m.input, m.output)], "Surplus Intelligence"));
export const localModelName = (model: string) => lastSeg(model).replace(/\.gguf/gi, "").replaceAll("_", " ");
