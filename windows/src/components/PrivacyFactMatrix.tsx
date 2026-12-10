import type { CloudPrivacyTag, EvaluatedProviderModeDto, PrivacyTagMetaDto, ProviderDefinitionDto } from "../types/cloak";

export const PRIVACY_TAG_FALLBACK: Record<CloudPrivacyTag, PrivacyTagMetaDto> = {
  unlinkable: { id: "unlinkable", label: "Unlinkable", tooltip: "Cloak does not send a reusable account, API key, or wallet identity with each inference request.", lightHex: "#CC79A7", darkHex: "#E6A4D0" },
  anonNet: { id: "anonNet", label: "Anon Net", tooltip: "The inference endpoint does not directly learn your source IP because Cloak routes through Tor or an oblivious relay.", lightHex: "#E69F00", darkHex: "#F4B942" },
  e2ee: { id: "e2ee", label: "E2EE", tooltip: "Your prompt is encrypted on your device to the model-serving enclave, not merely protected by website TLS.", lightHex: "#0072B2", darkHex: "#56B4E9" },
  attested: { id: "attested", label: "Attested", tooltip: "Cloak locally verifies hardware-backed evidence binding the protected execution environment to the key it trusts.", lightHex: "#009E73", darkHex: "#35C49A" },
  zdr: { id: "zdr", label: "ZDR", tooltip: "This mode is configured not to retain prompt or response content after processing, failing closed if unavailable.", lightHex: "#D55E00", darkHex: "#FF7A59" },
  standard: { id: "standard", label: "Standard", tooltip: "Normal account or API inference over HTTPS; no stronger privacy property above is enforced by Cloak for this mode.", lightHex: "#6B7280", darkHex: "#AAB2BF" },
};

const camelLabel = (s: string) => s.replace(/([A-Z])/g, " $1").replace(/^./, (c) => c.toUpperCase());
const RETENTION_LABELS: Record<string, string> = {
  localOnly: "Local only (nothing leaves this device)", zeroRetentionVerified: "Zero retention (verified)",
  zeroRetentionContract: "Zero retention (by contract)", safetyRetentionPossible: "ZDR requested · Safety Retention possible",
};
const retentionLabel = (k: ProviderDefinitionDto["privacyMatrix"]["retentionPolicy"]["kind"]) =>
  typeof k === "object" && k && "transientWithErrorLogException" in k
    ? `Transient (${k.transientWithErrorLogException.days}-day error-log exception)`
    : (RETENTION_LABELS[k] ?? "Provider standard / unverified");

export function ProviderPrivacyModes({ modes }: { modes: EvaluatedProviderModeDto[] }) {
  if (!modes.length) return null;
  return (
    <div className="space-y-1.5 border-t border-hairline/60 pt-2">
      <p className="text-[11px] font-semibold text-muted">Modes &amp; Enforced Properties</p>
      {modes.map((m) => <div key={m.id} className="space-y-0.5"><div className="flex flex-wrap items-center gap-1.5">
        <span className={`text-[11.5px] font-medium ${m.runnable ? "text-ink" : "text-muted"}`}>{m.label}</span>
        {m.enforcedTags.map((t) => { const x = PRIVACY_TAG_FALLBACK[t]; return <span key={t} title={x.tooltip} className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10.5px] font-semibold" style={{ backgroundColor: `${x.darkHex}26`, color: x.darkHex }}><span aria-hidden="true" className="h-1.5 w-1.5 rounded-full" style={{ backgroundColor: x.darkHex }} />{x.label}</span>; })}
        {m.upstreamTags.map((t) => { const x = PRIVACY_TAG_FALLBACK[t]; return <span key={`u-${t}`} title="Supported upstream by the provider, not yet verified/enforced by Cloak." className="inline-flex items-center rounded-full border border-dashed px-2 py-0.5 text-[10.5px] text-muted" style={{ borderColor: `${x.darkHex}88` }}>{x.label} · Upstream</span>; })}
        {m.nonPrivacyBadge && <span className="inline-flex items-center rounded-full bg-subtle px-2 py-0.5 text-[10.5px] text-sec">{m.nonPrivacyBadge}</span>}
      </div>{m.caveat && <p className="text-[10.5px] text-muted [overflow-wrap:anywhere]">{m.caveat}</p>}</div>)}
    </div>
  );
}

/** Honest 6-axis Privacy Fact Matrix: never collapses independent trust axes into a single badge. */
export function PrivacyFactMatrix({ def, disclaimer, modes }: { def: ProviderDefinitionDto; disclaimer?: string | null; modes?: EvaluatedProviderModeDto[] }) {
  const m = def.privacyMatrix;
  const rows: Array<[string, string]> = [
    ["Execution location", camelLabel(m.executionLocation)], ["Account linkage", camelLabel(m.accountLinkage)],
    ["Retention policy", retentionLabel(m.retentionPolicy.kind)], ["Plaintext access", camelLabel(m.plaintextAccess)],
    ["Verification", camelLabel(m.verificationStatus)], ["Cancellation", camelLabel(def.cancellationSemantics)],
  ];
  return (
    <div className="rounded-[8px] border border-hairline bg-card/60 p-3 space-y-1.5 text-[12px]">
      <div className="flex flex-wrap min-w-0 items-center justify-between gap-2"><span className="min-w-0 font-semibold [overflow-wrap:anywhere]">Privacy Fact Matrix · {def.displayName}</span><span className="shrink-0 text-[11px] text-muted">Tor: {camelLabel(def.torSupport)}</span></div>
      <dl className="grid grid-cols-1 sm:grid-cols-2 gap-x-4 gap-y-1">{rows.map(([k, v]) => <div key={k} className="flex items-baseline justify-between gap-2 border-b border-hairline/40 pb-0.5"><dt className="shrink-0 text-muted">{k}</dt><dd className="min-w-0 font-medium text-right [overflow-wrap:anywhere]">{v}</dd></div>)}</dl>
      {modes && modes.length > 0 && <ProviderPrivacyModes modes={modes} />}
      <p className="min-w-0 text-[11px] text-muted [overflow-wrap:anywhere]">Policy source: {m.retentionPolicy.policySource} (checked {m.retentionPolicy.checkedAt})</p>
      {disclaimer && <p className="text-[11px] text-warn font-medium [overflow-wrap:anywhere]">{disclaimer}</p>}
    </div>
  );
}
