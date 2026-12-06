import { useState } from "react";
import { CheckCircle2, FlaskConical, ShieldCheck } from "lucide-react";
import type { SecretFirewallDemoResult } from "../types/cloak";
import { parityIpc } from "../lib/parityIpc";
import { StatusPill } from "./Controls";

export function SecretFirewallDemoCard({
  onAnnounce,
}: {
  onAnnounce: (msg: string) => void;
}) {
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<SecretFirewallDemoResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const handleRun = async () => {
    setRunning(true);
    setError(null);
    try {
      const res = await parityIpc.runSecretFirewallDemo();
      setResult(res);
      onAnnounce(res.summary);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRunning(false);
    }
  };

  return (
    <div
      className="rounded-[10px] p-3.5 space-y-2.5"
      style={{ background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" }}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="space-y-0.5">
          <div className="flex items-center gap-1.5">
            <FlaskConical aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-blue)" }} />
            <span className="text-[13px] font-semibold">Zero-Network Secret &amp; PII Self-Test</span>
            <StatusPill tone="neutral">0 bytes sent</StatusPill>
          </div>
          <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
            Verifies Cloak&apos;s Privacy Shield in memory on synthetic Stripe/AWS credentials and reversible PII masking without making any network call.
          </p>
        </div>
        <button
          type="button"
          className="cloak-btn-secondary shrink-0"
          disabled={running}
          onClick={() => void handleRun()}
        >
          {running ? "Testing…" : "Test Secret Block"}
        </button>
      </div>

      {result && (
        <div
          role="status"
          className="rounded-[8px] p-3 space-y-2 text-[12px]"
          style={{
            background: result.secretBlocked && result.piiRoundtripExact ? "var(--status-green-bg)" : "var(--status-red-bg)",
            border: `1px solid ${result.secretBlocked && result.piiRoundtripExact ? "var(--status-green-border)" : "var(--status-red-border)"}`,
          }}
        >
          <p className="flex items-center gap-1.5 font-semibold">
            <CheckCircle2 aria-hidden="true" className="h-4 w-4 shrink-0" style={{ color: "var(--status-green)" }} />
            {result.summary}
          </p>
          <div className="flex flex-wrap gap-1.5">
            <StatusPill tone="green">{result.bytesSent} bytes sent</StatusPill>
            {result.detectedSecretKinds.map((kind) => (
              <StatusPill key={kind} tone="red">
                Blocked: {kind}
              </StatusPill>
            ))}
          </div>
          <div className="space-y-1 font-mono-cloak text-[11px]" style={{ color: "var(--text-secondary)" }}>
            <p>
              <strong style={{ color: "var(--text-primary)" }}>Masked wire:</strong> {result.maskedPiiOutput}
            </p>
            <p className="flex items-center gap-1">
              <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-green)" }} />
              <span>
                <strong style={{ color: "var(--text-primary)" }}>Restored locally:</strong> {result.restoredPiiOutput}
              </span>
            </p>
          </div>
        </div>
      )}

      {error && (
        <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
          {error}
        </p>
      )}
    </div>
  );
}
