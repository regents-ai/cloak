import { useState, type ReactNode } from "react";
import { AlertTriangle, ShieldAlert, ShieldCheck } from "lucide-react";
import type { AppStateSnapshot } from "../types/cloak";
import { useAsyncAction } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { deviceNoun, secretBackingName, type CloakPlatform } from "../lib/platform";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, SubtlePanel } from "./primitives";

interface TermsSpec {
  headingId: string; title: string; subtitle: string; icon: ReactNode; badge?: ReactNode;
  banner?: { title: string; body: string }; sections: Array<{ title: string; items: [string, string][] }>;
  checkboxes: [string, string]; localNote: string; signedPrefix: string; acceptLabel: string;
  savePatch: Partial<import("../types/cloak").AppSettingsPatch>; acceptToast: string;
}

const anonSpec = (platform: CloakPlatform): TermsSpec => {
  const dev = deviceNoun(platform), vault = secretBackingName(platform);
  return {
    headingId: "anon-funds-terms-heading", title: "Cloak Private Funds Beta Terms",
    subtitle: `Self-custody beta disclosure stored locally on this ${dev}.`,
    icon: <ShieldAlert aria-hidden="true" className="h-4 w-4 text-warn" />,
    badge: <StatusPill tone="amber">Required before first use</StatusPill>,
    banner: { title: "Beta warning: permanent loss of funds is possible", body: "Keep shielded balances small while Cloak Private Funds is in beta, back up your 12-word phrase offline, and verify every recipient address before signing." },
    sections: [{
      title: "Cloak Private Funds Beta Terms",
      items: [
        ['Beta software ("as is") — loss of funds is possible:', "Cloak Private Funds (RAILGUN v2, Privacy Pools v2, and Zcash Testnet Beta) is experimental beta software offered without warranties or guarantees. Bugs, misconfigurations, RPC failures, or failed proofs can result in permanent loss of funds."],
        ["Unaudited smart contracts & third-party protocols:", "Neither Cloak's wallet integration nor the underlying third-party smart contracts, relayers, or Association Set Providers (RAILGUN v2, 0xbow Privacy Pools v2, CoW/Across/CCTP bridges) have been audited by Regents Labs."],
        ["BN254 cryptography advisory (Dec 6, 2026):", "Both RAILGUN v2 and Privacy Pools v2 currently use Groth16 proofs over the BN254 curve. Ethereum Foundation researchers noted reduced classical security margin on BN254; keep shielded balances modest while non-BN254 and post-quantum proving matures."],
        ["Self-custody on this device only:", `Your 12-word EVM recovery phrase, isolated 24-word Zcash ZIP-32 seed (never covered by EVM phrases or .cloakvault v1), and spending keys stay sealed in ${vault} on this ${dev} and are never sent to Regents Labs. If you lose your recovery phrases or wipe this ${dev}, Regents Labs cannot recover your funds.`],
        ["ASP screening, PoI standby & public Ragequit:", "Deposits may wait in Proof-of-Innocence or ASP screening before becoming privately spendable. Ragequit exits return funds to the original public depositor address on-chain and are public."],
      ],
    }],
    checkboxes: [
      "I understand Cloak Private Funds is beta software, loss of funds is possible, and the smart contracts, relayers, and BN254 proving circuits are not guaranteed or audited by Regents Labs.",
      `I accept full self-custody responsibility for my recovery phrase and keys on this ${dev} and accept the Cloak Private Funds Beta Terms.`,
    ],
    localNote: `Recorded locally on this ${dev} only. Never sent to Regents Labs.`,
    signedPrefix: `Signed locally on this ${dev}`, acceptLabel: "Accept Beta Terms & Continue",
    savePatch: { acceptAnonFundsTerms: true }, acceptToast: "Cloak Private Funds Beta Terms accepted locally",
  };
};

