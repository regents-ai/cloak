import { useState } from "react";
import { AlertTriangle, ShieldAlert } from "lucide-react";
import type { AppStateSnapshot } from "../types/cloak";
import { useAsyncAction } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { deviceNoun, secretBackingName, type CloakPlatform } from "../lib/platform";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, SubtlePanel } from "./primitives";

function buildTermsItems(platform: CloakPlatform): Array<[string, string]> {
  const dev = deviceNoun(platform), vault = secretBackingName(platform);
  return [
    ['Beta software ("as is") — loss of funds is possible:', "Cloak Private Funds (RAILGUN v2 & Privacy Pools v2) is experimental beta software offered without warranties or guarantees. Bugs, misconfigurations, RPC failures, or failed proofs can result in permanent loss of funds."],
    ["Unaudited smart contracts & third-party protocols:", "Neither Cloak's wallet integration nor the underlying third-party smart contracts, relayers, or Association Set Providers (RAILGUN v2, 0xbow Privacy Pools v2, CoW/Across/CCTP bridges) have been audited by Regents Labs."],
    ["BN254 cryptography advisory (Dec 6, 2026):", "Both RAILGUN v2 and Privacy Pools v2 currently use Groth16 proofs over the BN254 curve. Ethereum Foundation researchers noted reduced classical security margin on BN254; keep shielded balances modest while non-BN254 and post-quantum proving matures."],
    ["Self-custody on this device only:", `Your 12-word recovery phrase and spending keys stay sealed in ${vault} on this ${dev} and are never sent to Regents Labs. If you lose your recovery phrase or wipe this ${dev}, Regents Labs cannot recover your funds.`],
    ["ASP screening, PoI standby & public Ragequit:", "Deposits may wait in Proof-of-Innocence or ASP screening before becoming privately spendable. Ragequit exits return funds to the original public depositor address on-chain and are public."],
  ];
}

function AnonFundsTermsBody({
  platform, readOnly = false, acceptedAt, busy = false, error = null, onAccept, onCancel,
}: {
  platform: CloakPlatform; readOnly?: boolean; acceptedAt?: string | null; busy?: boolean; error?: string | null; onAccept?: () => void; onCancel?: () => void;
}) {
  const [betaChecked, setBetaChecked] = useState(readOnly);
  const [custodyChecked, setCustodyChecked] = useState(readOnly);
  const dev = deviceNoun(platform);
  return (
    <div className="space-y-4">
      <AlertBanner tone="warn" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />} title="Beta warning: permanent loss of funds is possible">
        <p className="text-sec">Keep shielded balances small while Cloak Private Funds is in beta, back up your 12-word phrase offline, and verify every recipient address before signing.</p>
      </AlertBanner>
      <SubtlePanel className="space-y-2.5 p-3.5 text-[12.5px] leading-relaxed text-sec">
        <p className="font-semibold text-ink">Cloak Private Funds Beta Terms</p>
        <ul className="list-disc space-y-1.5 pl-4">
          {buildTermsItems(platform).map(([lead, text]) => <li key={lead}><strong className="font-semibold text-ink">{lead}</strong> {text}</li>)}
        </ul>
      </SubtlePanel>
      {readOnly ? (
        <p className="text-[12px] text-sec">{acceptedAt ? `Signed locally on this ${dev} on ${new Date(acceptedAt).toLocaleString()}. Never sent anywhere.` : `Signed locally on this ${dev} only. Never sent anywhere.`}</p>
      ) : (
        <div className="space-y-2.5">
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
            <input type="checkbox" checked={betaChecked} onChange={(e) => setBetaChecked(e.target.checked)} className="mt-0.5" />
            <span>I understand Cloak Private Funds is beta software, loss of funds is possible, and the smart contracts, relayers, and BN254 proving circuits are not guaranteed or audited by Regents Labs.</span>
          </label>
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
            <input type="checkbox" checked={custodyChecked} onChange={(e) => setCustodyChecked(e.target.checked)} className="mt-0.5" />
            <span>I accept full self-custody responsibility for my recovery phrase and keys on this {dev} and accept the Cloak Private Funds Beta Terms.</span>
          </label>
          <p className="text-[11.5px] text-muted">Recorded locally on this {dev} only. Never sent to Regents Labs.</p>
        </div>
      )}
      {error && <p role="alert" className="text-[12px] text-err">{error}</p>}
      <div className="flex justify-end gap-2 pt-1">
        {readOnly ? <button type="button" onClick={onCancel} className="cloak-btn-primary">Done</button> : (
          <button type="button" disabled={busy || !betaChecked || !custodyChecked} onClick={onAccept} className="cloak-btn-primary">
            {busy ? "Saving…" : "Accept Beta Terms & Continue"}
          </button>
        )}
      </div>
    </div>
  );
}

export function AnonFundsTermsGateCard({ platform, onAccepted, onAnnounce }: {
  platform: CloakPlatform; onAccepted: (next: AppStateSnapshot) => void; onAnnounce: (msg: string) => void;
}) {
  const accept = useAsyncAction(async () => {
    const next = await cloakIpc.updateSettings({ acceptAnonFundsTerms: true });
    onAccepted(next);
    onAnnounce("Cloak Private Funds Beta Terms accepted locally");
  });
  return (
    <section aria-labelledby="anon-funds-terms-heading" className="cloak-card p-5 space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <ShieldAlert aria-hidden="true" className="h-4 w-4 text-warn" />
          <h2 id="anon-funds-terms-heading" className="text-[15px] font-semibold tracking-tight">Cloak Private Funds Beta Terms</h2>
        </div>
        <StatusPill tone="amber">Required before first use</StatusPill>
      </div>
      <AnonFundsTermsBody platform={platform} busy={accept.busy} error={accept.error} onAccept={() => void accept.run()} />
    </section>
  );
}

export function AnonFundsTermsModal({ open, platform, acceptedAt, onClose }: {
  open: boolean; platform: CloakPlatform; acceptedAt: string | null; onClose: () => void;
}) {
  return (
    <Modal open={open} title="Cloak Private Funds Beta Terms" subtitle={`Self-custody beta disclosure stored locally on this ${deviceNoun(platform)}.`} onClose={onClose} maxWidth="max-w-lg">
      <div className="pt-2"><AnonFundsTermsBody platform={platform} readOnly acceptedAt={acceptedAt} onCancel={onClose} /></div>
    </Modal>
  );
}
