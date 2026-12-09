import type { ProviderDefinitionDto } from "../types/cloak";

const camelLabel = (s: string) => s.replace(/([A-Z])/g, " $1").replace(/^./, (c) => c.toUpperCase());

function retentionLabel(kind: ProviderDefinitionDto["privacyMatrix"]["retentionPolicy"]["kind"]): string {
  if (typeof kind === "object" && kind && "transientWithErrorLogException" in kind) {
    return `Transient (${kind.transientWithErrorLogException.days}-day error-log exception)`;
  }
  switch (kind) {
    case "localOnly": return "Local only (nothing leaves this device)";
    case "zeroRetentionVerified": return "Zero retention (verified)";
    case "zeroRetentionContract": return "Zero retention (by contract)";
    case "safetyRetentionPossible": return "ZDR requested · Safety Retention possible";
    default: return "Provider standard / unverified";
  }
}

/** Honest 6-axis Privacy Fact Matrix: never collapses independent trust axes into a single badge. */
export function PrivacyFactMatrix({ def, disclaimer }: { def: ProviderDefinitionDto; disclaimer?: string | null }) {
  const m = def.privacyMatrix;
  const rows: Array<[string, string]> = [
    ["Execution location", camelLabel(m.executionLocation)],
    ["Account linkage", camelLabel(m.accountLinkage)],
    ["Retention policy", retentionLabel(m.retentionPolicy.kind)],
    ["Plaintext access", camelLabel(m.plaintextAccess)],
    ["Verification", camelLabel(m.verificationStatus)],
    ["Cancellation", camelLabel(def.cancellationSemantics)],
  ];
  return (
    <div className="rounded-[8px] border border-hairline bg-card/60 p-3 space-y-1.5 text-[12px]">
      <div className="flex items-center justify-between gap-2">
        <span className="font-semibold">Privacy Fact Matrix · {def.displayName}</span>
        <span className="text-[11px] text-muted">Tor: {camelLabel(def.torSupport)}</span>
      </div>
      <dl className="grid grid-cols-1 sm:grid-cols-2 gap-x-4 gap-y-1">
        {rows.map(([k, v]) => (
          <div key={k} className="flex items-baseline justify-between gap-2 border-b border-hairline/40 pb-0.5">
            <dt className="text-muted">{k}</dt>
            <dd className="font-medium text-right">{v}</dd>
          </div>
        ))}
      </dl>
      <p className="text-[11px] text-muted">
        Policy source: {m.retentionPolicy.policySource} (checked {m.retentionPolicy.checkedAt})
      </p>
      {disclaimer && <p className="text-[11px] text-amber-500 font-medium">{disclaimer}</p>}
    </div>
  );
}
