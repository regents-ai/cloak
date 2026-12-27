import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ArrowRight, CheckCircle2 } from "lucide-react";
import { cloakIpc } from "../lib/ipc";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { errText, shortMiddle } from "../lib/format";
import { useKeyedAsync, useLocalStorageState } from "../lib/hooks";
import { chainDisplayName, classifySettlementStatus, formatVaultLiveBalances, isValidEvmAddress, snapToCleanBucket } from "../lib/shieldedWallet";
import { formatMicroUsd, parseUsdToMicro, type CloakBaseWalletDto, type SecurityProfile } from "../types/cloak";
import type { EphemeralVaultStatusDto, ShieldedChainId } from "../types/shieldedWallet";
import { ChoicePills, Disclosure, Modal } from "./Controls";
import { OutsideLink } from "./Feedback";
import { AlertBanner, CopyButton, ItemRow, PaginatedList, RefreshButton } from "./primitives";

const hasGas = (wei: string) => { try { return BigInt(wei || "0") >= 100_000_000_000_000n; } catch { return false; } };
const formatMicroFloor = (micros: number): string => {
  const safe = Math.max(0, Math.floor(micros));
  const whole = Math.floor(safe / 1_000_000), frac = String(safe % 1_000_000).padStart(6, "0").replace(/0+$/, "");
  return `${whole}.${frac.padEnd(2, "0")}`;
};
const savedRail = (raw: string): "ppv2" | "railgun" => (raw === "railgun" ? "railgun" : "ppv2");
const RAIL_META = {
  ppv2: { label: "Privacy Pools v2 (Base)", short: "PPv2", network: "base" as const, chainId: 8453, minEth: 0.0002, gasNote: "Gas note (Base): ETH shields directly. For Base USDC, include ~0.0002 Base ETH on that same staging address (not from your main wallet) for approval and shielding gas." },
  railgun: { label: "RAILGUN 0zk (Ethereum)", short: "0zk", network: "ethereum" as const, chainId: 1, minEth: 0.003, gasNote: "Gas note (Ethereum): ETH shields directly into RAILGUN 0zk. USDC requires ETH gas on that same staging address (not from your main wallet)." },
};

