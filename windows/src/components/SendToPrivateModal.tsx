import { useEffect, useState } from "react";
import { ArrowRight, CheckCircle2, Copy, ExternalLink, RefreshCw } from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText } from "../lib/format";
import { snapToCleanBucket } from "../lib/shieldedWallet";
import { formatMicroUsd, parseUsdToMicro, type CloakBaseWalletDto, type SecurityProfile } from "../types/cloak";
import type { EphemeralVaultStatusDto } from "../types/shieldedWallet";
import { Modal } from "./Controls";
import { AlertBanner } from "./primitives";

const RAIL_KEY = "cloak.privateDepositRail.v1";
const hasGas = (wei: string) => { try { return BigInt(wei || "0") >= 100_000_000_000_000n; } catch { return false; } };
const savedRail = (): "ppv2" | "railgun" => (typeof localStorage !== "undefined" && localStorage.getItem(RAIL_KEY) === "railgun" ? "railgun" : "ppv2");
type DepositSourceKind = CloakBaseWalletDto["kind"] | "darkbloom";

export function SendToPrivateModal({ open, initialSourceKind = "taskmarket", initialDest, torRunning, securityProfile, onClose, onStartTor, onOpenGeneral, onCompleted, onAnnounce }: {
  open: boolean; initialSourceKind?: DepositSourceKind; initialDest?: string | null; torRunning: boolean; securityProfile: SecurityProfile;
  onClose: () => void; onStartTor?: () => void; onOpenGeneral?: () => void;
  onCompleted?: (info: { rail: "ppv2" | "railgun"; network: "base" | "ethereum"; amount: string }) => void; onAnnounce: (msg: string) => void;
}) {
  const [rail, setRail] = useState<"ppv2" | "railgun">(savedRail), [wallets, setWallets] = useState<CloakBaseWalletDto[]>([]), [srcKind, setSrcKind] = useState<string>(initialSourceKind);
  const [dest, setDest] = useState(initialDest ?? ""), [amount, setAmount] = useState("10.00"), [useGaslessEth, setUseGaslessEth] = useState(false);
  const [freshDbDest, setFreshDbDest] = useState<string | null>(null), [allocDb, setAllocDb] = useState(false);
  const [dbVaults, setDbVaults] = useState<EphemeralVaultStatusDto[]>([]), [own0zk, setOwn0zk] = useState<string | null>(null), [sweepingIdx, setSweepingIdx] = useState<number | null>(null);
  const [loading, setLoading] = useState(false), [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const [receipt, setReceipt] = useState<{ ref: string; detail: string; next: { rail: "ppv2" | "railgun"; network: "base" | "ethereum"; amount: string } } | null>(null);

  const loadDbVaults = async () => { const r = await shieldedWalletIpc.ephemeralVaults().catch(() => null); if (r?.vaults) setDbVaults(r.vaults.filter((v) => v.target.toLowerCase().includes("darkbloom") && v.status !== "swept")); };
  const loadSources = async () => {
    setLoading(true);
    try {
      const [wRes, shRes] = await Promise.all([cloakIpc.taskmarketAction<{ wallets: CloakBaseWalletDto[] }>("cloak_base_wallets", {}).catch(() => ({ wallets: [] })), shieldedWalletIpc.status().catch(() => null)]);
      const list = wRes.wallets ?? []; setWallets(list);
      if (shRes?.opened?.publicAddress && !initialDest) setDest(shRes.opened.publicAddress); else if (initialDest) setDest(initialDest);
      if (shRes?.opened?.privateAddress) setOwn0zk(shRes.opened.privateAddress);
      if (initialSourceKind === "darkbloom") setSrcKind("darkbloom"); else { const m = list.find((w) => w.kind === initialSourceKind) ?? list[0]; if (m) setSrcKind(m.kind); }
      await loadDbVaults();
    } finally { setLoading(false); }
  };
  useEffect(() => { if (!open) return; setError(null); setReceipt(null); setFreshDbDest(null); setSrcKind(initialSourceKind); if (initialDest) setDest(initialDest); void loadSources(); }, [open, initialSourceKind, initialDest]);

  const isDarkbloom = srcKind === "darkbloom", active = isDarkbloom ? null : (wallets.find((w) => w.kind === srcKind) ?? wallets[0] ?? null);
  const needsGasless = Boolean(!isDarkbloom && rail === "ppv2" && active && !hasGas(active.nativeWei)), useRelay = !isDarkbloom && (rail === "railgun" || (needsGasless && useGaslessEth));
  useEffect(() => { if (needsGasless) setUseGaslessEth(true); }, [needsGasless]);
  const bucketHint = snapToCleanBucket(Number(amount.trim().replace(/[$,]/g, "")), "USDC"), gateOk = torRunning && securityProfile !== "localOnly";
  const pickRail = (r: "ppv2" | "railgun") => { setRail(r); setError(null); if (typeof localStorage !== "undefined") localStorage.setItem(RAIL_KEY, r); };

  const deriveDarkbloomAddr = async () => {
    setAllocDb(true); setError(null);
    try { const r = await shieldedWalletIpc.allocateEphemeralRecipient("darkbloom_payout", "Darkbloom Payout", rail === "ppv2" ? 8453 : 1); setFreshDbDest(r.address); onAnnounce("Derived fresh one-time Darkbloom staging address"); await loadDbVaults(); }
    catch (e) { setError(errText(e)); } finally { setAllocDb(false); }
  };
  const shieldDbVault = async (v: EphemeralVaultStatusDto) => {
    if (!gateOk || sweepingIdx !== null) return;
    setSweepingIdx(v.addressIndex); setError(null);
    try {
      await shieldedWalletIpc.setNetwork(rail === "ppv2" ? "base" : "ethereum").catch(() => {});
      const r = await shieldedWalletIpc.sweepEphemeral({ addressIndex: v.addressIndex, destinationPrivateAddress: own0zk ?? undefined });
      const proto = r.destinationProtocol === "privacy_pools_v2" ? "Privacy Pools v2" : "RAILGUN 0zk";
      setReceipt({ ref: r.txHash, detail: `Step 2 complete: shielded ${r.sweptAmountDecimal} ${r.sweptTokenSymbol} from Vault #${v.addressIndex} directly into ${proto} over Tor.`, next: { rail, network: rail === "ppv2" ? "base" : "ethereum", amount: r.sweptAmountDecimal } });
      onAnnounce(`Shielded ${r.sweptAmountDecimal} ${r.sweptTokenSymbol} into ${proto}`); await loadDbVaults();
    } catch (e) { setError(errText(e)); } finally { setSweepingIdx(null); }
  };
  const submit = async () => {
    const micros = parseUsdToMicro(amount);
    if (!gateOk) return setError("Tor must be running and Local Only must be off before depositing into Private Funds.");
    if (!micros || micros <= 0) return setError("Enter a positive Base USDC amount.");
    if (!/^0x[0-9a-fA-F]{40}$/.test(dest.trim())) return setError("Open & unlock Private Funds first (or enter a valid 0x staging address).");
    setBusy(true); setError(null);
    try {
      if (useRelay) {
        const r = await cloakIpc.taskmarketAction<{ requestId: string; amountOutFormatted: string }>("relay_base_permit_tor", { sourceKind: active?.kind ?? srcKind, to: dest.trim(), destinationAsset: "ETH", amountMicroUsd: micros });
        const cleanEth = snapToCleanBucket(Number(r.amountOutFormatted), "ETH")?.suggested ?? r.amountOutFormatted;
        setReceipt({ ref: r.requestId, detail: `Step 1 complete — NOT private yet. Bridged $${(micros / 1e6).toFixed(2)} Base USDC → ~${r.amountOutFormatted} ETH gaslessly over Tor to your public staging address (~5–30s fill). Complete Step 2 below to shield into clean bucket ${cleanEth} ETH.`, next: { rail, network: "ethereum", amount: cleanEth } });
      } else {
        const r = await cloakIpc.taskmarketAction<{ txHash: string }>("base_transfer_tor", { sourceKind: active?.kind ?? srcKind, chainId: 8453, to: dest.trim(), asset: "USDC", amountAtomic: String(micros) });
        const cleanUsdc = snapToCleanBucket(micros / 1e6, "USDC")?.suggested ?? (micros / 1e6).toFixed(2);
        setReceipt({ ref: r.txHash, detail: `Step 1 complete — NOT private yet. Transferred $${(micros / 1e6).toFixed(2)} Base USDC publicly over Tor to your staging address. Complete Step 2 below to shield into clean bucket ${cleanUsdc} USDC.`, next: { rail: "ppv2", network: "base", amount: cleanUsdc } });
      }
      onAnnounce("Step 1 complete — open Private Funds to shield into the pool"); void loadSources();
    } catch (e) { setError(errText(e)); } finally { setBusy(false); }
  };

  return (
    <Modal maxWidth="max-w-lg" open={open} title="Deposit into Private Funds" subtitle="2-step deposit over Tor: Step 1 transfers publicly to staging, Step 2 shields into the pool." onClose={() => !busy && onClose()}>
      <div data-testid="cloak-send-private-modal" className="space-y-3 text-[12.5px]">
        <div className="space-y-1.5 rounded-[8px] border border-hairline bg-subtle p-2.5">
          <div className="flex flex-wrap items-center gap-1.5 text-[11.5px] font-medium">
            <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${receipt ? "bg-ok/15 text-ok" : "bg-cta/15 text-ink font-semibold"}`}>{receipt ? <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" /> : <span className="font-bold">1.</span>} Step 1 of 2 · Public transfer</span>
            <ArrowRight aria-hidden="true" className="h-3.5 w-3.5 text-sec" />
            <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${receipt ? "bg-warn/20 text-warn font-semibold" : "text-sec"}`}><span className="font-bold">2.</span> Step 2 of 2 · Shield into pool (required for privacy)</span>
          </div>
          <p className="text-[11.5px] text-sec">{receipt ? "Funds are on your public 0x staging address and are NOT private yet. Finish Step 2 below to shield them into the pool." : "Step 1 moves funds publicly on-chain to your Private Funds 0x staging address. Funds are NOT private until you finish Step 2 (Shield into pool)."}</p>
        </div>
        <AlertBanner tone={gateOk ? "ok" : "warn"} title={gateOk ? "Tor isolation verified" : "Tor required before depositing"} actions={!torRunning && onStartTor ? <button type="button" className="cloak-btn-primary py-1 text-[11.5px]" onClick={onStartTor}>Start Tor</button> : securityProfile === "localOnly" && onOpenGeneral ? <button type="button" className="cloak-btn-primary py-1 text-[11.5px]" onClick={onOpenGeneral}>Open Connections</button> : undefined}>
          <p>{gateOk ? "Traffic routes strictly through Cloak's isolated Tor circuit (clearnet blocked)." : "Turn on Tor and leave Local Only mode before moving earnings into Private Funds."}</p>
        </AlertBanner>
        <div className="flex gap-1.5" role="radiogroup" aria-label="Private destination rail">{([["ppv2", "Privacy Pools v2 (Base)"], ["railgun", "RAILGUN 0zk (Ethereum)"]] as const).map(([id, lbl]) => <button key={id} type="button" role="radio" aria-checked={rail === id} onClick={() => pickRail(id)} className={`flex-1 rounded-[7px] border px-3 py-2 text-[12px] font-medium cursor-pointer ${rail === id ? "bg-cta text-cta-text border-transparent" : "bg-subtle text-ink border-hairline"}`}>{lbl}</button>)}</div>
        <div className="flex items-end gap-2">
          <label className="flex min-w-0 flex-1 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Source Work / Cloud Wallet</span><select className="cloak-input w-full min-w-0 truncate text-[12px]" value={isDarkbloom ? "darkbloom" : (active?.kind ?? srcKind)} onChange={(e) => setSrcKind(e.target.value)}>{wallets.map((w) => <option key={w.kind} value={w.kind}>{w.label.slice(0, 48)} ({formatMicroUsd(w.stableMicroUsd)} USDC)</option>)}<option value="darkbloom">Darkbloom · Payout Balance (console.darkbloom.dev)</option></select></label>
          <button type="button" aria-label="Refresh wallets" className="cloak-btn-secondary p-2" disabled={loading} onClick={() => void loadSources()}><RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} /></button>
        </div>
        {isDarkbloom ? (
          <div className="space-y-2 rounded-[8px] border border-hairline bg-subtle p-3 text-[12px]">
            <p className="text-sec"><strong>Step 1 (Public):</strong> Derive a fresh one-time staging 0x address below (so Darkbloom payouts never cluster with Taskmarket or personal deposits) and withdraw a round bucket from <code>console.darkbloom.dev</code>. <strong>Step 2 (Private):</strong> Shield directly below into {rail === "ppv2" ? "Privacy Pools v2 (Base)" : "RAILGUN 0zk (Ethereum)"} over Tor.</p>
            <p className="text-[11px] text-sec">{rail === "ppv2" ? "Gas tip (Base): ETH shields directly. For Base USDC, include ~0.0002 Base ETH on that same fresh staging address (never from your main wallet) so Step 2 can approve & shield." : "Gas tip (Ethereum): ETH shields directly into RAILGUN 0zk. ERC-20 USDC requires ETH gas on that same fresh staging address (never from your main wallet)."}</p>
            {freshDbDest && <div className="flex flex-wrap items-center justify-between gap-2 rounded border border-hairline bg-card px-2.5 py-1.5"><code className="font-mono-cloak text-[11.5px] break-all">{freshDbDest}</code><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 py-0.5 text-[11px]" onClick={() => { void navigator.clipboard?.writeText(freshDbDest); onAnnounce("Copied Darkbloom staging address"); }}><Copy className="h-3 w-3" />Copy</button></div>}
            <div className="flex flex-wrap items-center gap-2">
              <button type="button" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={!gateOk || allocDb} onClick={() => void deriveDarkbloomAddr()}>{allocDb ? "Deriving…" : freshDbDest ? "New Staging Address" : "Step 1: Fresh Staging Address"}</button>
              <a href="https://console.darkbloom.dev/" target="_blank" rel="noreferrer" className="cloak-btn-secondary inline-flex items-center gap-1 py-1 text-[11.5px]">Open Darkbloom Payouts <ExternalLink className="h-3 w-3" /></a>
              <button type="button" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={!gateOk || loading} onClick={() => void loadDbVaults()}>Refresh Balances</button>
              {onCompleted && <button type="button" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={!gateOk} onClick={() => { onCompleted({ rail, network: rail === "ppv2" ? "base" : "ethereum", amount: "" }); onClose(); }}>Open Private Funds…</button>}
            </div>
            {dbVaults.length > 0 && <div className="space-y-1.5 border-t border-hairline pt-2"><p className="text-[11px] font-medium text-sec">Darkbloom Staging Addresses (Step 2 Direct Shield)</p>{dbVaults.slice(0, 4).map((v) => { const canShield = Number(v.liveUsdcDecimal || "0") > 0 || Number(v.liveEthDecimal || "0") > (rail === "ppv2" ? 0.0002 : 0.003); return <div key={v.addressIndex} className="flex flex-wrap items-center justify-between gap-2 rounded border border-hairline bg-card px-2.5 py-1.5 text-[11.5px]"><div className="min-w-0"><span className="font-semibold">Vault #{v.addressIndex}</span> <code className="font-mono-cloak text-sec">{v.ephemeralAddress.slice(0, 8)}…{v.ephemeralAddress.slice(-6)}</code><p className="tabular-nums text-[11px] text-sec">{v.liveUsdcDecimal} USDC · {v.liveEthDecimal} ETH</p></div>{canShield ? <button type="button" className="cloak-btn-primary py-1 text-[11px]" disabled={!gateOk || sweepingIdx !== null} onClick={() => void shieldDbVault(v)}>{sweepingIdx === v.addressIndex ? "Shielding…" : `Step 2: Shield into ${rail === "ppv2" ? "PPv2" : "0zk"}`}</button> : <span className="text-[11px] text-sec">Awaiting payout</span>}</div>; })}</div>}
          </div>
        ) : <>
          {needsGasless && <label className="flex items-start gap-2 rounded-[7px] border border-hairline bg-subtle p-2.5 text-[12px] cursor-pointer"><input type="checkbox" className="mt-0.5" checked={useGaslessEth} onChange={(e) => setUseGaslessEth(e.target.checked)} /><span><strong>Gasless Tor Permit ($0 Base ETH needed):</strong> Cross-wallet gas sponsoring is disabled to prevent linking Work and Cloud addresses. Bridge Base USDC → Ethereum ETH via EIP-3009 over Tor instead.</span></label>}
          <label className="flex flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Staging 0x address (Step 1 · public) {dest ? "(auto-filled)" : ""}</span><input maxLength={64} className="cloak-input w-full font-mono-cloak text-[12px]" placeholder="0x… (auto-fills when Private Funds is unlocked)" value={dest} onChange={(e) => setDest(e.target.value)} /></label>
          <div className="flex flex-wrap items-end gap-2">
            <label className="flex min-w-0 flex-1 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Amount (Base USDC)</span><input maxLength={32} className="cloak-input w-full text-[12px]" placeholder="10.00" value={amount} onChange={(e) => setAmount(e.target.value)} /></label>
            {active && active.stableMicroUsd > 0 && <><button type="button" className="cloak-btn-secondary py-1.5 text-[11.5px]" onClick={() => setAmount(((active.stableMicroUsd * 0.5) / 1e6).toFixed(2))}>50%</button><button type="button" className="cloak-btn-secondary py-1.5 text-[11.5px]" onClick={() => setAmount((active.stableMicroUsd / 1e6).toFixed(2))}>Max</button></>}
          </div>
          {bucketHint && <div className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] border border-warn/40 bg-warn/10 px-2.5 py-1.5 text-[11.5px]"><span className="text-warn">Odd amount reduces pool anonymity set.</span><button type="button" className="cloak-btn-secondary py-0.5 text-[11px]" onClick={() => setAmount(bucketHint.suggested)}>Snap to {bucketHint.suggested} USDC{bucketHint.rem ? ` (leave ${bucketHint.rem})` : ""}</button></div>}
        </>}
        {error && <AlertBanner tone="err" title="Deposit step error"><p>{error}</p></AlertBanner>}
        {receipt && <AlertBanner tone="warn" title="Step 1 complete — NOT private yet" actions={onCompleted ? <button type="button" className="cloak-btn-primary py-1 text-[11.5px]" onClick={() => { onCompleted(receipt.next); onClose(); }}>Step 2: Shield into Pool Now</button> : undefined}><p>{receipt.detail}</p><p className="mt-1 font-mono-cloak text-[11px] break-all">{receipt.ref}</p></AlertBanner>}
        <div className="flex justify-end gap-2 pt-1">
          <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={onClose}>Close</button>
          {!isDarkbloom && !receipt && <button type="button" className="cloak-btn-primary" disabled={busy || !gateOk || !active} onClick={() => void submit()}>{busy ? "Submitting Step 1 over Tor…" : useRelay ? "Step 1: Bridge to Staging (Tor · $0 ETH)" : "Step 1: Transfer to Staging (Tor)"}</button>}
        </div>
      </div>
    </Modal>
  );
}
