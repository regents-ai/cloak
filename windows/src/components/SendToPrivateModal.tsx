import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText, shortMiddle } from "../lib/format";
import { formatMicroUsd, parseUsdToMicro, type CloakBaseWalletDto, type SecurityProfile } from "../types/cloak";
import { Modal } from "./Controls";
import { AlertBanner } from "./primitives";

const RAIL_KEY = "cloak.privateDepositRail.v1", USDC_BUCKETS = [5, 10, 25, 50, 100, 250, 500];
const hasGas = (wei: string) => { try { return BigInt(wei || "0") >= 100_000_000_000_000n; } catch { return false; } };
const savedRail = (): "ppv2" | "railgun" => (typeof localStorage !== "undefined" && localStorage.getItem(RAIL_KEY) === "railgun" ? "railgun" : "ppv2");

export function SendToPrivateModal({ open, initialSourceKind = "taskmarket", initialDest, torRunning, securityProfile, onClose, onStartTor, onOpenGeneral, onCompleted, onAnnounce }: {
  open: boolean; initialSourceKind?: CloakBaseWalletDto["kind"]; initialDest?: string | null; torRunning: boolean; securityProfile: SecurityProfile;
  onClose: () => void; onStartTor?: () => void; onOpenGeneral?: () => void;
  onCompleted?: (info: { rail: "ppv2" | "railgun"; network: "base" | "ethereum"; amount: string }) => void; onAnnounce: (msg: string) => void;
}) {
  const [rail, setRail] = useState<"ppv2" | "railgun">(savedRail), [wallets, setWallets] = useState<CloakBaseWalletDto[]>([]), [srcKind, setSrcKind] = useState<string>(initialSourceKind);
  const [dest, setDest] = useState(initialDest ?? ""), [amount, setAmount] = useState("10.00"), [useGaslessEth, setUseGaslessEth] = useState(false);
  const [loading, setLoading] = useState(false), [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const [receipt, setReceipt] = useState<{ ref: string; detail: string; next: { rail: "ppv2" | "railgun"; network: "base" | "ethereum"; amount: string } } | null>(null);

  const loadSources = async () => {
    setLoading(true);
    try {
      const [wRes, shRes] = await Promise.all([cloakIpc.taskmarketAction<{ wallets: CloakBaseWalletDto[] }>("cloak_base_wallets", {}).catch(() => ({ wallets: [] })), initialDest ? Promise.resolve(null) : shieldedWalletIpc.status().catch(() => null)]);
      const list = wRes.wallets ?? []; setWallets(list);
      if (shRes?.opened?.publicAddress) setDest(shRes.opened.publicAddress); else if (initialDest) setDest(initialDest);
      const match = list.find((w) => w.kind === initialSourceKind) ?? list[0]; if (match) setSrcKind(match.kind);
    } finally { setLoading(false); }
  };
  useEffect(() => { if (!open) return; setError(null); setReceipt(null); setSrcKind(initialSourceKind); if (initialDest) setDest(initialDest); void loadSources(); }, [open, initialSourceKind, initialDest]);

  const active = wallets.find((w) => w.kind === srcKind) ?? wallets[0] ?? null;
  const sponsor = active && !hasGas(active.nativeWei) ? wallets.find((w) => w.kind !== active.kind && hasGas(w.nativeWei) && w.address.toLowerCase() !== active.address.toLowerCase()) ?? null : null;
  const needsGasless = Boolean(rail === "ppv2" && active && !hasGas(active.nativeWei) && !sponsor), useRelay = rail === "railgun" || (needsGasless && useGaslessEth);
  useEffect(() => { if (needsGasless) setUseGaslessEth(true); }, [needsGasless]);

  const parsedNum = Number(amount.trim().replace(/[$,]/g, ""));
  const bucketHint = (() => {
    if (!Number.isFinite(parsedNum) || parsedNum <= 0 || USDC_BUCKETS.some((b) => Math.abs(b - parsedNum) < 0.001)) return null;
    const best = [...USDC_BUCKETS].reverse().find((b) => b <= parsedNum); if (!best) return null;
    const rem = parsedNum - best; return { suggested: best.toFixed(2), rem: rem > 0.005 ? `$${rem.toFixed(2)}` : null };
  })();
  const gateOk = torRunning && securityProfile !== "localOnly";
  const pickRail = (r: "ppv2" | "railgun") => { setRail(r); setError(null); if (typeof localStorage !== "undefined") localStorage.setItem(RAIL_KEY, r); };

  const submit = async () => {
    const micros = parseUsdToMicro(amount);
    if (!gateOk) return setError("Tor must be running and Local Only must be off before sending to Private Funds.");
    if (!micros || micros <= 0) return setError("Enter a positive Base USDC amount.");
    if (!/^0x[0-9a-fA-F]{40}$/.test(dest.trim())) return setError("Open & unlock Private Funds first (or enter a valid 0x deposit address).");
    setBusy(true); setError(null);
    try {
      if (useRelay) {
        const r = await cloakIpc.taskmarketAction<{ requestId: string; amountOutFormatted: string }>("relay_base_permit_tor", { sourceKind: active?.kind ?? srcKind, to: dest.trim(), destinationAsset: "ETH", amountMicroUsd: micros });
        setReceipt({ ref: r.requestId, detail: `Bridged $${(micros / 1e6).toFixed(2)} Base USDC → ~${r.amountOutFormatted} ETH on Ethereum gaslessly over Tor ($0 Base ETH).`, next: { rail, network: "ethereum", amount: r.amountOutFormatted } });
        onAnnounce("Bridged Base USDC to Private Funds gaslessly over Tor");
      } else {
        const r = await cloakIpc.taskmarketAction<{ txHash: string; gasSponsoredBy?: string | null }>("base_transfer_tor", { sourceKind: active?.kind ?? srcKind, gasSponsorKind: sponsor?.kind, chainId: 8453, to: dest.trim(), asset: "USDC", amountAtomic: String(micros) });
        setReceipt({ ref: r.txHash, detail: r.gasSponsoredBy ? `Sent $${(micros / 1e6).toFixed(2)} Base USDC gaslessly over Tor (sponsored by ${shortMiddle(r.gasSponsoredBy, 6, 4)}).` : `Sent $${(micros / 1e6).toFixed(2)} Base USDC over Tor to your Private Funds deposit address.`, next: { rail: "ppv2", network: "base", amount: (micros / 1e6).toFixed(2) } });
        onAnnounce("Sent Base USDC to Private Funds over Tor");
      }
      void loadSources();
    } catch (e) { setError(errText(e)); } finally { setBusy(false); }
  };

  return (
    <Modal maxWidth="max-w-lg" open={open} title="Send to Private Wallet" subtitle="Move Work or Cloud Base earnings into Privacy Pools v2 or RAILGUN strictly over Tor." onClose={() => !busy && onClose()}>
      <div data-testid="cloak-send-private-modal" className="space-y-3 text-[12.5px]">
        <AlertBanner tone={gateOk ? "ok" : "warn"} title={gateOk ? "Tor isolation verified" : "Tor required before sending"}
          actions={!torRunning && onStartTor ? <button type="button" className="cloak-btn-primary py-1 text-[11.5px]" onClick={onStartTor}>Start Tor</button> : securityProfile === "localOnly" && onOpenGeneral ? <button type="button" className="cloak-btn-primary py-1 text-[11.5px]" onClick={onOpenGeneral}>Open Connections</button> : undefined}>
          <p>{gateOk ? "Traffic routes strictly through Cloak's isolated Tor circuit (clearnet blocked)." : "Turn on Tor and leave Local Only mode before moving earnings into Private Funds."}</p>
        </AlertBanner>
        <div className="flex gap-1.5" role="radiogroup" aria-label="Private destination rail">{([["ppv2", "Privacy Pools v2 (Base)"], ["railgun", "RAILGUN 0zk (Ethereum)"]] as const).map(([id, lbl]) => <button key={id} type="button" role="radio" aria-checked={rail === id} onClick={() => pickRail(id)} className={`flex-1 rounded-[7px] border px-3 py-2 text-[12px] font-medium cursor-pointer ${rail === id ? "bg-cta text-cta-text border-transparent" : "bg-subtle text-ink border-hairline"}`}>{lbl}</button>)}</div>
        <div className="flex items-end gap-2">
          <label className="flex min-w-0 flex-1 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Source Work / Cloud Wallet</span><select className="cloak-input w-full text-[12px]" value={active?.kind ?? srcKind} onChange={(e) => setSrcKind(e.target.value)}>{wallets.length ? wallets.map((w) => <option key={w.kind} value={w.kind}>{w.label} ({formatMicroUsd(w.stableMicroUsd)} USDC)</option>) : <option value={srcKind}>No Cloak Base wallets detected</option>}</select></label>
          <button type="button" aria-label="Refresh wallets" className="cloak-btn-secondary p-2" disabled={loading} onClick={() => void loadSources()}><RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} /></button>
        </div>
        {sponsor && rail === "ppv2" && <AlertBanner tone="ok" title="$0 Base ETH gas sponsor ready"><p>{active?.label} has 0 Base ETH — Cloak will gas-sponsor EIP-3009 via {sponsor.label} over Tor.</p></AlertBanner>}
        {needsGasless && <label className="flex items-start gap-2 rounded-[7px] border border-hairline bg-subtle p-2.5 text-[12px] cursor-pointer"><input type="checkbox" className="mt-0.5" checked={useGaslessEth} onChange={(e) => setUseGaslessEth(e.target.checked)} /><span><strong>Gasless Tor Permit ($0 Base ETH needed):</strong> bridge Base USDC → Ethereum ETH via EIP-3009 over Tor and shield in Privacy Pools v2 on Ethereum.</span></label>}
        <label className="flex flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Private Funds 0x deposit address {dest ? "(auto-filled)" : ""}</span><input className="cloak-input w-full font-mono-cloak text-[12px]" placeholder="0x… (auto-fills when Private Funds is unlocked)" value={dest} onChange={(e) => setDest(e.target.value)} /></label>
        <div className="flex flex-wrap items-end gap-2">
          <label className="flex min-w-0 flex-1 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Amount (Base USDC)</span><input className="cloak-input w-full text-[12px]" placeholder="10.00" value={amount} onChange={(e) => setAmount(e.target.value)} /></label>
          {active && active.stableMicroUsd > 0 && <><button type="button" className="cloak-btn-secondary py-1.5 text-[11.5px]" onClick={() => setAmount(((active.stableMicroUsd * 0.5) / 1e6).toFixed(2))}>50%</button><button type="button" className="cloak-btn-secondary py-1.5 text-[11.5px]" onClick={() => setAmount((active.stableMicroUsd / 1e6).toFixed(2))}>Max</button></>}
        </div>
        {bucketHint && <div className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] border border-warn/40 bg-warn/10 px-2.5 py-1.5 text-[11.5px]"><span className="text-warn">Odd amount reduces pool anonymity set.</span><button type="button" className="cloak-btn-secondary py-0.5 text-[11px]" onClick={() => setAmount(bucketHint.suggested)}>Round to ${bucketHint.suggested}{bucketHint.rem ? ` (leave ${bucketHint.rem})` : ""}</button></div>}
        {error && <AlertBanner tone="err" title="Transfer error"><p>{error}</p></AlertBanner>}
        {receipt && <AlertBanner tone="ok" title="Sent over Tor" actions={onCompleted ? <button type="button" className="cloak-btn-primary py-1 text-[11.5px]" onClick={() => { onCompleted(receipt.next); onClose(); }}>Shield Now</button> : undefined}><p>{receipt.detail}</p><p className="mt-1 font-mono-cloak text-[11px] break-all">{receipt.ref}</p></AlertBanner>}
        <div className="flex justify-end gap-2 pt-1">
          <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={onClose}>Close</button>
          {!receipt && <button type="button" className="cloak-btn-primary" disabled={busy || !gateOk || !active} onClick={() => void submit()}>{busy ? "Sending over Tor…" : useRelay ? "Bridge Gaslessly (Tor · $0 ETH)" : "Send via Tor"}</button>}
        </div>
      </div>
    </Modal>
  );
}
