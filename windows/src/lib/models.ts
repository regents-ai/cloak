import type { DoorRoute } from "../types/cloak";

/** A cloud provider whose model list Cloak reads from the provider. */
export type CloudRoute = Exclude<DoorRoute, "local">;

/** One row in a model picker: what is sent, what is shown, and the line under it. */
export interface ModelRow {
  id: string;
  name: string;
  detail: string;
}

// ---------------------------------------------------------------------------
// NEAR (the Mac's Near.swift and NearMode.swift)
// ---------------------------------------------------------------------------

export interface NearModel {
  id: string;
  name: string;
  contextLength: number | null;
  input: number | null;
  output: number | null;
  images: boolean;
  tools: boolean;
  red: boolean;
}

/** The NEAR model a chat uses until another is chosen. */
export const NEAR_DEFAULT_MODEL = "Qwen/Qwen3.8-27B";

/** NEAR's verified models, shown before the live list loads and kept when it fails. */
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
  "Qwen/Qwen3.8-27B",
  "z-ai/glm-5.3-flash",
  "deepseek-ai/DeepSeek-V4.1-Flash-1017",
  "Qwen/Qwen3.6-35B-A3B-FP8",
  "Qwen/Qwen3-VL-30B-A3B-Instruct",
  "Qwen/Qwen3.8-27B-abliterated",
  "deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated",
];

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function strings(value: unknown): string[] | null {
  return Array.isArray(value) && value.every((v) => typeof v === "string")
    ? value.map((v: string) => v.toLowerCase())
    : null;
}

function numeric(value: unknown): number | null {
  if (typeof value === "number") return value;
  if (typeof value === "string" && value.trim() !== "" && Number.isFinite(Number(value))) return Number(value);
  return null;
}

function lastSegment(id: string): string {
  return id.split("/").filter(Boolean).pop() ?? id;
}

/** Ready Confidential TEE chat models owned by NEAR, from NEAR's `/v1/models` answer. */
export function parseNearModels(raw: unknown): NearModel[] {
  const root = record(raw);
  const items = Array.isArray(raw) ? raw : Array.isArray(root?.data) ? (root.data as unknown[]) : [];
  const seen = new Set<string>();
  const parsed: NearModel[] = [];
  for (const value of items) {
    const item = record(value);
    const id = item?.id;
    if (!item || typeof id !== "string" || id === "" || seen.has(id)) continue;
    seen.add(id);
    if (typeof item.owned_by !== "string" || item.owned_by.toLowerCase() !== "nearai") continue;
    if (item.is_ready === false) continue;
    const lowerId = id.toLowerCase();
    if (NEAR_EXCLUDED.some((s) => lowerId.includes(s))) continue;
    const inputs = strings(item.input_modalities);
    const outputs = strings(item.output_modalities);
    if (inputs && !inputs.includes("text")) continue;
    if (outputs && !outputs.includes("text")) continue;

    const red = lowerId.includes("abliterated");
    const rawName = typeof item.name === "string" ? item.name.trim() : "";
    const known = NEAR_CATALOG.find((m) => m.id === id);
    const name = known
      ? known.name
      : rawName
        ? red && !rawName.toLowerCase().includes("red")
          ? rawName.replace(/ Abliterated/gi, " (Red)")
          : rawName
        : lastSegment(id);
    const pricing = record(item.pricing);
    const features = strings(item.supported_features) ?? [];
    parsed.push({
      id,
      name,
      contextLength: Number.isInteger(item.context_length) ? (item.context_length as number) : null,
      input: numeric(pricing?.input),
      output: numeric(pricing?.output),
      images: inputs?.includes("image") ?? false,
      tools: features.includes("tools"),
      red,
    });
  }
  if (parsed.length === 0) throw new Error("NEAR returned no ready Confidential TEE models");
  return parsed.sort((a, b) => {
    if (a.red !== b.red) return a.red ? 1 : -1;
    const ia = NEAR_ORDER.indexOf(a.id);
    const ib = NEAR_ORDER.indexOf(b.id);
    if (ia >= 0 && ib >= 0) return ia - ib;
    if (ia >= 0) return -1;
    if (ib >= 0) return 1;
    return a.name.localeCompare(b.name, undefined, { numeric: true });
  });
}

