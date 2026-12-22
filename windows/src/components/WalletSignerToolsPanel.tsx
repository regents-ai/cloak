import { useEffect, useState } from "react";
import { ShieldCheck, Vault } from "lucide-react";
import { SegmentedControl, StatusPill } from "./Controls";
import { AlertBanner, CopyButton, KvList, RefreshButton, SectionCard, SubtlePanel } from "./primitives";
import { ClearSignReviewModal } from "./ClearSignReviewModal";
import { useKeyedAsync } from "../lib/hooks";
import { isMainnetChainId, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import type {
  AgentWalletProposalDto,
  ClearSignPreviewResponseDto,
  ClearSignUnsignedTxDto,
  DefiReadStateResponseDto,
  SafeStateResponseDto,
  SafeTxInputDto,
  SafeTxPreviewResponseDto,
  TransportMode,
  WalletAllowanceEntryDto,
} from "../types/shieldedWallet";

type SubSection = "allowances" | "safe" | "defi";
type DefiModuleKey = "morpho" | "stake_eth" | "cow_orders" | "ens";
type DefiFieldKey = "target" | "tokenA" | "tokenB" | "amount" | "minOut" | "parts" | "freq" | "ens";
type DefiForm = Record<DefiFieldKey, string>;

interface OutcomeState {
  status: "confirmed" | "reverted" | "submitted";
  summary: string;
  txHash: string;
  viaTor: boolean;
}

type ReviewPayload =
  | {
      kind: "revoke" | "eoa";
      tx: ClearSignUnsignedTxDto;
      preview: ClearSignPreviewResponseDto;
      proposalId?: string;
    }
  | {
      kind: "safe";
      safeTx: SafeTxInputDto;
      safePreview: SafeTxPreviewResponseDto;
      proposalId?: string;
    };

interface DefiFieldSpec {
  key: DefiFieldKey;
  placeholder: string;
  mono?: boolean;
  show?: (action: string) => boolean;
}

const DEFI_MODULES: Record<DefiModuleKey, {
  label: string;
  actions: ReadonlyArray<readonly [string, string]>;
  fields: readonly DefiFieldSpec[];
}> = {
  morpho: {
    label: "Morpho",
    actions: [
      ["earn_deposit", "Vault Deposit (Earn)"],
      ["earn_withdraw", "Vault Withdraw"],
    ],
    fields: [
      { key: "target", placeholder: "Vault address (0x…)", mono: true },
      { key: "tokenA", placeholder: "Asset token for Safe batch (optional 0x…)", mono: true },
      { key: "amount", placeholder: "Exact amount (raw units)", mono: true },
    ],
  },
  stake_eth: {
    label: "Stake ETH",
    actions: [
      ["lido_stake", "Lido Stake ETH → stETH"],
      ["lido_wrap", "Lido Wrap stETH → wstETH"],
      ["lido_unwrap", "Lido Unwrap wstETH → stETH"],
      ["rocketpool_stake", "Rocket Pool Stake ETH → rETH"],
    ],
    fields: [{ key: "amount", placeholder: "Exact amount (wei)", mono: true }],
  },
  cow_orders: {
    label: "CoW Orders",
    actions: [
      ["create_twap", "Create TWAP / Daily DCA"],
      ["cancel_order", "Cancel Standing Order"],
    ],
    fields: [
      { key: "tokenA", placeholder: "Sell token (0x…)", mono: true, show: (a) => a === "create_twap" },
      { key: "tokenB", placeholder: "Buy token (0x…)", mono: true, show: (a) => a === "create_twap" },
      { key: "amount", placeholder: "Part sell amount (raw)", mono: true, show: (a) => a === "create_twap" },
      { key: "minOut", placeholder: "Min buy per part (raw)", mono: true, show: (a) => a === "create_twap" },
      { key: "parts", placeholder: "Parts (1–365)", mono: true, show: (a) => a === "create_twap" },
      { key: "freq", placeholder: "Interval (sec)", mono: true, show: (a) => a === "create_twap" },
      { key: "target", placeholder: "Order hash (0x…)", mono: true, show: (a) => a !== "create_twap" },
    ],
  },
  ens: {
    label: "ENS",
    actions: [
      ["set_primary_name", "Set Primary Reverse Name"],
      ["set_addr", "Set Forward Address"],
      ["set_text", "Set Text Record"],
    ],
    fields: [
      { key: "ens", placeholder: "ENS name (e.g. alice.eth)" },
      { key: "target", placeholder: "Resolver contract (0x…)", mono: true, show: (a) => a !== "set_primary_name" },
      { key: "tokenA", placeholder: "Target address (0x…)", mono: true, show: (a) => a === "set_addr" },
      { key: "tokenA", placeholder: "Record key (e.g. url)", show: (a) => a === "set_text" },
      { key: "tokenB", placeholder: "Record value", show: (a) => a === "set_text" },
    ],
  },
};

const INITIAL_DEFI_FORM: DefiForm = {
  target: "",
  tokenA: "",
  tokenB: "",
  amount: "",
  minOut: "",
  parts: "7",
  freq: "86400",
  ens: "",
};

const OUTCOME_META = {
  confirmed: { tone: "neutral", title: "Confirmed on-chain" },
  reverted: { tone: "err", title: "Transaction reverted on-chain" },
  submitted: { tone: "warn", title: "Broadcast submitted (confirmation pending)" },
} as const;

export function WalletSignerToolsPanel({
  activeChainId,
  transportMode,
  onlineAllowed,
  canSend,
  publicAddress,
  onCopyText,
  onAnnounce,
}: {
  activeChainId: number;
  transportMode: TransportMode;
  onlineAllowed: boolean;
  canSend: boolean;
  publicAddress: string | null;
  onCopyText: (text: string, label: string, sensitive: boolean) => void;
  onAnnounce: (msg: string) => void;
}) {
  const [section, setSection] = useState<SubSection>("allowances");
  const [allowances, setAllowances] = useState<WalletAllowanceEntryDto[]>([]);
  const [proposals, setProposals] = useState<AgentWalletProposalDto[]>([]);
  const [scanned, setScanned] = useState(false);
  const [customToken, setCustomToken] = useState("");
  const [customSpender, setCustomSpender] = useState("");
  const [outcome, setOutcome] = useState<OutcomeState | null>(null);
  const [review, setReview] = useState<ReviewPayload | null>(null);
  const act = useKeyedAsync();

  const [safeAddress, setSafeAddress] = useState("");
  const [safeUseMode, setSafeUseMode] = useState(false);
  const [safeState, setSafeState] = useState<SafeStateResponseDto | null>(null);

  const [defiMod, setDefiMod] = useState<DefiModuleKey>("stake_eth");
  const [defiAction, setDefiAction] = useState("lido_stake");
  const [form, setForm] = useState<DefiForm>(INITIAL_DEFI_FORM);
  const [defiState, setDefiState] = useState<DefiReadStateResponseDto | null>(null);

  useEffect(() => {
    let active = true;
    setAllowances([]);
    setScanned(false);
    setSafeState(null);
    setDefiState(null);
    setReview(null);
    setOutcome(null);
    void shieldedWalletIpc
      .agentWalletProposals()
      .then((res) => {
        if (active) setProposals(res.proposals ?? []);
      })
      .catch(() => {
        if (active) setProposals([]);
      });
    return () => {
      active = false;
    };
  }, [activeChainId, publicAddress]);

  const canRunTor = onlineAllowed && (activeChainId === 31337 || transportMode === "tor");
  const safeAddr = safeAddress.trim();
  const defiBlockedReason =
    defiMod === "stake_eth" && activeChainId !== 1 && activeChainId !== 31337
      ? "Lido and Rocket Pool staking is only available on Ethereum Mainnet (Chain 1) or Local Test Chain (31337)."
      : defiMod === "cow_orders" && (!safeUseMode || !safeAddr)
        ? "CoW standing orders require Gnosis Safe Vault mode (ERC-1271). Enable Safe Vault mode and enter your Safe address first."
        : null;

  const scanAllowances = (
    targets?: Array<{
      token: string;
      spender: string;
      spenderLabel?: string;
    }>,
  ) =>
    act.run("scan", async () => {
      const res = await shieldedWalletIpc.allowanceScan({
        owner: publicAddress ?? undefined,
        ...(targets && targets.length > 0 ? { targets } : {}),
      });
      setAllowances(res.allowances);
      setScanned(true);
    });

  const refreshProposals = async () => {
    try {
      const res = await shieldedWalletIpc.agentWalletProposals();
      setProposals(res.proposals ?? []);
    } catch {
      setProposals([]);
    }
  };

  const dismissProposal = (proposalId: string) =>
    act.run(`dismiss:${proposalId}`, async () => {
      await shieldedWalletIpc.agentWalletProposalUpdate({ proposalId, status: "dismissed" });
      await refreshProposals();
    });

  const reviewProposal = (prop: AgentWalletProposalDto) =>
    act.run(`proposal:${prop.proposalId}`, async () => {
      if (prop.chainId !== activeChainId) {
        throw new Error(`Switch your wallet network to Chain ${prop.chainId} before reviewing this proposal.`);
      }
      if (prop.kind === "erc20_revoke" && prop.spenderAddress) {
        const built = await shieldedWalletIpc.allowanceRevokeBuild({
          chainId: prop.chainId,
          token: prop.targetAddress,
          spender: prop.spenderAddress,
          from: publicAddress ?? undefined,
          simulate: canRunTor,
          populateLiveParams: canRunTor,
        });
        setReview({ kind: "revoke", tx: built.tx, preview: built.preview, proposalId: prop.proposalId });
      } else if (prop.kind === "safe_exec" && prop.safeAddress) {
        const safeTx: SafeTxInputDto = {
          chainId: prop.chainId,
          safeAddress: prop.safeAddress,
          to: prop.targetAddress,
          valueWei: prop.valueWei ?? "0",
          dataHex: prop.calldataHex ?? "0x",
          operation: prop.safeOperation ?? 0,
          safeTxGas: "0",
          baseGas: "0",
          gasPrice: "0",
          gasToken: "0x0000000000000000000000000000000000000000",
          refundReceiver: "0x0000000000000000000000000000000000000000",
          nonce: prop.safeNonce ?? 0,
        };
        const safePreview = await shieldedWalletIpc.safeTxPreview({ safeTx });
        setReview({ kind: "safe", safeTx, safePreview, proposalId: prop.proposalId });
      } else {
        const tx: ClearSignUnsignedTxDto = {
          chainId: prop.chainId,
          nonce: 0,
          maxPriorityFeePerGasWei: "100000000",
          maxFeePerGasWei: "2000000000",
          gasLimit: 65000,
          to: prop.targetAddress,
          valueWei: prop.valueWei ?? "0",
          dataHex: prop.calldataHex ?? "0x",
          from: publicAddress ?? undefined,
        };
        const preview = await shieldedWalletIpc.clearSignPreview({ tx, simulate: canRunTor });
        setReview({ kind: "eoa", tx, preview, proposalId: prop.proposalId });
      }
    });

  const scanCustomAllowancePair = () => {
    const token = customToken.trim();
    const spender = customSpender.trim();
    if (!token || !spender) return;
    void scanAllowances([{ token, spender, spenderLabel: "Custom Spender" }]);
  };

  const prepareRevoke = (entry: WalletAllowanceEntryDto) =>
    act.run(`revoke:${entry.token}:${entry.spender}`, async () => {
      const built = await shieldedWalletIpc.allowanceRevokeBuild({
        chainId: activeChainId,
        token: entry.token,
        spender: entry.spender,
        from: publicAddress ?? undefined,
        simulate: canRunTor,
        populateLiveParams: canRunTor,
      });
      setReview({ kind: "revoke", tx: built.tx, preview: built.preview });
    });

  const inspectSafe = () =>
    act.run("safe", async () => {
      setSafeState(await shieldedWalletIpc.safeState({ safeAddress: safeAddr }));
    });

  const readDefi = () =>
    act.run("defi-read", async () => {
      const target = form.target.trim();
      setDefiState(
        await shieldedWalletIpc.defiReadState({
          module: defiMod,
          owner: (safeUseMode && safeAddr) || publicAddress || undefined,
          vaultAddress: defiMod === "morpho" && target.length === 42 ? target : undefined,
          morphoMarketIdHex: defiMod === "morpho" && target.length === 66 ? target : undefined,
          ensName: defiMod === "ens" && form.ens.trim() ? form.ens.trim() : undefined,
        }),
      );
    });

  const buildDefi = () =>
    act.run("defi-build", async () => {
      const safe = safeUseMode ? safeAddr : "";
      const target = form.target.trim();
      const tokenA = form.tokenA.trim();
      const tokenB = form.tokenB.trim();
      const amount = form.amount.trim();
      const plan = await shieldedWalletIpc.defiBuildPlan({
        module: defiMod,
        action: defiAction,
        chainId: activeChainId,
        from: publicAddress ?? undefined,
        safeAddress: safe || undefined,
        safeNonce: safeState?.nonce ?? 0,
        resetApprovalAfter: true,
        vaultAddress: defiMod === "morpho" ? target || undefined : undefined,
        assetToken: defiMod === "morpho" ? tokenA || undefined : undefined,
        amountRaw: defiMod !== "cow_orders" && defiMod !== "ens" ? amount : undefined,
        sellToken: defiMod === "cow_orders" ? tokenA || undefined : undefined,
        buyToken: defiMod === "cow_orders" ? tokenB || undefined : undefined,
        partSellAmountRaw: defiMod === "cow_orders" ? amount : undefined,
        minPartLimitRaw: defiMod === "cow_orders" ? form.minOut.trim() : undefined,
        numParts: defiMod === "cow_orders" ? Number(form.parts) : undefined,
        frequencySeconds: defiMod === "cow_orders" ? Number(form.freq) : undefined,
        orderHashHex: defiMod === "cow_orders" && defiAction === "cancel_order" ? target : undefined,
        ensName: defiMod === "ens" ? form.ens.trim() : undefined,
        ensResolver: defiMod === "ens" ? target || undefined : undefined,
        ensTargetAddress: defiMod === "ens" && defiAction === "set_addr" ? tokenA : undefined,
        ensTextKey: defiMod === "ens" && defiAction === "set_text" ? tokenA : undefined,
        ensTextValue: defiMod === "ens" && defiAction === "set_text" ? tokenB : undefined,
        simulate: canRunTor && !safe,
        populateLiveParams: canRunTor && !safe,
      });
      if (plan.tx && plan.clearSignPreview) {
        setReview({ kind: "eoa", tx: plan.tx, preview: plan.clearSignPreview });
      } else if (plan.safeTx && plan.safePreview) {
        setReview({ kind: "safe", safeTx: plan.safeTx, safePreview: plan.safePreview });
      }
    });

  const activeDefiSpec = DEFI_MODULES[defiMod];

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <SegmentedControl<SubSection>
          ariaLabel="Signer & DeFi tools"
          value={section}
          onChange={setSection}
          options={[
            { value: "allowances", label: "Allowances" },
            { value: "safe", label: "Safe Vault" },
            { value: "defi", label: "Local DeFi" },
          ]}
        />
        <StatusPill tone={isMainnetChainId(activeChainId) ? "amber" : "green"}>
          {isMainnetChainId(activeChainId)
            ? `Mainnet (${activeChainId}) · Opt-in per tx`
            : `Test network (${activeChainId}) · Broadcast ready`}
        </StatusPill>
      </div>

      {!canRunTor && (
        <AlertBanner tone="warn" title="Tor required for live reads & broadcasts">
          Live allowance scans, Safe state reads, simulation, and broadcasts require Tor routing (or Local test chain).
        </AlertBanner>
      )}

      {outcome && (
        <AlertBanner tone={OUTCOME_META[outcome.status].tone} title={OUTCOME_META[outcome.status].title}>
          <div className="space-y-1.5">
            <p>{outcome.summary} ({outcome.viaTor ? "via Tor" : "local test chain"}).</p>
            <div className="flex items-center gap-2">
              <code className="font-mono-cloak text-[11.5px]">{shortShieldedAddress(outcome.txHash)}</code>
              <CopyButton
                value={outcome.txHash}
                label="Copy hash"
                size="sm"
                onCopy={() => onCopyText(outcome.txHash, "Transaction hash", false)}
              />
            </div>
          </div>
        </AlertBanner>
      )}

      {act.error && <AlertBanner tone="err" role="alert">{act.error}</AlertBanner>}

      {section === "allowances" && (
        <div className="space-y-4">
          {proposals.length > 0 && (
            <SectionCard
              title="Pending Agent Proposals"
              subtitle="Review queued agent transactions in Clear-Signing or dismiss them."
            >
              <ul className="divide-y divide-hairline">
                {proposals.map((p) => (
                  <li key={p.proposalId} className="flex flex-wrap items-center justify-between gap-2 py-2.5">
                    <div className="min-w-0 flex-1">
                      <p className="text-[13px] font-medium truncate">
                        {p.summary || `${p.kind} on Chain ${p.chainId}`}
                      </p>
                      <p className="text-[11.5px] text-sec font-mono-cloak truncate">
                        {p.callerLabel || "Connected Agent"} · {shortShieldedAddress(p.targetAddress)}
                      </p>
                    </div>
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        className="cloak-btn-secondary text-[12px]"
                        disabled={act.busy}
                        onClick={() => void dismissProposal(p.proposalId)}
                      >
                        Dismiss
                      </button>
                      <button
                        type="button"
                        className="cloak-btn-primary text-[12px]"
                        disabled={act.busy}
                        onClick={() => void reviewProposal(p)}
                      >
                        Review…
                      </button>
                    </div>
                  </li>
                ))}
              </ul>
            </SectionCard>
          )}
          <SectionCard
          title="Token Allowances & Clear-Signed Revoke"
          subtitle="Scan active ERC-20 spending approvals over Tor and broadcast exact zero-allowance revokes."
          icon={<ShieldCheck aria-hidden="true" className="h-4 w-4" />}
          actions={
            <RefreshButton
              busy={act.isBusy("scan")}
              disabled={!canRunTor || act.busy}
              label="Scan Allowances"
              busyLabel="Scanning…"
              onClick={() => void scanAllowances()}
            />
          }
        >
          <div className="mb-3 grid gap-2 sm:grid-cols-[1fr_1fr_auto]">
            <input
              type="text"
              className="cloak-input font-mono-cloak text-[12px]"
              placeholder="Custom ERC-20 token (0x…)"
              value={customToken}
              onChange={(e) => setCustomToken(e.target.value)}
            />
            <input
              type="text"
              className="cloak-input font-mono-cloak text-[12px]"
              placeholder="Custom spender (0x…)"
              value={customSpender}
              onChange={(e) => setCustomSpender(e.target.value)}
            />
            <button
              type="button"
              className="cloak-btn-secondary text-[12px]"
              disabled={!canRunTor || act.busy || !customToken.trim() || !customSpender.trim()}
              onClick={scanCustomAllowancePair}
            >
              Scan Custom Pair
            </button>
          </div>
          {!allowances.length ? (
            <p className="text-[12.5px] text-sec">
              {scanned
                ? "No active ERC-20 spending approvals found for your wallet."
                : "Click Scan Allowances to inspect active CoW, Permit2, Uniswap, and Morpho approvals over Tor."}
            </p>
          ) : (
            <ul className="divide-y divide-hairline">
              {allowances.map((a) => (
                <li key={`${a.token}:${a.spender}`} className="flex flex-wrap items-center justify-between gap-2 py-2.5">
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="text-[13px] font-medium truncate">{a.spenderLabel}</span>
                      {a.isUnlimited && <StatusPill tone="red">Unlimited</StatusPill>}
                    </div>
                    <p className="text-[11.5px] text-sec tabular-nums">{a.allowanceFormatted}</p>
                  </div>
                  <button
                    type="button"
                    className="cloak-btn-primary text-[12px]"
                    disabled={!canRunTor || !canSend || act.busy}
                    onClick={() => void prepareRevoke(a)}
                  >
                    Revoke Access…
                  </button>
                </li>
              ))}
            </ul>
          )}
        </SectionCard>
        </div>
      )}

      {section === "safe" && (
        <SectionCard
          title="Gnosis Safe v1.4.1 Vault"
          subtitle="MultiSendCallOnly batches (zero inner delegatecall), exact-amount approvals, and per-spender Zodiac daily caps."
          icon={<Vault aria-hidden="true" className="h-4 w-4" />}
        >
          <div className="space-y-3">
            <div className="flex flex-wrap gap-2">
              <input
                type="text"
                className="cloak-input font-mono-cloak flex-1 min-w-[220px]"
                placeholder="Safe address (0x…)"
                value={safeAddress}
                onChange={(e) => setSafeAddress(e.target.value)}
              />
              <button
                type="button"
                className="cloak-btn-secondary"
                disabled={!canRunTor || !safeAddr || act.busy}
                onClick={() => void inspectSafe()}
              >
                {act.isBusy("safe") ? "Loading…" : "Inspect Safe"}
              </button>
            </div>
            <label className="flex items-center gap-2 text-[12.5px] cursor-pointer">
              <input
                type="checkbox"
                checked={safeUseMode}
                disabled={!safeAddr}
                onChange={(e) => setSafeUseMode(e.target.checked)}
              />
              <span>Route Local DeFi plans through this Safe (atomic MultiSendCallOnly batching)</span>
            </label>
            {safeState && (
              <SubtlePanel className="space-y-1 text-[12px]">
                <p>
                  <strong>Nonce:</strong> {safeState.nonce} · <strong>Threshold:</strong> {safeState.threshold} of{" "}
                  {safeState.owners.length}
                </p>
                {safeState.owners.map((o, i) => (
                  <p key={o} className="font-mono-cloak text-sec break-all">Owner {i + 1}: {o}</p>
                ))}
              </SubtlePanel>
            )}
          </div>
        </SectionCard>
      )}

      {section === "defi" && (
        <SectionCard
          title="Native Local DeFi Modules"
          subtitle="Zero webview, zero mkcert — every action goes through ERC-7730 Clear-Signing and Ambire mutation lock."
        >
          <div className="space-y-3">
            <SegmentedControl<DefiModuleKey>
              ariaLabel="DeFi module"
              value={defiMod}
              onChange={(m) => {
                setDefiMod(m);
                setDefiState(null);
                setDefiAction(DEFI_MODULES[m].actions[0][0]);
              }}
              options={(Object.keys(DEFI_MODULES) as DefiModuleKey[]).map((value) => ({
                value,
                label: DEFI_MODULES[value].label,
              }))}
            />

            <div className="grid gap-2 sm:grid-cols-2">
              <select className="cloak-input" value={defiAction} onChange={(e) => setDefiAction(e.target.value)}>
                {activeDefiSpec.actions.map(([val, label]) => (
                  <option key={val} value={val}>{label}</option>
                ))}
              </select>
              {activeDefiSpec.fields
                .filter((field) => !field.show || field.show(defiAction))
                .map((field) => (
                  <input
                    key={`${defiMod}:${defiAction}:${field.key}:${field.placeholder}`}
                    className={`cloak-input${field.mono ? " font-mono-cloak" : ""}`}
                    placeholder={field.placeholder}
                    value={form[field.key]}
                    onChange={(e) => setForm((prev) => ({ ...prev, [field.key]: e.target.value }))}
                  />
                ))}
            </div>

            {defiBlockedReason && (
              <AlertBanner tone="warn" title="Module unavailable on current setup">
                {defiBlockedReason}
              </AlertBanner>
            )}

            <div className="flex flex-wrap items-center justify-between gap-2">
              <button type="button" className="cloak-btn-secondary" disabled={!canRunTor || act.busy} onClick={() => void readDefi()}>
                {act.isBusy("defi-read") ? "Checking…" : "Check Live State"}
              </button>
              <button type="button" className="cloak-btn-primary" disabled={act.busy || defiBlockedReason !== null} onClick={() => void buildDefi()}>
                {act.isBusy("defi-build") ? "Building…" : "Review Clear-Sign Plan…"}
              </button>
            </div>

            {defiState && (
              <SubtlePanel className="space-y-1 text-[12px]">
                <p className="font-medium text-ink">{defiState.summary}</p>
                <KvList
                  className="space-y-1 text-[12px]"
                  rows={defiState.fields.map((f) => ({ label: f.label, value: f.value, mono: true }))}
                />
              </SubtlePanel>
            )}
          </div>
        </SectionCard>
      )}

      {review && (
        <ClearSignReviewModal
          open
          chainId={review.kind === "safe" ? review.safeTx.chainId : review.tx.chainId}
          nonce={review.kind === "safe" ? review.safeTx.nonce : review.tx.nonce}
          preview={review.kind === "safe" ? review.safePreview : review.preview}
          isOffline={transportMode === "offline"}
          isSafeMode={review.kind === "safe"}
          policyNotice={review.kind === "safe" ? (review.safePreview.policyDecision?.reason ?? null) : null}
          onCopy={(t, l) => onCopyText(t, l, false)}
          onClose={() => setReview(null)}
          onConfirm={async ({ allowMainnet, riskAcknowledged, signerMode, usbDevice }) => {
            if (signerMode === "usb_hardware") {
              if (!usbDevice || !usbDevice.versionAllowed) {
                throw new Error("Connect an allowed USB Ledger or Trezor device first.");
              }
              if (!usbDevice.deviceAddress) {
                throw new Error(
                  "Unlock your USB device and open the Ethereum app so Cloak can verify its hardware signer address.",
                );
              }
              const hw = await shieldedWalletIpc.hardwareSignTx({
                vendor: usbDevice.vendor,
                model: usbDevice.model,
                transport: usbDevice.transport,
                firmwareVersion: usbDevice.firmwareVersion ?? "",
                appVersion: usbDevice.appVersion,
                accountIndex: 0,
                deviceAddress: usbDevice.deviceAddress,
                binding: review.kind === "safe" ? review.safePreview.binding : review.preview.binding,
                ...(review.kind === "safe" ? { safeTx: review.safeTx } : { tx: review.tx }),
                deviceId: usbDevice.deviceId,
                executeOverUsb: true,
              });
              if (!hw.signatureVerified || !hw.signatureHex || !hw.verifiedSigner) {
                throw new Error("USB device did not return a verified signature.");
              }
              const res =
                review.kind === "safe"
                  ? await shieldedWalletIpc.safeTxExecute({
                      safeTx: review.safeTx,
                      binding: review.safePreview.binding,
                      signatures: [{ kind: "eoa", signer: hw.verifiedSigner, signatureHex: hw.signatureHex }],
                      allowMainnet,
                      riskAcknowledged,
                    })
                  : await (review.kind === "revoke"
                      ? shieldedWalletIpc.allowanceRevokeBroadcast
                      : shieldedWalletIpc.eip1559SignAndBroadcast)({
                      tx: review.tx,
                      binding: review.preview.binding,
                      allowMainnet,
                      riskAcknowledged,
                      hardwareSignatureHex: hw.signatureHex,
                      hardwareSignerAddress: hw.verifiedSigner,
                    });
              setOutcome({ status: res.status, summary: res.actionSummary, txHash: res.txHash, viaTor: res.routedViaTor });
              onAnnounce(`${review.kind === "safe" ? "Safe transaction" : "Transaction"} ${res.status}`);
              if (review.proposalId) {
                await shieldedWalletIpc.agentWalletProposalUpdate({ proposalId: review.proposalId, status: "executed" });
                await refreshProposals();
              }
              if (review.kind === "revoke" && res.status === "confirmed") {
                void scanAllowances();
              }
              return;
            }
            const res =
              review.kind === "safe"
                ? await shieldedWalletIpc.safeTxExecute({
                    safeTx: review.safeTx,
                    binding: review.safePreview.binding,
                    signatures: [{ kind: "local_wallet" }],
                    allowMainnet,
                    riskAcknowledged,
                  })
                : await (review.kind === "revoke"
                    ? shieldedWalletIpc.allowanceRevokeBroadcast
                    : shieldedWalletIpc.eip1559SignAndBroadcast)({
                    tx: review.tx,
                    binding: review.preview.binding,
                    allowMainnet,
                    riskAcknowledged,
                  });
            setOutcome({ status: res.status, summary: res.actionSummary, txHash: res.txHash, viaTor: res.routedViaTor });
            onAnnounce(`${review.kind === "safe" ? "Safe transaction" : "Transaction"} ${res.status}`);
            if (review.proposalId) {
              await shieldedWalletIpc.agentWalletProposalUpdate({ proposalId: review.proposalId, status: "executed" });
              await refreshProposals();
            }
            if (review.kind === "revoke" && res.status === "confirmed") {
              void scanAllowances();
            }
          }}
        />
      )}
    </div>
  );
}