const WALLET_SPEC: TermsSpec = {
  headingId: "wallet-terms-heading", title: "Wallet Terms", subtitle: "Self-custody wallet terms, kept on this PC.",
  icon: <ShieldCheck aria-hidden="true" className="h-4 w-4 text-ok" />,
  sections: [
    {
      title: "Terms",
      items: [
        ['Beta software ("as is"):', "Regents Cloak is open-source beta software offered by Regents Labs without warranties or guarantees of any kind."],
        ["Funds are not guaranteed:", "Regents Labs never custodies your keys, cannot recover lost keys or deposits, and does not guarantee the safety or availability of any funds you transfer."],
        ["Blockchains are not always safe:", "Public blockchains, smart contracts, payment channels, RPC nodes, and bridges carry inherent technical and financial risks, including bugs, exploits, failed transactions, or permanent loss of funds."],
        ["Unaudited contracts & bridging:", "Neither Cloak's wallet integrations nor the underlying third-party smart contracts and bridges (Tempo / MPP, Base / x402 / USDC, Ethereum L1 / zkAPI, Arc / Circle Gateway & CCTP V2) have been audited by Regents Labs."],
        ["Self-custody & limits:", "Keys stay strictly on this PC. Keep balances small ($5–$20), withdraw or back up before wiping or switching PCs, and note the 30-day protocol limit on untouched zkAPI deposits."],
      ],
    },
    {
      title: "Privacy",
      items: [
        ["Zero data sent to Regents Labs (local storage only):", "Regents Labs has no servers in your chat or payment path and never collects, logs, stores, or sells your prompts, chats, wallet addresses, private keys, IP address, or telemetry. Cloak stores your saved chats (encrypted), settings, local spend receipts, and self-custodial wallet keys (encrypted for your Windows account) exclusively on this PC."],
        ["Third-party integrations:", "External services Cloak connects to (Boundless, Venice AI, NEAR AI Cloud, zkAPI, Tempo, Base, Ethereum, and Arc RPCs, Circle Gateway/IRIS, and Hugging Face model hosts) are chosen to avoid storing or sharing data where possible, but they are independent third parties outside Regents Labs' control and governed by their own terms and privacy policies."],
        ["Tor vs. direct connections:", "When Tor is enabled, your IP is masked through Tor relays. When you turn Tor off (direct NEAR or direct Token Inference), the selected provider and RPC see your PC's IP address."],
        ["Opt-in NEAR AI Traces:", "Trace export is off by default. If you enable Share NEAR traces and upload exported chats to NEAR AI Gateway / Trace Commons, those chats are shared with that entity under its terms."],
      ],
    },
  ],
  checkboxes: [
    "I accept the Beta Terms of Service and understand that funds are not guaranteed and smart contracts/bridges have not been audited by Regents Labs.",
    "I have read the Privacy Policy, including third-party integration boundaries and opt-in NEAR AI Traces sharing.",
  ],
  localNote: "Signed on this PC only. Never sent anywhere.", signedPrefix: "Signed on this PC",
  acceptLabel: "Sign & Continue", savePatch: { acceptWalletTerms: true }, acceptToast: "Wallet terms saved locally",
};