function nearSummary(m: NearModel): string {
  const parts: string[] = [];
  if (m.contextLength && m.contextLength > 0) {
    if (m.contextLength >= 1_000_000) {
      const millions = m.contextLength / 1_048_576;
      parts.push(Number.isInteger(millions) ? `${millions}M ctx` : `${millions.toFixed(1)}M ctx`);
    } else {
      parts.push(`${Math.floor(m.contextLength / 1024)}K ctx`);
    }
  }
  if (m.input !== null && m.output !== null) {
    parts.push(`$${m.input.toFixed(2)} / $${m.output.toFixed(2)} per 1M`);
  }
  if (m.images) parts.push("Vision");
  if (m.tools) parts.push("Tools");
  if (m.red) parts.push("NEAR AI Red");
  return parts.join(" · ");
}

export function nearRows(models: NearModel[]): ModelRow[] {
  return models.map((m) => ({ id: m.id, name: m.name, detail: nearSummary(m) || "Confidential TEE" }));
}

// ---------------------------------------------------------------------------
// Venice (the Mac's Venice.swift and VeniceMode.swift)
// ---------------------------------------------------------------------------

export type VeniceTier = "Anonymous" | "Private" | "TEE";

export interface VeniceModel {
  id: string;
  name: string;
  tier: VeniceTier;
  offline: boolean;
  remapped: boolean;
  input: number;
  output: number;
}

/** Venice's text models, from `GET /models?type=text`. An entry that does not read is left out. */
export function parseVeniceModels(raw: unknown): VeniceModel[] {
  const data = record(raw)?.data;
  if (!Array.isArray(data)) throw new Error("the model list did not read");
  return data.flatMap((value): VeniceModel[] => {
    const entry = record(value);
    const spec = record(entry?.model_spec);
    const capabilities = record(spec?.capabilities);
    const pricing = record(spec?.pricing);
    const input = record(pricing?.input)?.usd;
    const output = record(pricing?.output)?.usd;
    const deprecation = spec?.deprecation === undefined || spec.deprecation === null ? null : record(spec.deprecation);
    if (
      !entry || !spec ||
      typeof entry.id !== "string" ||
      entry.type !== "text" ||
      typeof spec.name !== "string" ||
      (spec.privacy !== "private" && spec.privacy !== "anonymized") ||
      typeof spec.offline !== "boolean" ||
      !Number.isInteger(spec.availableContextTokens) ||
      typeof capabilities?.supportsTeeAttestation !== "boolean" ||
      typeof input !== "number" ||
      typeof output !== "number" ||
      (deprecation !== null && typeof deprecation.autoRemap !== "boolean")
    ) {
      return [];
    }
    return [{
      id: entry.id,
      name: spec.name,
      tier: capabilities.supportsTeeAttestation ? "TEE" : spec.privacy === "private" ? "Private" : "Anonymous",
      offline: spec.offline,
      remapped: deprecation?.autoRemap === true,
      input,
      output,
    }];
  });
}

/** Private and TEE models, and Anonymous ones with Show all Venice tiers, never remapped: the ones a Venice chat may use. */
function veniceOffered(models: VeniceModel[], allTiers: boolean): VeniceModel[] {
  return models.filter((m) => !m.remapped && (m.tier !== "Anonymous" || allTiers));
}

export function veniceRows(models: VeniceModel[], allTiers: boolean): ModelRow[] {
  return veniceOffered(models, allTiers)
    .filter((m) => !m.offline)
    .map((m) => ({ id: m.id, name: m.name, detail: `${m.tier} · ${price(m.input, m.output)}` }));
}

