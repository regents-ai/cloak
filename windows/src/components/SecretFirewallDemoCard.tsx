import { useState } from "react";
import { CheckCircle2, FlaskConical } from "lucide-react";
import type { SecretFirewallDemoResult } from "../types/cloak";
import { cloakIpc } from "../lib/ipc";
import { useAsyncAction } from "../lib/hooks";
import { StatusPill } from "./Controls";

export function SecretFirewallDemoCard({ onAnnounce }: { onAnnounce: (msg: string) => void }) {
  const [result, setResult] = useState<SecretFirewallDemoResult | null>(null);
  const runDemo = useAsyncAction(async () => {
    const res = await cloakIpc.runSecretFirewallDemo();
    setResult(res);
    onAnnounce(res.summary);
  });

  const ok = Boolean(result?.secretBlocked && result?.piiRoundtripExact);

  return (
    <div className="border-t border-hairline pt-3.5 space-y-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-0.5">
          <div className="flex items-center gap-1.5">
            <FlaskConical aria-hidden="true" className="h-3.5 w-3.5 text-sec" />
            <span className="text-[13px] font-semibold">Secret &amp; PII Self-Test</span>
          </div>
          <p className="text-[12px] text-sec">
            Checks Privacy Shield in memory with sample Stripe/AWS credentials and reversible PII masking without any network call.
          </p>
        </div>
        <button type="button" className="cloak-btn-secondary shrink-0" disabled={runDemo.busy} onClick={() => void runDemo.run()}>
          {runDemo.busy ? "Testing…" : "Test Secret Block"}
        </button>
      </div>

      {result && (
        <div role="status" className={`rounded-[8px] bg-subtle border p-3 space-y-2 text-[12px] ${ok ? "border-hairline" : "border-err-border"}`}>
          <p className="flex items-center gap-1.5 font-medium">
            <CheckCircle2 aria-hidden="true" className={`h-4 w-4 shrink-0 ${ok ? "text-ok" : "text-err"}`} />
            <span>{result.summary}</span>
          </p>
          {result.detectedSecretKinds.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              {result.detectedSecretKinds.map((kind) => <StatusPill key={kind} tone="red">Blocked: {kind}</StatusPill>)}
              <span className="text-[11px] tabular-nums text-muted">{result.bytesSent} bytes sent</span>
            </div>
          )}
          <div className="space-y-1 font-mono-cloak text-[11px] text-sec">
            <p><strong className="text-ink">Masked:</strong> {result.maskedPiiOutput}</p>
            <p><strong className="text-ink">Restored:</strong> {result.restoredPiiOutput}</p>
          </div>
        </div>
      )}

      {runDemo.error && <p role="alert" className="text-[12px] text-err">{runDemo.error}</p>}
    </div>
  );
}