function TermsBody({ spec, readOnly = false, acceptedAt, busy = false, error = null, onAccept, onCancel }: { spec: TermsSpec; readOnly?: boolean; acceptedAt?: string | null; busy?: boolean; error?: string | null; onAccept?: () => void; onCancel?: () => void }) {
  const [c1, setC1] = useState(readOnly), [c2, setC2] = useState(readOnly);
  return (
    <div className="space-y-4">
      {spec.banner && <AlertBanner tone="warn" icon={<AlertTriangle aria-hidden="true" className="h-4 w-4" />} title={spec.banner.title}><p className="text-sec">{spec.banner.body}</p></AlertBanner>}
      {spec.sections.map((s) => <SubtlePanel key={s.title} className="space-y-2.5 p-3.5 text-[12.5px] leading-relaxed text-sec"><p className="font-semibold text-ink">{s.title}</p><ul className="list-disc space-y-1.5 pl-4">{s.items.map(([lead, text]) => <li key={lead}><strong className="font-semibold text-ink">{lead}</strong> {text}</li>)}</ul></SubtlePanel>)}
      {readOnly ? <p className="text-[12px] text-sec">{acceptedAt ? `${spec.signedPrefix} on ${new Date(acceptedAt).toLocaleString()}. Never sent anywhere.` : `${spec.signedPrefix} only. Never sent anywhere.`}</p> : (
        <div className="space-y-2.5">
          {([[c1, setC1, spec.checkboxes[0]], [c2, setC2, spec.checkboxes[1]]] as const).map(([v, set, label], i) => <label key={i} className="flex items-start gap-2.5 text-[12.5px] cursor-pointer"><input type="checkbox" checked={v} onChange={(e) => set(e.target.checked)} className="mt-0.5" /><span>{label}</span></label>)}
          <p className="text-[11.5px] text-muted">{spec.localNote}</p>
        </div>
      )}
      {error && <p role="alert" className="text-[12px] text-err">{error}</p>}
      <div className="flex justify-end gap-2 pt-1">{readOnly ? <button type="button" onClick={onCancel} className="cloak-btn-primary">Done</button> : <button type="button" disabled={busy || !c1 || !c2} onClick={onAccept} className="cloak-btn-primary">{busy ? "Saving…" : spec.acceptLabel}</button>}</div>
    </div>
  );
}

function TermsGateCard({ spec, onAccepted, onAnnounce }: { spec: TermsSpec; onAccepted: (next: AppStateSnapshot) => void; onAnnounce: (msg: string) => void }) {
  const accept = useAsyncAction(async () => { onAccepted(await cloakIpc.updateSettings(spec.savePatch)); onAnnounce(spec.acceptToast); });
  return <section aria-labelledby={spec.headingId} className="cloak-card p-5 space-y-4"><div className="flex flex-wrap items-center justify-between gap-2"><div className="flex items-center gap-2">{spec.icon}<h2 id={spec.headingId} className="text-[15px] font-semibold tracking-tight">{spec.title}</h2></div>{spec.badge}</div><TermsBody spec={spec} busy={accept.busy} error={accept.error} onAccept={() => void accept.run()} /></section>;
}

const TermsModal = ({ open, title, spec, acceptedAt, pad, onClose }: { open: boolean; title: string; spec: TermsSpec; acceptedAt: string | null; pad: string; onClose: () => void }) => <Modal open={open} title={title} subtitle={spec.subtitle} onClose={onClose} maxWidth="max-w-lg"><div className={pad}><TermsBody spec={spec} readOnly acceptedAt={acceptedAt} onCancel={onClose} /></div></Modal>;
export const AnonFundsTermsGateCard = ({ platform, onAccepted, onAnnounce }: { platform: CloakPlatform; onAccepted: (next: AppStateSnapshot) => void; onAnnounce: (msg: string) => void }) => <TermsGateCard spec={anonSpec(platform)} onAccepted={onAccepted} onAnnounce={onAnnounce} />;
export const AnonFundsTermsModal = ({ open, platform, acceptedAt, onClose }: { open: boolean; platform: CloakPlatform; acceptedAt: string | null; onClose: () => void }) => { const spec = anonSpec(platform); return <TermsModal open={open} title={spec.title} spec={spec} acceptedAt={acceptedAt} pad="pt-2" onClose={onClose} />; };
export const WalletTermsGateCard = ({ onAccepted, onAnnounce }: { onAccepted: (next: AppStateSnapshot) => void; onAnnounce: (msg: string) => void }) => <TermsGateCard spec={WALLET_SPEC} onAccepted={onAccepted} onAnnounce={onAnnounce} />;
export const WalletTermsModal = ({ open, acceptedAt, onClose }: { open: boolean; acceptedAt: string | null; onClose: () => void }) => <TermsModal open={open} title="Terms & Privacy" spec={WALLET_SPEC} acceptedAt={acceptedAt} pad="pt-3" onClose={onClose} />;