/** The chosen model while Venice still offers it, otherwise the first offered one. */
export function veniceDefault(
  models: VeniceModel[] | null,
  picked: string | undefined,
  allTiers: boolean,
): string | undefined {
  if (models === null) return picked;
  const offered = veniceOffered(models, allTiers);
  if (picked && offered.some((m) => m.id === picked)) return picked;
  return (offered.find((m) => !m.offline) ?? offered[0])?.id;
}

// ---------------------------------------------------------------------------
// Boundless (the Mac's Wallet.swift and Remote.swift)
// ---------------------------------------------------------------------------

export interface BoundlessModel {
  id: string;
  input: number;
  output: number;
}

/** The Boundless model until another is chosen. */
export const BOUNDLESS_DEFAULT_MODEL = "deepseek/deepseek-v4-flash-0731";

/** Priced models from Boundless's `/v1/models` answer. */
export function parseBoundlessModels(raw: unknown): BoundlessModel[] {
  const data = record(raw)?.data;
  if (!Array.isArray(data)) throw new Error("the provider's models did not read");
  return data.flatMap((value): BoundlessModel[] => {
    const entry = record(value);
    if (!entry || typeof entry.id !== "string") throw new Error("the provider's models did not read");
    if (entry.pricing === undefined || entry.pricing === null) return [];
    const pricing = record(entry.pricing);
    if (typeof pricing?.input !== "number" || typeof pricing.output !== "number") {
      throw new Error("the provider's models did not read");
    }
    return [{ id: entry.id, input: pricing.input, output: pricing.output }];
  });
}

export function boundlessRows(models: BoundlessModel[]): ModelRow[] {
  return [...models]
    .sort((a, b) => a.output - b.output)
    .map((m) => ({ id: m.id, name: m.id, detail: price(m.input, m.output) }));
}

// ---------------------------------------------------------------------------
// zkAPI (the Mac's Payer.swift and Pay.swift)
// ---------------------------------------------------------------------------

export interface ZkapiModel {
  id: string;
  /** The most one request may cost, in millionths of a dollar. */
  cap: number;
}

const ZKAPI_PREFERRED = [
  "anthropic/claude-sonnet-5.5",
  "anthropic/claude-haiku-5.5",
  "openai/gpt-5.6-terra",
  "openai/gpt-5.6-luna",
  "x-ai/grok-4.7",
  "google/gemini-3.8-flash",
  "deepseek/deepseek-v4.1-flash",
  "qwen/qwen3.8-flash",
];

const ZKAPI_RECOMMENDED = [
  "anthropic/claude-fable-5.2",
  "anthropic/claude-opus-5.5",
  "anthropic/claude-sonnet-5.5",
  "openai/gpt-5.6-terra-pro",
  "openai/gpt-5.6-sol",
  "openai/gpt-5.6-terra",
  "x-ai/grok-4.7",
  "qwen/qwen3.8-max-prime",
  "anthropic/claude-haiku-5.5",
  "openai/gpt-5.6-luna",
  "google/gemini-3.8-flash",
  "deepseek/deepseek-v4.1-flash",
];

/** The service's models from zkAPI's `/v1/models` answer. */
export function parseZkapiModels(raw: unknown): ZkapiModel[] {
  const data = record(raw)?.data;
  if (!Array.isArray(data)) throw new Error("the model list did not read");
  return data.map((value) => {
    const entry = record(value);
    const cap = entry?.oaRequestLimitMicroUsd;
    if (!entry || typeof entry.id !== "string" || typeof cap !== "number" || !Number.isInteger(cap) || cap < 0) {
      throw new Error("the model list did not read");
    }
    return { id: entry.id, cap };
  });
}