export function SendToPrivateModal({ open, initialSourceKind = "taskmarket", initialDest, torRunning, securityProfile, platform, policyEpoch, onClose, onStartTor, onOpenGeneral, onCompleted, onAnnounce }: {
  open: boolean; initialSourceKind?: CloakBaseWalletDto["kind"] | "darkbloom"; initialDest?: string | null; torRunning: boolean; securityProfile: SecurityProfile; platform?: string; policyEpoch?: number;
  onClose: () => void; onStartTor?: () => void; onOpenGeneral?: () => void; onCompleted?: (info: { rail: "ppv2" | "railgun"; network: "base" | "ethereum"; amount: string }) => void; onAnnounce: (msg: string) => void;
}) {
  const [rail, setRail] = useLocalStorageState<"ppv2" | "railgun">("cloak.privateDepositRail.v1", "ppv2", savedRail), [railAdvOpen, setRailAdvOpen] = useState(false);
  const [wallets, setWallets] = useState<CloakBaseWalletDto[]>([]), [srcKind, setSrcKind] = useState<string>(initialSourceKind), [liveEpoch, setLiveEpoch] = useState<number | undefined>(policyEpoch);
  const [dest, setDest] = useState(initialDest ?? ""), [amount, setAmount] = useState("10.00"), [useGaslessEth, setUseGaslessEth] = useState(false);
  const [freshDbDest, setFreshDbDest] = useState<string | null>(null), [dbVaults, setDbVaults] = useState<EphemeralVaultStatusDto[]>([]), [own0zk, setOwn0zk] = useState<string | null>(null);
  const [step1Receipt, setStep1Receipt] = useState<{ ref: string; detail: string; next: { rail: "ppv2" | "railgun"; network: "base" | "ethereum"; amount: string } } | null>(null);
  const [directShieldReceipt, setDirectShieldReceipt] = useState<{ txHash: string; detail: string; tone: "ok" | "warn" | "err" } | null>(null);
  const op = useKeyedAsync();
  const loading = op.isBusy("load");
  const allocDb = op.isBusy("alloc");
  const busy = op.isBusy("submit");
  const sweeping = op.hasBusyPrefix("sweep:");
  const modalBusy = busy || sweeping || allocDb;
  const meta = RAIL_META[rail], isDarkbloom = srcKind === "darkbloom", active = isDarkbloom ? null : (wallets.find((w) => w.kind === srcKind) ?? wallets[0] ?? null);
  const needsGasless = Boolean(!isDarkbloom && rail === "ppv2" && active && !hasGas(active.nativeWei)), useRelay = !isDarkbloom && (rail === "railgun" || (needsGasless && useGaslessEth));
  const bucketHint = snapToCleanBucket(Number(amount.trim().replace(/[$,]/g, "")), "USDC");
  const profileAllowed = securityProfile === "privateCloud";
  const gateOk = torRunning && profileAllowed;
  const gateBlockedReason = !profileAllowed && !torRunning
    ? "Cloud allowed / All modes and Tor are required before depositing into Private Funds."
    : !profileAllowed
      ? "Cloud allowed / All modes required before depositing into Private Funds."
      : !torRunning
        ? "Tor must be running before depositing into Private Funds."
        : null;
  const parsedMicros = parseUsdToMicro(amount);
  const balanceInsufficient = Boolean(
    !isDarkbloom
      && active
      && active.balanceChecked
      && parsedMicros != null
      && parsedMicros > 0
      && parsedMicros > active.stableMicroUsd,
  );
  const balanceUnchecked = Boolean(!isDarkbloom && active && !active.balanceChecked);
  const submitDisabledReason = !gateOk
    ? (gateBlockedReason ?? "Cloud allowed / All modes and Tor are required before depositing.")
    : !active
      ? "Select a source wallet first."
      : !parsedMicros || parsedMicros <= 0
        ? "Enter a positive Base USDC amount."
        : balanceInsufficient
          ? `Needs ${formatMicroUsd(parsedMicros)} USDC on Base Mainnet `
            + `(balance: ${formatMicroUsd(active.stableMicroUsd)})`
          : !isValidEvmAddress(dest)
            ? "Open & unlock Private Funds first (or enter a valid 0x staging address)."
            : undefined;

  const visible = useRef(false);
  useLayoutEffect(() => {
    visible.current = open;
    return () => { visible.current = false; };
  }, [open]);
  const loadDbVaults = async () => {
    if (!visible.current) return;
    const r = await shieldedWalletIpc.ephemeralVaults().catch(() => null);
    if (r?.vaults) setDbVaults(r.vaults.filter((v) => v.target.toLowerCase().includes("darkbloom") && v.status !== "swept"));
  };
  const loadSources = () => op.run("load", async () => {
    if (!visible.current) return;
    const [baseRes, shRes] = await Promise.all([cloakIpc.taskmarketAction<{ wallets: CloakBaseWalletDto[]; policyEpoch?: number }>("cloak_base_wallets", {}).catch(() => ({ wallets: [] as CloakBaseWalletDto[], policyEpoch: undefined })), shieldedWalletIpc.status().catch(() => null)]);
    const list = baseRes.wallets ?? [];
    setWallets(list);
    if (typeof baseRes.policyEpoch === "number") setLiveEpoch(baseRes.policyEpoch);
    if (!initialDest && shRes?.opened?.publicAddress) setDest(shRes.opened.publicAddress);
    if (shRes?.opened?.privateAddress) setOwn0zk(shRes.opened.privateAddress);
    if (initialSourceKind !== "darkbloom") setSrcKind((list.find((w) => w.kind === initialSourceKind) ?? list[0])?.kind ?? initialSourceKind);
    await loadDbVaults();
  });
  useEffect(() => { if (!open) return; op.clearError(); setStep1Receipt(null); setDirectShieldReceipt(null); setFreshDbDest(null); setSrcKind(initialSourceKind); if (initialDest) setDest(initialDest); void loadSources(); }, [open, initialSourceKind, initialDest]);
  useEffect(() => { if (needsGasless) setUseGaslessEth(true); }, [needsGasless]);

  const pickRail = (r: "ppv2" | "railgun") => {
    if (modalBusy) return;
    setRail(r);
    op.clearError();
    setDirectShieldReceipt(null);
    if (isDarkbloom && gateOk) void shieldedWalletIpc.setNetwork(RAIL_META[r].network).then(() => loadDbVaults(), (e) => op.setError(errText(e)));
  };
  const deriveDarkbloomAddr = () => op.run("alloc", async () => {
    const r = await shieldedWalletIpc.allocateEphemeralRecipient("darkbloom_payout", "Darkbloom Payout", meta.chainId);
    setFreshDbDest(r.address);
    onAnnounce("Derived fresh one-time Darkbloom staging address");
    await loadDbVaults();
  });
  const shieldDbVault = (v: EphemeralVaultStatusDto) => {
    if (!gateOk || sweeping) return;
    setDirectShieldReceipt(null);
    return op.run(`sweep:${v.addressIndex}`, async () => {
      await shieldedWalletIpc.setNetwork(meta.network);
      const r = await shieldedWalletIpc.sweepEphemeral({ addressIndex: v.addressIndex, destinationPrivateAddress: own0zk ?? undefined });
      const proto = r.destinationProtocol === "privacy_pools_v2" ? "Privacy Pools v2" : "RAILGUN 0zk", st = (r.settlementStatus ?? "").toLowerCase(), amt = `${r.sweptAmountDecimal} ${r.sweptTokenSymbol}`, { kind } = classifySettlementStatus(r.settlementStatus);
      const [tone, detail]: ["ok" | "warn" | "err", string] = kind === "reverted"
        ? ["err", `Step 2 shield transaction reverted on-chain — funds remain recoverable in Vault #${v.addressIndex}.`]
        : kind === "pending" ? ["warn", st === "asp_screening_pending" ? `Step 2 submitted (${amt} into ${proto}) — awaiting ASP screening approval.` : `Step 2 submitted (${amt}) — awaiting on-chain confirmation. Vault stays open until settled.`]
        : ["ok", `Step 2 complete: shielded ${amt} from Vault #${v.addressIndex} directly into ${proto} over Tor.`];
      setDirectShieldReceipt({ txHash: r.txHash, tone, detail }); onAnnounce(`Step 2 ${st || "submitted"}: ${amt} → ${proto}`); await loadDbVaults();
    });
  };
  const submit = () => {
    const micros = parseUsdToMicro(amount);
    const bad = !gateOk
      ? (gateBlockedReason ?? "Cloud allowed / All modes and Tor are required before depositing into Private Funds.")
      : !micros || micros <= 0
        ? "Enter a positive Base USDC amount."
        : active && active.balanceChecked && micros > active.stableMicroUsd
          ? `Needs ${formatMicroUsd(micros)} USDC on Base Mainnet `
            + `(balance: ${formatMicroUsd(active.stableMicroUsd)}).`
          : !isValidEvmAddress(dest)
            ? "Open & unlock Private Funds first (or enter a valid 0x staging address)."
            : null;
    if (bad || !micros) return op.setError(bad!);
    return op.run("submit", async () => {
      const sourceKind = active?.kind ?? srcKind, to = dest.trim(), floor = formatMicroFloor(micros);
      const expectedPolicyEpoch = liveEpoch ?? policyEpoch;
      const out = useRelay
        ? await cloakIpc.taskmarketAction<{ requestId: string; amountOutFormatted: string }>("relay_base_permit_tor", { sourceKind, to, destinationAsset: "ETH", amountMicroUsd: micros, ...(expectedPolicyEpoch != null ? { expectedPolicyEpoch } : {}) }).then((r) => {
          const clean = snapToCleanBucket(Number(r.amountOutFormatted), "ETH")?.suggested ?? r.amountOutFormatted;
          return { ref: r.requestId, summary: `Bridged $${floor} Base USDC → ~${r.amountOutFormatted} ETH gaslessly over Tor to your public staging address (~5–30s fill).`, bucket: `${clean} ETH`, next: { rail, network: "ethereum" as const, amount: clean } };
        })
        : await cloakIpc.taskmarketAction<{ txHash: string }>("base_transfer_tor", { sourceKind, chainId: 8453, to, asset: "USDC", amountAtomic: String(micros), ...(expectedPolicyEpoch != null ? { expectedPolicyEpoch } : {}) }).then((r) => {
          const clean = snapToCleanBucket(micros / 1e6, "USDC")?.suggested ?? floor;
          return { ref: r.txHash, summary: `Transferred $${floor} Base USDC publicly over Tor to your staging address.`, bucket: `${clean} USDC`, next: { rail: "ppv2" as const, network: "base" as const, amount: clean } };
        });
      setStep1Receipt({ ref: out.ref, detail: `Step 1 complete — NOT private yet. ${out.summary} Complete Step 2 below to shield into clean bucket ${out.bucket}.`, next: out.next });
      onAnnounce("Step 1 complete — open Private Funds to shield into the pool"); void loadSources();
    });
  };

  const step2Done = directShieldReceipt?.tone === "ok", step1Done = Boolean(step1Receipt) || step2Done;
  const renderDbVault = (v: EphemeralVaultStatusDto) => {
    const canShield = v.canSweepOnActiveNetwork ?? (!v.balanceReadFailed && (Number(v.liveUsdcDecimal || "0") > 0 || Number(v.liveEthDecimal || "0") > meta.minEth));
    const balLine = v.balanceReadFailed ? "Balance read failed over RPC — refresh" : `${formatVaultLiveBalances(v)}${v.polledChainId ? ` (${chainDisplayName(v.polledChainId as ShieldedChainId)})` : ""}`;
    return <ItemRow key={v.addressIndex} className="rounded border border-hairline bg-card px-2.5 py-1.5" primary={<>Vault #{v.addressIndex} <code className="font-mono-cloak font-normal text-sec">{shortMiddle(v.ephemeralAddress, 8, 6)}</code></>} secondary={<><p className="tabular-nums">{balLine}</p>{!canShield && v.sweepBlockedReason && <p className="text-[10.5px] text-warn">{v.sweepBlockedReason}</p>}</>} actions={canShield ? <button type="button" className="cloak-btn-primary py-1 text-[11px]" disabled={!gateOk || sweeping} onClick={() => void shieldDbVault(v)}>{op.isBusy(`sweep:${v.addressIndex}`) ? "Shielding…" : `Step 2: Shield into ${meta.short}`}</button> : <span className="text-[11px] text-sec">{v.sweepBlockedReason ? "Blocked" : "Awaiting payout"}</span>} />;
  };
  return (
    <Modal
      maxWidth="max-w-lg"
      open={open} busy={modalBusy}
      title="Deposit into Private Funds"
      subtitle={
        `2-step deposit over Tor: Step 1 prompts ${platform === "linux" ? "Linux Polkit" : "Windows Hello"} `
        + "to transfer publicly to staging, Step 2 shields into the pool."
      }
      onClose={() => !modalBusy && onClose()}
      footer={(
        <div className="flex justify-end gap-2">
          <button type="button" className="cloak-btn-secondary" disabled={modalBusy} onClick={onClose}>
            Close
          </button>
          {!isDarkbloom && !step1Receipt && (
            <button
              type="button"
              className="cloak-btn-primary"
              disabled={modalBusy || !gateOk || !active || balanceInsufficient}
              title={submitDisabledReason}
              onClick={() => void submit()}
            >
              {busy
                ? "Submitting Step 1 over Tor…"
                : useRelay
                  ? "Step 1: Bridge to Staging (Tor · $0 ETH)"
                  : "Step 1: Transfer to Staging (Tor)"}
            </button>
          )}
        </div>
      )}
    >
      <div data-testid="cloak-send-private-modal" className="space-y-3 text-[12.5px]">
        <div className="space-y-1.5 rounded-[8px] border border-hairline bg-subtle p-2.5">
          <div className="flex flex-wrap items-center gap-1.5 text-[11.5px] font-medium">
            <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${step1Done ? "bg-ok/15 text-ok" : "bg-cta/15 text-ink font-semibold"}`}>{step1Done ? <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" /> : <span className="font-bold">1.</span>} Step 1 of 2 · Public transfer</span>
            <ArrowRight aria-hidden="true" className="h-3.5 w-3.5 text-sec" />
            <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${step2Done ? "bg-ok/15 text-ok" : step1Done ? "bg-warn/20 text-warn font-semibold" : "text-sec"}`}>{step2Done ? <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" /> : <span className="font-bold">2.</span>} Step 2 of 2 · {step2Done ? "Shielded into pool" : "Shield into pool (required for privacy)"}</span>
          </div>
          <p className="text-[11.5px] text-sec">{step2Done ? "Step 2 complete: funds were shielded directly into your Private Funds pool over Tor." : step1Done ? "Funds are on your public 0x staging address and are NOT private yet. Finish Step 2 below to shield them into the pool." : "Step 1 moves funds publicly on-chain to your Private Funds 0x staging address. Funds are NOT private until you finish Step 2 (Shield into pool)."}</p>
        </div>
        <AlertBanner
          tone={gateOk ? "ok" : "warn"}
          title={
            gateOk
              ? "Tor isolation verified"
              : !profileAllowed
                ? "Cloud allowed / All modes required"
                : "Tor required before depositing"
          }
          actions={
            !profileAllowed && onOpenGeneral
              ? (
                <button
                  type="button"
                  className="cloak-btn-primary py-1 text-[11.5px]"
                  onClick={onOpenGeneral}
                >
                  Open Connections
                </button>
              )
              : !torRunning && onStartTor
                ? (
                  <button
                    type="button"
                    className="cloak-btn-primary py-1 text-[11.5px]"
                    onClick={onStartTor}
                  >
                    Start Tor
                  </button>
                )
                : undefined
          }
        >
          <p>
            {gateOk
              ? "Traffic routes strictly through Cloak's isolated Tor circuit (clearnet blocked)."
              : gateBlockedReason}
          </p>
        </AlertBanner>
        <div className="flex items-end gap-2">
          <label className="flex min-w-0 flex-1 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Source Work / Cloud Wallet</span><select className="cloak-input w-full min-w-0 truncate text-[12px]" value={isDarkbloom ? "darkbloom" : (active?.kind ?? srcKind)} onChange={(e) => setSrcKind(e.target.value)}>{wallets.map((w) => <option key={w.kind} value={w.kind}>{w.label.slice(0, 48)} ({formatMicroUsd(w.stableMicroUsd)} USDC)</option>)}<option value="darkbloom">Darkbloom · Payout Balance (Darkbloom Console)</option></select></label>
          <RefreshButton busy={loading} onClick={() => void loadSources()} />
        </div>
        {isDarkbloom ? (
          <div className="space-y-2 rounded-[8px] border border-hairline bg-subtle p-3 text-[12px]">
            <p className="text-sec"><strong>Step 1 (Public):</strong> Create a fresh one-time staging address below (so Darkbloom payouts stay separate from other deposits) and withdraw a round amount from Darkbloom Console. <strong>Step 2 (Private):</strong> Shield directly below into {meta.label} over Tor.</p>
            <p className="text-[11px] text-sec">{meta.gasNote}</p>
            {freshDbDest && <div className="flex flex-wrap items-center justify-between gap-2 rounded border border-hairline bg-card px-2.5 py-1.5"><code className="font-mono-cloak text-[11.5px] break-all">{freshDbDest}</code><CopyButton value={freshDbDest} label="Copy" size="xs" onAnnounce={onAnnounce} announceMsg="Copied Darkbloom staging address" /></div>}
            <div className="flex flex-wrap items-center gap-2">
              <button type="button" className="cloak-btn-secondary py-1 text-[11.5px]" disabled={!gateOk || allocDb} onClick={() => void deriveDarkbloomAddr()}>{allocDb ? "Deriving…" : freshDbDest ? "New Staging Address" : "Step 1: Fresh Staging Address"}</button>
              <OutsideLink href="https://console.darkbloom.dev/" label="Darkbloom Console" />
              <RefreshButton busy={loading} disabled={!gateOk} label="Refresh Balances" className="cloak-btn-secondary py-1 text-[11.5px]" onClick={() => void loadDbVaults()} />
              {onCompleted && (
                <button
                  type="button"
                  className="cloak-btn-secondary py-1 text-[11.5px]"
                  disabled={!gateOk || modalBusy}
                  onClick={() => {
                    onCompleted({ rail, network: meta.network, amount: "" });
                    onClose();
                  }}
                >
                  Open Private Funds…
                </button>
              )}
            </div>
            {dbVaults.length > 0 && <div className="space-y-1.5 border-t border-hairline pt-2"><p className="text-[11px] font-medium text-sec">Darkbloom Staging Addresses (Step 2 Direct Shield)</p><PaginatedList items={dbVaults} step={4} resetKey={open} as="div" className="space-y-1.5" footerClassName="pt-1" renderItem={renderDbVault} /></div>}
          </div>
        ) : <>
          {needsGasless && (
            <label className="flex items-start gap-2 rounded-[7px] border border-hairline bg-subtle p-2.5 text-[12px] cursor-pointer">
              <input
                type="checkbox"
                className="mt-0.5"
                checked={useGaslessEth}
                onChange={(e) => setUseGaslessEth(e.target.checked)}
              />
              <span>
                <strong>Gasless bridge over Tor ($0 Base ETH needed):</strong> Converts Base USDC
                to Ethereum ETH over Tor without linking your Work and Cloud wallets.
              </span>
            </label>
          )}
          <label className="flex flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Staging 0x address (Step 1 · public) {dest ? "(auto-filled)" : ""}</span><input maxLength={64} className="cloak-input w-full font-mono-cloak text-[12px]" placeholder="0x… (auto-fills when Private Funds is unlocked)" value={dest} onChange={(e) => setDest(e.target.value)} /></label>
          <div className="flex flex-wrap items-end gap-2">
            <label className="flex min-w-0 flex-1 flex-col gap-1 text-[11.5px]"><span className="font-medium text-sec">Amount (Base USDC)</span><input maxLength={32} className="cloak-input w-full text-[12px]" placeholder="10.00" value={amount} onChange={(e) => setAmount(e.target.value)} /></label>
            {active && active.stableMicroUsd > 0 && <><button type="button" className="cloak-btn-secondary py-1.5 text-[11.5px]" onClick={() => setAmount(formatMicroFloor(Math.floor(active.stableMicroUsd / 2)))}>50%</button><button type="button" className="cloak-btn-secondary py-1.5 text-[11.5px]" onClick={() => setAmount(formatMicroFloor(active.stableMicroUsd))}>Max</button></>}
          </div>
          {balanceInsufficient && active && parsedMicros != null && (
            <div
              data-testid="cloak-send-private-insufficient"
              className={
                "flex flex-wrap items-center justify-between gap-2 rounded-[7px] "
                + "border border-warn-border bg-warn-bg px-2.5 py-1.5 text-[11.5px] text-warn"
              }
            >
              <span>
                Needs {formatMicroUsd(parsedMicros)} USDC on Base Mainnet
                {" "}(balance: {formatMicroUsd(active.stableMicroUsd)})
              </span>
              <div className="flex flex-wrap items-center gap-1.5">
                {active.stableMicroUsd > 0 && (
                  <button
                    type="button"
                    className="cloak-btn-secondary py-0.5 text-[11px]"
                    onClick={() => setAmount(formatMicroFloor(active.stableMicroUsd))}
                  >
                    Use Max
                  </button>
                )}
                <CopyButton
                  value={active.address}
                  label="Copy Deposit Address"
                  size="xs"
                  onAnnounce={onAnnounce}
                  announceMsg="Copied deposit address"
                />
              </div>
            </div>
          )}
          {balanceUnchecked && (
            <div
              className={
                "flex flex-wrap items-center justify-between gap-2 rounded-[7px] "
                + "border border-hairline bg-subtle px-2.5 py-1.5 text-[11.5px] text-warn"
              }
            >
              <span>Balance unavailable — verify Base USDC before confirming.</span>
              <button
                type="button"
                className="cloak-btn-secondary py-0.5 text-[11px]"
                disabled={loading}
                onClick={() => void loadSources()}
              >
                Retry Balance
              </button>
            </div>
          )}
          {bucketHint && <div className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] border border-warn/40 bg-warn/10 px-2.5 py-1.5 text-[11.5px]"><span className="text-warn">Odd amount reduces pool privacy.</span><button type="button" className="cloak-btn-secondary py-0.5 text-[11px]" onClick={() => setAmount(bucketHint.suggested)}>Snap to {bucketHint.suggested} USDC{bucketHint.rem ? ` (leave ${bucketHint.rem})` : ""}</button></div>}
        </>}
        <Disclosure title="Advanced: Privacy Rail" subtitle={meta.label} open={railAdvOpen} onToggle={() => setRailAdvOpen((v) => !v)}><ChoicePills ariaLabel="Private destination rail" role="radiogroup" itemRole="radio" value={rail} onChange={pickRail} options={(["ppv2", "railgun"] as const).map((value) => ({ value, label: RAIL_META[value].label }))} /></Disclosure>
        {op.error && <AlertBanner tone="err" title="Deposit step error"><p>{op.error}</p></AlertBanner>}
        {directShieldReceipt && <AlertBanner tone={directShieldReceipt.tone} title={directShieldReceipt.tone === "ok" ? "Step 2 complete — shielded into pool" : directShieldReceipt.tone === "err" ? "Step 2 reverted on-chain" : "Step 2 submitted — awaiting settlement"} actions={<CopyButton value={directShieldReceipt.txHash} label="Copy Tx" size="xs" onAnnounce={onAnnounce} announceMsg="Copied transaction hash" />}><p>{directShieldReceipt.detail}</p><p className="mt-1 font-mono-cloak text-[11px] break-all">{directShieldReceipt.txHash}</p></AlertBanner>}
        {step1Receipt && <AlertBanner tone="warn" title="Step 1 complete — NOT private yet" actions={<><CopyButton value={step1Receipt.ref} label="Copy Ref" size="xs" onAnnounce={onAnnounce} announceMsg="Copied transfer reference" />{onCompleted && <button type="button" className="cloak-btn-primary py-1 text-[11.5px]" onClick={() => { onCompleted(step1Receipt.next); onClose(); }}>Step 2: Shield into Pool Now</button>}</>}><p>{step1Receipt.detail}</p><p className="mt-1 font-mono-cloak text-[11px] break-all">{step1Receipt.ref}</p></AlertBanner>}
      </div>
    </Modal>
  );
}
