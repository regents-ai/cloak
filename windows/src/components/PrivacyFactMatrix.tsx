import type { ProviderDefinitionDto } from "../types/cloak";

const camelLabel = (s: string) => s.replace(/([A-Z])/g, " $1").replace(/^./, (c) => c.toUpperCase());
const RETENTION_LABELS: Record<string, string> = {
  localOnly: "Local only (nothing leaves this device)", zeroRetentionVerified: "Zero retention (verified)",
  zeroRetentionContract: "Zero retention (by contract)", safetyRetentionPossible: "ZDR requested · Safety Retention possible",
};
const retentionLabel = (k: ProviderDefinitionDto["privacyMatrix"]["retentionPolicy"]["kind"]) =>
  typeof k === "object" && k && "transientWithErrorLogException" in k
    ? `Transient (${k.transientWithErrorLogException.days}-day error-log exception)`
    : (RETENTION_LABELS[k] ?? "Provider standard / unverified");

/** Honest 6-axis Privacy Fact Matrix: never collapses independent trust axes into a single badge. */
export function PrivacyFactMatrix({ def, disclaimer }: { def: ProviderDefinitionDto; disclaimer?: string | null }) {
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
      <p className="min-w-0 text-[11px] text-muted [overflow-wrap:anywhere]">Policy source: {m.retentionPolicy.policySource} (checked {m.retentionPolicy.checkedAt})</p>
      {disclaimer && <p className="text-[11px] text-warn font-medium [overflow-wrap:anywhere]">{disclaimer}</p>}
    </div>
  );
}