export function zkapiRows(models: ZkapiModel[]): ModelRow[] {
  const recommended = ZKAPI_RECOMMENDED.flatMap((id) => models.filter((m) => m.id === id).slice(0, 1));
  const rest = models.filter((m) => !ZKAPI_RECOMMENDED.includes(m.id));
  return [...recommended, ...rest].map((m) => ({
    id: m.id,
    name: m.id,
    detail: `${usd(2, 2).format(m.cap / 1_000_000)} temporary hold`,
  }));
}

/** The chosen model while listed, else the first listed preferred one, else the one whose requests cost least at most. */
export function zkapiDefault(models: ZkapiModel[] | null, picked: string | undefined): string | undefined {
  if (models === null) return undefined;
  if (picked && models.some((m) => m.id === picked)) return picked;
  const preferred = ZKAPI_PREFERRED.find((id) => models.some((m) => m.id === id));
  if (preferred) return preferred;
  return models.reduce<ZkapiModel | undefined>((least, m) => (least === undefined || m.cap < least.cap ? m : least), undefined)?.id;
}

// ---------------------------------------------------------------------------
// Surplus Intelligence (@AskSurplus — macOS 0.7.1 parity)
// ---------------------------------------------------------------------------

export interface SurplusModel {
  id: string;
  name: string;
  input: number | null;
  output: number | null;
  discountPct: number | null;
  zdr: boolean;
  contextLength: number | null;
}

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
  const seen = new Set<string>();
  const parsed: SurplusModel[] = [];
  for (const value of items) {
    const item = record(value);
    const id = item?.id;
    if (!item || typeof id !== "string" || id === "" || seen.has(id)) continue;
    seen.add(id);
    const pricing = record(item.pricing);
    const input =
      numeric(item.surplusInputUsdPerMtok) ??
      numeric(item.surplus_input_usd_per_mtok) ??
      numeric(pricing?.input) ??
      numeric(pricing?.prompt);
    const output =
      numeric(item.surplusOutputUsdPerMtok) ??
      numeric(item.surplus_output_usd_per_mtok) ??
      numeric(pricing?.output) ??
      numeric(pricing?.completion);
    const discountPct = numeric(item.discountPct) ?? numeric(item.discount_pct);
    const zdr =
      typeof item.zdrSupported === "boolean"
        ? item.zdrSupported
        : typeof item.zdr === "boolean"
          ? item.zdr
          : true;
    const rawName =
      typeof item.displayName === "string"
        ? item.displayName.trim()
        : typeof item.name === "string"
          ? item.name.trim()
          : "";
    parsed.push({
      id,
      name: rawName || lastSegment(id),
      input,
      output,
      discountPct,
      zdr,
      contextLength:
        Number.isInteger(item.contextLength)
          ? (item.contextLength as number)
          : Number.isInteger(item.context_length)
            ? (item.context_length as number)
            : null,
    });
  }
  return parsed.length > 0 ? parsed : SURPLUS_CATALOG;
}

export function surplusRows(models: SurplusModel[]): ModelRow[] {
  return models.map((m) => {
    const parts: string[] = [];
    if (m.discountPct !== null && m.discountPct > 0) parts.push(`${Math.round(m.discountPct)}% off`);
    if (m.zdr) parts.push("ZDR");
    if (m.input !== null && m.output !== null) parts.push(price(m.input, m.output));
    return {
      id: m.id,
      name: `${m.name} (${m.id})`,
      detail: parts.join(" · ") || "Surplus Intelligence",
    };
  });
}

// ---------------------------------------------------------------------------
// Shared wording
// ---------------------------------------------------------------------------

function usd(min: number, max: number): Intl.NumberFormat {
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: min,
    maximumFractionDigits: max,
  });
}

function price(input: number, output: number): string {
  const dollars = usd(2, 4);
  return `${dollars.format(input)} in · ${dollars.format(output)} out per 1M tokens`;
}

/** A local model's name as the picker shows it: its last path part, without `.gguf`. */
export function localModelName(model: string): string {
  return lastSegment(model).replace(/\.gguf/gi, "").replaceAll("_", " ");
}
