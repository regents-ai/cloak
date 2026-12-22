import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import {
  ArrowDownLeft,
  ArrowUpRight,
  Building2,
  CheckCircle2,
  KeyRound,
  Link2,
  Loader2,
  RefreshCw,
  Search,
  Send,
  ShieldCheck,
  Trash2,
  Unlink,
} from "lucide-react";
import { Modal, SegmentedControl } from "../components/Controls";
import { OutsideLink } from "../components/Feedback";
import { IntegrationLogo } from "../components/ProviderLogos";
import {
  AlertBanner,
  ConfirmActionBar,
  CopyButton,
  CopyableField,
  FormRow,
  KvList,
  MetricStrip,
  SectionCard,
  SubtlePanel,
  TechnicalErrorBanner,
} from "../components/primitives";
import { errText, formatDateTime } from "../lib/format";
import {
  MONERIUM_ACCOUNT_OPTIONS,
  MONERIUM_CHAIN_OPTIONS,
  MONERIUM_RECIPIENT_KIND_OPTIONS,
  MoneriumAsyncGuard,
  computeVirtualWindow,
  evaluateMoneriumReviewGate,
  formatEurCents,
  formatIbanDisplay,
  parseEurToCents,
  validateAndNormalizeIban,
  validateCounterpartDetails,
  type MoneriumAccountKind,
  type MoneriumChain,
  type MoneriumEnvironment,
  type MoneriumOAuthStartDto,
  type MoneriumOrderDraftDto,
  type MoneriumOrderDto,
  type MoneriumOrderIntentDto,
  type MoneriumPreparedOrderDto,
  type MoneriumRecipientKind,
  type MoneriumSiweChallengeDto,
  type MoneriumStatusDto,
} from "../lib/monerium";
import { moneriumIpc } from "../lib/moneriumIpc";
import type { CloakPlatform } from "../lib/platform";

type MoneriumTab = "overview" | "send" | "activity";

const ENV_OPTIONS: Array<{ value: MoneriumEnvironment; label: string }> = [
  { value: "sandbox", label: "Sandbox" },
  { value: "production", label: "Production (Live EUR)" },
];

const TAB_OPTIONS: Array<{ value: MoneriumTab; label: string }> = [
  { value: "overview", label: "Overview & IBAN" },
  { value: "send", label: "Send SEPA" },
  { value: "activity", label: "Activity" },
];

const ORDER_ROW_HEIGHT = 76;
const ORDER_VIEWPORT_HEIGHT = 380;

function VirtualOrderList({ orders }: { orders: MoneriumOrderDto[] }) {
  const [scrollTop, setScrollTop] = useState(0);
  const windowRange = useMemo(
    () =>
      computeVirtualWindow(
        orders.length,
        ORDER_ROW_HEIGHT,
        ORDER_VIEWPORT_HEIGHT,
        scrollTop,
        4,
      ),
    [orders.length, scrollTop],
  );
  const visible = orders.slice(windowRange.startIndex, windowRange.endIndex);

  return (
    <div
      role="list"
      aria-label="Monerium SEPA and EURe orders"
      onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
      className="overflow-y-auto rounded-[8px] border border-hairline bg-subtle"
      style={{ maxHeight: ORDER_VIEWPORT_HEIGHT }}
    >
      <div style={{ paddingTop: windowRange.topPaddingPx, paddingBottom: windowRange.bottomPaddingPx }}>
        {visible.map((order) => {
          const isIncoming = order.kind === "issue";
          const counterpart = order.counterpart?.details.name
            ?? order.counterpart?.identifier.iban
            ?? order.address;
          return (
            <div
              key={order.id}
              role="listitem"
              style={{ minHeight: ORDER_ROW_HEIGHT }}
              className="flex flex-wrap items-center justify-between gap-2 border-b border-hairline px-3 py-2.5 last:border-b-0"
            >
              <div className="flex min-w-0 flex-1 items-start gap-2.5">
                <span className="mt-0.5 shrink-0 text-sec">
                  {isIncoming ? (
                    <ArrowDownLeft aria-hidden="true" className="h-4 w-4 text-ok" />
                  ) : (
                    <ArrowUpRight aria-hidden="true" className="h-4 w-4 text-info" />
                  )}
                </span>
                <div className="min-w-0 flex-1 space-y-0.5">
                  <p className="truncate text-[12.5px] font-medium text-ink select-text">
                    {isIncoming ? "SEPA Instant → EURe" : "EURe → SEPA Instant"} · {counterpart}
                  </p>
                  <p className="truncate font-mono-cloak text-[11px] text-sec select-text">
                    {order.chain} · {order.state}
                    {order.memo ? ` · ${order.memo}` : ""}
                  </p>
                </div>
              </div>
              <div className="shrink-0 text-right">
                <p className="font-mono-cloak text-[12.5px] font-semibold tabular-nums select-text">
                  {isIncoming ? "+" : "-"}€{order.amount}
                </p>
                <p className="text-[10.5px] text-muted select-text">
                  {order.placedAt ? formatDateTime(order.placedAt) : order.id.slice(0, 10)}
                </p>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function MoneriumView({
  isVisible,
  platform,
  onOpenGeneral,
  onSwitchRail,
  onAnnounce,
}: {
  isVisible: boolean;
  platform: CloakPlatform;
  onOpenGeneral: () => void;
  onSwitchRail?: (rail: "evm" | "zcash" | "monerium") => void;
  onAnnounce: (msg: string) => void;
}) {
  const guardRef = useRef(new MoneriumAsyncGuard());
  const mountedRef = useRef(true);
  const reconciledRef = useRef(false);
  const preferTorRef = useRef(true);
  const prefilledClientEnvRef = useRef<MoneriumEnvironment | null>(null);
  const prefilledAddrRef = useRef(false);

  const [env, setEnv] = useState<MoneriumEnvironment>("sandbox");
  const [preferTor, setPreferTor] = useState(true);
  const [tab, setTab] = useState<MoneriumTab>("overview");
  const [status, setStatus] = useState<MoneriumStatusDto | null>(null);
  const productionOptedIn = Boolean(env === "production" && status?.productionUnlocked);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // OAuth PKCE modal state
  const [oauthOpen, setOauthOpen] = useState(false);
  const [oauthClientId, setOauthClientId] = useState("");
  const [oauthEmail, setOauthEmail] = useState("");
  const [oauthSkipKyc, setOauthSkipKyc] = useState(true);
  const [oauthStarted, setOauthStarted] = useState<MoneriumOAuthStartDto | null>(null);
  const [oauthManualCode, setOauthManualCode] = useState("");

  // SIWE address link modal state
  const [siweOpen, setSiweOpen] = useState(false);
  const [siweChain, setSiweChain] = useState<MoneriumChain>("gnosis");
  const [siweAddress, setSiweAddress] = useState("");
  const [siweChallenge, setSiweChallenge] = useState<MoneriumSiweChallengeDto | null>(null);
  const [siweSignature, setSiweSignature] = useState("");

  // Daily EUR limit form
  const [dailyLimitInput, setDailyLimitInput] = useState("");

  // Send SEPA order form
  const [sendChain, setSendChain] = useState<MoneriumChain>("gnosis");
  const [accountKind, setAccountKind] = useState<MoneriumAccountKind>("selfCustodyEoa");
  const [recipientKind, setRecipientKind] = useState<MoneriumRecipientKind>("company");
  const [recipientCountry, setRecipientCountry] = useState("");
  const [sourceAddress, setSourceAddress] = useState("");
  const [recipientName, setRecipientName] = useState("");
  const [recipientIban, setRecipientIban] = useState("");
  const [amountEur, setAmountEur] = useState("");
  const [memo, setMemo] = useState("");
  const [activeDraftId, setActiveDraftId] = useState<string | null>(null);

  // ERC-7730 Clear-Sign review modal state
  const [prepared, setPrepared] = useState<MoneriumPreparedOrderDto | null>(null);
  const [reviewSig, setReviewSig] = useState("");
  const [reviewRiskAck, setReviewRiskAck] = useState(false);

  // Activity filter
  const [orderSearch, setOrderSearch] = useState("");

  const ibanInputId = useId();
  const amountInputId = useId();
  const recipientInputId = useId();
  const sourceInputId = useId();
  const memoInputId = useId();
  const limitInputId = useId();

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      guardRef.current.bumpGeneration();
    };
  }, []);

  const loadStatus = useCallback(
    async (targetEnv: MoneriumEnvironment, useTor: boolean) => {
      const token = guardRef.current.bumpRevision();
      try {
        const next = await moneriumIpc.status(targetEnv, useTor);
        if (!mountedRef.current || !guardRef.current.isExact(token)) return;
        setStatus(next);
        setError(null);
        if (typeof next.useTor === "boolean") {
          preferTorRef.current = next.useTor;
          setPreferTor(next.useTor);
        }
        if (prefilledClientEnvRef.current !== targetEnv && next.configuredClientId) {
          prefilledClientEnvRef.current = targetEnv;
          const cid = next.configuredClientId;
          setOauthClientId((cur) => cur || cid);
        }
        const fallbackAddr = next.activeWalletAddress || next.journal.ibans[0]?.address;
        if (!prefilledAddrRef.current && fallbackAddr) {
          prefilledAddrRef.current = true;
          setSourceAddress((cur) => cur || fallbackAddr);
          setSiweAddress((cur) => cur || fallbackAddr);
        }
      } catch (err) {
        if (!mountedRef.current || !guardRef.current.isExact(token)) return;
        setError(errText(err));
      }
    },
    [],
  );

  // Lifecycle: pause polling/auto-sync when hidden; reconcile once on first mount
  useEffect(() => {
    if (!isVisible) {
      guardRef.current.bumpGeneration();
      return;
    }
    const token = guardRef.current.bumpGeneration();
    const run = async () => {
      if (!reconciledRef.current) {
        reconciledRef.current = true;
        try {
          const rec = await moneriumIpc.reconcileStartup(env);
          if (mountedRef.current && guardRef.current.isSameGeneration(token) && rec.reconciledCount > 0) {
            setNotice(
              `Marked ${rec.reconciledCount} interrupted SEPA order(s) for reconciliation so nothing sends twice.`,
            );
          }
        } catch {
          // Non-fatal; status refresh below surfaces storage posture
        }
      }
      if (mountedRef.current && guardRef.current.isSameGeneration(token)) {
        await loadStatus(env, preferTorRef.current);
      }
    };
    void run();
  }, [isVisible, env, loadStatus]);

  // Poll status softly only while visible and awaiting loopback OAuth completion
  useEffect(() => {
    if (!isVisible || !status?.session.hasPendingOauth) return;
    const id = window.setInterval(() => {
      void loadStatus(env, preferTorRef.current);
    }, 3000);
    return () => window.clearInterval(id);
  }, [isVisible, status?.session.hasPendingOauth, env, loadStatus]);

  const handleSwitchEnvironment = (nextEnv: MoneriumEnvironment) => {
    guardRef.current.bumpGeneration();
    prefilledClientEnvRef.current = null;
    setEnv(nextEnv);
    setStatus(null);
    if (nextEnv === "sandbox") {
      void moneriumIpc.lockProduction().catch(() => {});
    }
    setPrepared(null);
    setOauthStarted(null);
    setOauthClientId("");
    setSiweChallenge(null);
    setNotice(null);
    setError(null);
  };

  const runAction = async (
    label: string,
    fn: () => Promise<void>,
    overrideTor?: boolean,
  ) => {
    const token = guardRef.current.bumpRevision();
    setBusy(true);
    setError(null);
    try {
      await fn();
      if (!mountedRef.current || !guardRef.current.isSameGeneration(token)) return;
      await loadStatus(env, overrideTor ?? preferTorRef.current);
      onAnnounce(label);
    } catch (err) {
      if (!mountedRef.current || !guardRef.current.isSameGeneration(token)) return;
      setError(errText(err));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleStartOAuth = () =>
    void runAction("Monerium OAuth browser flow started", async () => {
      const started = await moneriumIpc.startOAuth({
        environment: env,
        viaTor: preferTor,
        clientId: oauthClientId.trim() || undefined,
        email: oauthEmail.trim() || undefined,
        skipKycSandbox: env === "sandbox" ? oauthSkipKyc : false,
      });
      setOauthStarted(started);
      setNotice("Finish sign-in in your browser; Cloak listens on 127.0.0.1:47814.");
    });

  const handleCompleteOAuthManual = () => {
    if (!oauthStarted || !oauthManualCode.trim()) return;
    void runAction("Monerium OAuth session linked", async () => {
      await moneriumIpc.completeOAuth({
        environment: env,
        viaTor: preferTor,
        state: oauthStarted.state,
        code: oauthManualCode.trim(),
      });
      setOauthOpen(false);
      setOauthStarted(null);
      setOauthManualCode("");
      setNotice("Monerium session sealed in your OS credential store.");
    });
  };

  const handleDisconnect = () =>
    void runAction("Monerium session disconnected", async () => {
      await moneriumIpc.disconnect(env);
      setNotice("Local Monerium OAuth tokens removed.");
    });

  const handleSync = () =>
    void runAction("Monerium IBAN and EURe balances synced", async () => {
      await moneriumIpc.sync({
        environment: env,
        viaTor: preferTor,
        fallbackAddress: sourceAddress.trim() || undefined,
      });
      setNotice("Synced Monerium IBANs, EURe balances, and SEPA orders.");
    });

  const handleBuildSiwe = () =>
    void runAction("Built EIP-4361 SIWE linking challenge", async () => {
      const challenge = await moneriumIpc.buildSiweLink({
        environment: env,
        chain: siweChain,
        address: siweAddress.trim(),
      });
      setSiweChallenge(challenge);
    });

  const handleLinkAddress = () => {
    const profileId = status?.session.defaultProfile ?? "";
    if (!profileId || !siweAddress.trim() || !siweSignature.trim()) return;
    void runAction("Linked wallet address to Monerium", async () => {
      await moneriumIpc.linkAddress({
        environment: env,
        viaTor: preferTor,
        profileId,
        chain: siweChain,
        address: siweAddress.trim(),
        signature: siweSignature.trim(),
      });
      setSiweOpen(false);
      setSiweChallenge(null);
      setSiweSignature("");
      setSourceAddress(siweAddress.trim());
      setNotice("Address linked. You can now provision a dedicated SEPA IBAN.");
    });
  };

  const handleToggleTor = (nextTor: boolean) =>
    void runAction(
      nextTor ? "Monerium routed over Tor" : "Monerium set to Direct HTTPS",
      async () => {
        await moneriumIpc.setUseTor(nextTor);
        preferTorRef.current = nextTor;
        setPreferTor(nextTor);
        setNotice(
          nextTor
            ? "Monerium traffic routes over Tor."
            : "Monerium set to Direct HTTPS (shielded pools still require Tor).",
        );
      },
      nextTor,
    );

  const handleSaveClientId = () =>
    void runAction("Saved Monerium OAuth Client ID", async () => {
      await moneriumIpc.saveClientId(env, oauthClientId.trim() || undefined);
      setNotice("Saved Monerium OAuth Client ID.");
    });

  const handleSignAndLinkWallet = () => {
    const profileId = status?.session.defaultProfile ?? "";
    const addr = siweAddress.trim() || status?.activeWalletAddress || "";
    if (!profileId || !addr) return;
    void runAction("Signed & linked Cloak Wallet to Monerium", async () => {
      await moneriumIpc.signAndLinkAddress({
        environment: env,
        profileId,
        chain: siweChain,
        address: addr,
      });
      setSiweOpen(false);
      setSiweChallenge(null);
      setSiweSignature("");
      setSourceAddress(addr);
      setNotice("Signed with Cloak Wallet and linked address to Monerium.");
    });
  };

  const handleMoveIban = (iban: string) => {
    const targetAddr = sourceAddress.trim() || status?.activeWalletAddress || "";
    if (!targetAddr) {
      setError("Enter or open a linked 0x address before moving your IBAN.");
      return;
    }
    void runAction("Moved dedicated SEPA IBAN", async () => {
      await moneriumIpc.moveIban({
        environment: env,
        iban,
        chain: sendChain,
        address: targetAddr,
      });
      setNotice(`Moved dedicated IBAN to ${sendChain}.`);
    });
  };

  const handleProvisionIban = () => {
    const targetAddr = sourceAddress.trim() || siweAddress.trim();
    if (!targetAddr) {
      setError("Link or enter an EVM address first to provision a dedicated IBAN.");
      return;
    }
    void runAction("Requested dedicated SEPA IBAN", async () => {
      await moneriumIpc.provisionIban({
        environment: env,
        viaTor: preferTor,
        chain: sendChain,
        address: targetAddr,
      });
      setNotice("SEPA IBAN provisioning requested. Sync shortly to check status.");
    });
  };

  const handleUpdateDailyLimit = () => {
    const cents = parseEurToCents(dailyLimitInput);
    if (cents === null) {
      setError("Enter a positive EUR daily limit (for example 2500.00).");
      return;
    }
    void runAction("Updated Monerium daily EUR cap", async () => {
      await moneriumIpc.updateDailyLimit(env, dailyLimitInput.trim());
      setDailyLimitInput("");
      setNotice("Updated durable daily EUR outflow limit.");
    });
  };

  const applyDraftToForm = (draft: MoneriumOrderDraftDto) => {
    setSendChain(draft.chain);
    setAccountKind(draft.accountKind);
    setRecipientKind(draft.recipientKind ?? "company");
    setRecipientCountry(draft.recipientCountry ?? "");
    setSourceAddress(draft.sourceAddress);
    setRecipientName(draft.recipientName);
    setRecipientIban(formatIbanDisplay(draft.recipientIban));
    setAmountEur(draft.preview.amountEurDecimal);
    setMemo(draft.memo ?? "");
    setActiveDraftId(draft.draftId);
    setTab("send");
    setNotice(`Loaded agent draft from ${draft.proposedBy}. Verify every field before signing.`);
  };

  const handlePrepareOrder = () => {
    const normalizedIban = validateAndNormalizeIban(recipientIban);
    if (!normalizedIban) {
      setError("Recipient IBAN failed ISO 13616 MOD-97 check.");
      return;
    }
    const detailsErr = validateCounterpartDetails(
      recipientKind,
      recipientName,
      recipientCountry,
      normalizedIban,
    );
    if (detailsErr) {
      setError(detailsErr);
      return;
    }
    if (parseEurToCents(amountEur) === null) {
      setError("Enter a positive EUR amount with up to two decimal places.");
      return;
    }
    void runAction("Prepared ERC-7730 clear-sign preview", async () => {
      const next = await moneriumIpc.prepareOrder({
        environment: env,
        viaTor: preferTor,
        chain: sendChain,
        accountKind,
        sourceAddress: sourceAddress.trim(),
        recipientName: recipientName.trim(),
        recipientKind,
        recipientCountry: recipientCountry.trim().toUpperCase() || undefined,
        recipientIban: normalizedIban,
        amountEur: amountEur.trim(),
        memo: memo.trim() || undefined,
        sourceDraftId: activeDraftId ?? undefined,
      });
      setPrepared(next);
      setReviewSig("");
      setReviewRiskAck(false);
    });
  };

  const activeWalletMatches = useCallback(
    (addr: string) =>
      Boolean(
        status?.activeWalletAddress
          && (!addr.trim()
            || addr.trim().toLowerCase() === status.activeWalletAddress.toLowerCase()),
      ),
    [status?.activeWalletAddress],
  );

  const useWalletForReview = Boolean(
    prepared
      && prepared.intent.accountKind === "selfCustodyEoa"
      && activeWalletMatches(prepared.intent.sourceAddress)
      && !reviewSig.trim(),
  );

  const handleExecuteOrder = () => {
    if (!prepared) return;
    const gate = evaluateMoneriumReviewGate({
      environment: prepared.intent.environment,
      productionOptedIn,
      requiresRiskAck: prepared.intent.preview.requiresRiskAck,
      riskAcknowledged: reviewRiskAck,
      signatureHex: reviewSig,
      useCloakWallet: useWalletForReview,
    });
    if (!gate.canAuthorize) {
      setError(gate.blockingReason ?? "Review requirements are incomplete.");
      return;
    }
    void runAction("SEPA wire authorized and submitted", async () => {
      if (useWalletForReview) {
        await moneriumIpc.signAndExecuteOrder({
          environment: prepared.intent.environment,
          intentId: prepared.intent.intentId,
          riskAcknowledged: reviewRiskAck,
          submitRemote: true,
        });
      } else {
        await moneriumIpc.executeOrder({
          environment: prepared.intent.environment,
          viaTor: preferTor,
          intentId: prepared.intent.intentId,
          signature: reviewSig.trim(),
          riskAcknowledged: reviewRiskAck,
          submitRemote: true,
        });
      }
      setPrepared(null);
      setReviewSig("");
      setReviewRiskAck(false);
      setActiveDraftId(null);
      setNotice("SEPA Instant redemption order recorded and dispatched.");
    });
  };

  const handleDismissDraft = (draftId: string) =>
    void runAction("Dismissed agent SEPA draft", async () => {
      await moneriumIpc.dismissDraft(env, draftId);
    });

  const handleClearHistory = () =>
    void runAction("Cleared displayed Monerium activity", async () => {
      await moneriumIpc.clearHistory(env);
      setNotice("Cleared displayed order history. Durable daily EUR caps remain unchanged.");
    });

  const normalizedLiveIban = useMemo(
    () => (recipientIban.trim() ? validateAndNormalizeIban(recipientIban) : null),
    [recipientIban],
  );
  const parsedLiveCents = useMemo(
    () => (amountEur.trim() ? parseEurToCents(amountEur) : null),
    [amountEur],
  );

  const pendingDrafts = useMemo(
    () =>
      (status?.journal.drafts ?? []).filter(
        (d) => d.status === "pendingOwnerApproval" && d.environment === env,
      ),
    [status?.journal.drafts, env],
  );

  const envIntents = useMemo(
    () => (status?.journal.intents ?? []).filter((i) => i.environment === env),
    [status?.journal.intents, env],
  );

  const filteredOrders = useMemo(() => {
    const all = status?.journal.orders ?? [];
    const q = orderSearch.trim().toLowerCase();
    if (!q) return all;
    return all.filter((o) => {
      const hay = [
        o.id,
        o.chain,
        o.state,
        o.amount,
        o.address,
        o.memo ?? "",
        o.counterpart?.details.name ?? "",
        o.counterpart?.identifier.iban ?? "",
      ]
        .join(" ")
        .toLowerCase();
      return hay.includes(q);
    });
  }, [status?.journal.orders, orderSearch]);

  const totalEureCents = useMemo(
    () => (status?.journal.balances ?? []).reduce((sum, b) => sum + b.amountCents, 0),
    [status?.journal.balances],
  );

  const reviewGate = useMemo(() => {
    if (!prepared) return null;
    return evaluateMoneriumReviewGate({
      environment: prepared.intent.environment,
      productionOptedIn,
      requiresRiskAck: prepared.intent.preview.requiresRiskAck,
      riskAcknowledged: reviewRiskAck,
      signatureHex: reviewSig,
      useCloakWallet: useWalletForReview,
    });
  }, [prepared, productionOptedIn, reviewRiskAck, reviewSig, useWalletForReview]);

  const authLabel = status?.ownerAuthLabel
    ?? (platform === "linux" ? "Polkit owner check" : "Windows Hello");

  return (
    <div className="space-y-4">
      <SectionCard
        title={
          <span className="inline-flex items-center gap-2">
            <IntegrationLogo id="monerium" className="h-5 w-5 shrink-0" />
            <span>Monerium SEPA Instant ↔ EURe</span>
          </span>
        }
        subtitle="Self-custody Euro IBAN bridge for Gnosis, Base, Ethereum, Polygon, and Safe v1.4.1."
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <OutsideLink
              href="https://docs.monerium.com"
              label="Monerium API v2 docs"
              variant="inline"
              className="text-[12px]"
            />
            <button
              type="button"
              disabled={busy}
              onClick={() => void loadStatus(env, preferTor)}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              {busy ? (
                <Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
              )}
              <span>Refresh</span>
            </button>
          </div>
        }
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <SegmentedControl<MoneriumEnvironment>
            ariaLabel="Monerium environment"
            value={env}
            onChange={handleSwitchEnvironment}
            options={ENV_OPTIONS}
          />
          <SegmentedControl<MoneriumTab>
            ariaLabel="Monerium workspace section"
            value={tab}
            onChange={setTab}
            options={TAB_OPTIONS}
          />
          <label className="inline-flex cursor-pointer items-center gap-1.5 text-[12px] text-sec">
            <input
              type="checkbox"
              disabled={busy}
              checked={preferTor}
              onChange={(e) => handleToggleTor(e.target.checked)}
            />
            <span>Route via Tor</span>
          </label>
        </div>

        {env === "production" && (
          <AlertBanner
            tone="warn"
            title="Production Mainnet (Live EUR)"
            actions={
              productionOptedIn ? (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    void runAction("Locked Monerium Production", async () => {
                      await moneriumIpc.lockProduction();
                      setNotice("Production live EUR writes locked.");
                    })
                  }
                  className="cloak-btn-secondary"
                >
                  Lock Production
                </button>
              ) : (
                <button
                  type="button"
                  disabled={busy || !(status?.egress.allowed ?? true)}
                  onClick={() =>
                    void runAction("Unlocked Monerium Production", async () => {
                      await moneriumIpc.unlockProduction();
                      setNotice("Production unlocked for the current policy epoch.");
                    })
                  }
                  className="cloak-btn-primary"
                >
                  Unlock with {authLabel}
                </button>
              )
            }
          >
            <p className="text-sec">
              Production moves real SEPA Instant Euros on mainnet. Writes require this opt-in plus {authLabel}.
            </p>
          </AlertBanner>
        )}

        {status && !status.egress.allowed && (
          <AlertBanner
            tone="warn"
            title="Paused by Cloak Connections policy"
            actions={
              <button
                type="button"
                onClick={onOpenGeneral}
                className="cloak-btn-secondary"
              >
                Open Settings
              </button>
            }
          >
            <p className="text-sec">{status.egress.reason}</p>
          </AlertBanner>
        )}

        {status?.lastOauthError && (
          <AlertBanner tone="err" title="OAuth sign-in issue">
            <p className="text-sec">{status.lastOauthError}</p>
          </AlertBanner>
        )}

        {notice && (
          <AlertBanner tone="ok" role="status">
            <p className="text-sec">{notice}</p>
          </AlertBanner>
        )}

        <TechnicalErrorBanner error={error} />

        <MetricStrip
          items={[
            {
              label: "Environment",
              value: env === "sandbox" ? "Sandbox (api.monerium.dev)" : "Production (api.monerium.app)",
              sub: status?.egress.useTor ? "Routed via Tor SOCKS5h" : status?.egress.allowed ? "Direct HTTPS (pinned)" : "Paused",
            },
            {
              label: "Session",
              value: status?.session.connected
                ? "Connected (PKCE)"
                : status?.session.hasPendingOauth
                  ? "Waiting for browser"
                  : "Not connected",
              sub: status?.session.email ?? "Tokens stay in OS vault",
              tone: status?.session.connected ? "ok" : "neutral",
            },
            {
              label: "EURe Balance",
              value: formatEurCents(totalEureCents),
              sub: (() => {
                const ic = status?.journal.ibans.length ?? 0;
                const cc = status?.journal.balances.length ?? 0;
                return `${ic} ${ic === 1 ? "IBAN" : "IBANs"} · ${cc} ${cc === 1 ? "chain" : "chains"}`;
              })(),
              mono: true,
            },
            {
              label: "Daily SEPA Cap",
              value: status?.dailySpend.remainingFormatted ?? "€0.00",
              sub: `${status?.dailySpend.usedFormatted ?? "€0.00"} / ${status?.dailySpend.limitFormatted ?? "€0.00"} used`,
              mono: true,
            },
          ]}
        />
      </SectionCard>

      {tab === "overview" && (
        <div className="space-y-4">
          <SectionCard
            title="Account & Dedicated SEPA IBAN"
            subtitle="Zero-key-exposure OAuth 2.0 PKCE + EIP-4361 SIWE linking. Monerium never sees your private keys."
            actions={
              <div className="flex flex-wrap items-center gap-2">
                {status?.session.connected ? (
                  <>
                    <button
                      type="button"
                      disabled={busy || !status.egress.allowed}
                      onClick={handleSync}
                      className="cloak-btn-primary inline-flex items-center gap-1.5"
                    >
                      <RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />
                      <span>Sync IBAN &amp; EURe</span>
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => setSiweOpen(true)}
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    >
                      <Link2 aria-hidden="true" className="h-3.5 w-3.5" />
                      <span>Link Wallet (SIWE)</span>
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={handleDisconnect}
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    >
                      <Unlink aria-hidden="true" className="h-3.5 w-3.5" />
                      <span>Disconnect</span>
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    disabled={busy || !(status?.egress.allowed ?? true)}
                    onClick={() => setOauthOpen(true)}
                    className="cloak-btn-primary inline-flex items-center gap-1.5"
                  >
                    <KeyRound aria-hidden="true" className="h-3.5 w-3.5" />
                    <span>Connect Monerium ({env === "sandbox" ? "Sandbox" : "Live"})</span>
                  </button>
                )}
              </div>
            }
          >
            {status?.journal.ibans.length ? (
              <div className="space-y-2.5">
                {status.journal.ibans.map((iban) => (
                  <SubtlePanel key={`${iban.iban}-${iban.chain}`} className="space-y-2">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="min-w-0 flex-1">
                        <p className="text-[13px] font-semibold text-ink break-words select-text">
                          {iban.name || "Dedicated Monerium IBAN"}
                        </p>
                        <p className="text-[11.5px] text-sec select-text">
                          Chain: {iban.chain} · Status: {iban.state || "active"}
                          {iban.bic ? ` · BIC ${iban.bic}` : ""}
                        </p>
                      </div>
                      <div className="flex flex-wrap items-center gap-2">
                        {status?.session.connected && (
                          <button
                            type="button"
                            disabled={busy}
                            onClick={() => handleMoveIban(iban.iban)}
                            className="cloak-btn-secondary text-[11.5px]"
                          >
                            Move to {sendChain}
                          </button>
                        )}
                        {onSwitchRail && (
                          <button
                            type="button"
                            onClick={() => onSwitchRail("evm")}
                            className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[11.5px]"
                          >
                            <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />
                            <span>Shield EURe in Private Funds</span>
                          </button>
                        )}
                      </div>
                    </div>
                    <CopyableField
                      label="SEPA Instant IBAN"
                      value={iban.iban}
                      display={formatIbanDisplay(iban.iban)}
                      onAnnounce={onAnnounce}
                    />
                    <CopyableField
                      label="Linked Self-Custody / Safe Address"
                      value={iban.address}
                      onAnnounce={onAnnounce}
                    />
                  </SubtlePanel>
                ))}
              </div>
            ) : (
              <SubtlePanel className="space-y-2.5">
                <p className="text-[12.5px] text-sec select-text">
                  No dedicated SEPA IBAN synced yet. Connect Monerium with OAuth PKCE, link your
                  self-custody EVM or Safe v1.4.1 address via SIWE, then request an IBAN.
                </p>
                {status?.session.connected && (
                  <div className="flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      disabled={busy}
                      onClick={handleProvisionIban}
                      className="cloak-btn-secondary inline-flex items-center gap-1.5"
                    >
                      <Building2 aria-hidden="true" className="h-3.5 w-3.5" />
                      <span>Provision Dedicated IBAN</span>
                    </button>
                  </div>
                )}
              </SubtlePanel>
            )}

            <div className="grid gap-3 sm:grid-cols-2">
              {(status?.supportedChains ?? []).map((chain) => {
                const chainCents = (status?.journal.balances ?? [])
                  .filter((b) => b.chain === chain.chain)
                  .reduce((sum, b) => sum + b.amountCents, 0);
                return (
                  <SubtlePanel key={chain.chain} className="space-y-1">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[12.5px] font-semibold text-ink">
                        {chain.displayName} EURe
                      </span>
                      <span className="font-mono-cloak text-[12.5px] font-semibold tabular-nums select-text">
                        {formatEurCents(chainCents)}
                      </span>
                    </div>
                    <p className="font-mono-cloak text-[11px] text-sec truncate select-text">
                      Chain ID {chain.chainId} · {chain.wireChain}
                    </p>
                    {chain.eureContract && (
                      <p className="font-mono-cloak text-[10.5px] text-muted truncate select-text">
                        EURe: {chain.eureContract}
                      </p>
                    )}
                  </SubtlePanel>
                );
              })}
            </div>
          </SectionCard>

          <SectionCard
            title="Durable Daily Outflow Guard"
            subtitle="Stored separately from clearable activity history so clearing receipts never resets your daily EUR limit."
          >
            <div className="flex flex-wrap items-end gap-2">
              <FormRow
                label={`Daily EUR cap (${env})`}
                htmlFor={limitInputId}
                hint={
                  `Used today (${status?.dailySpend.utcDay ?? "UTC"}): `
                  + `${status?.dailySpend.usedFormatted ?? "€0.00"} of `
                  + `${status?.dailySpend.limitFormatted ?? "€0.00"}`
                }
                className="min-w-[200px] flex-1"
              >
                <input
                  id={limitInputId}
                  type="text"
                  inputMode="decimal"
                  value={dailyLimitInput}
                  onChange={(e) => setDailyLimitInput(e.target.value)}
                  placeholder={env === "sandbox" ? "5000.00" : "1000.00"}
                  className="cloak-input font-mono-cloak w-full"
                />
              </FormRow>
              <button
                type="button"
                disabled={busy || !dailyLimitInput.trim()}
                onClick={handleUpdateDailyLimit}
                className="cloak-btn-secondary mb-5"
              >
                Save Cap
              </button>
            </div>
            <p className="text-[11.5px] text-muted select-text">
              {status?.egress.privacyNotice}
            </p>
          </SectionCard>
        </div>
      )}

      {tab === "send" && (
        <div className="space-y-4">
          {pendingDrafts.length > 0 && (
            <SectionCard
              title={`Agent SEPA Drafts (${pendingDrafts.length})`}
              subtitle="Drafted via local cloak_monerium_draft_sepa_order MCP. Agents can never sign or submit."
            >
              <div className="space-y-2">
                {pendingDrafts.map((draft) => (
                  <SubtlePanel
                    key={draft.draftId}
                    className="flex flex-wrap items-center justify-between gap-3"
                  >
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <p className="text-[13px] font-semibold text-ink select-text">
                        {draft.preview.amountEurFormatted} → {draft.recipientName}
                      </p>
                      <p className="font-mono-cloak text-[11.5px] text-sec truncate select-text">
                        {formatIbanDisplay(draft.recipientIban)} · {draft.chain}
                      </p>
                      <p className="text-[11.5px] text-muted select-text">
                        Proposed by {draft.proposedBy}: {draft.rationale}
                      </p>
                    </div>
                    <div className="flex shrink-0 items-center gap-2">
                      <button
                        type="button"
                        onClick={() => applyDraftToForm(draft)}
                        className="cloak-btn-primary text-[12px]"
                      >
                        Review &amp; Load
                      </button>
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => handleDismissDraft(draft.draftId)}
                        className="cloak-btn-secondary text-[12px]"
                      >
                        Dismiss
                      </button>
                    </div>
                  </SubtlePanel>
                ))}
              </div>
            </SectionCard>
          )}

          <SectionCard
            title="Send EURe → SEPA Instant"
            subtitle="Validates ISO 13616 IBAN MOD-97 locally, builds Monerium placeOrderMessage, and opens ERC-7730 clear-sign review."
          >
            <div className="space-y-3">
              <div className="grid gap-3 sm:grid-cols-2">
                <FormRow label="EURe Chain">
                  <SegmentedControl<MoneriumChain>
                    ariaLabel="EURe redemption chain"
                    value={sendChain}
                    onChange={setSendChain}
                    options={MONERIUM_CHAIN_OPTIONS}
                  />
                </FormRow>
                <FormRow label="Account Type">
                  <SegmentedControl<MoneriumAccountKind>
                    ariaLabel="Account kind"
                    value={accountKind}
                    onChange={setAccountKind}
                    options={MONERIUM_ACCOUNT_OPTIONS}
                  />
                </FormRow>
              </div>

              <FormRow
                label="Source EVM / Safe v1.4.1 Address"
                htmlFor={sourceInputId}
                hint="Address holding EURe on the selected chain."
              >
                <input
                  id={sourceInputId}
                  type="text"
                  value={sourceAddress}
                  onChange={(e) => setSourceAddress(e.target.value)}
                  placeholder="0x…"
                  className="cloak-input font-mono-cloak w-full"
                />
              </FormRow>

              <div className="grid gap-3 sm:grid-cols-3">
                <FormRow label="Recipient Type">
                  <SegmentedControl<MoneriumRecipientKind>
                    ariaLabel="Recipient type"
                    value={recipientKind}
                    onChange={setRecipientKind}
                    options={MONERIUM_RECIPIENT_KIND_OPTIONS}
                  />
                </FormRow>
                <FormRow label={recipientKind === "individual" ? "Recipient First & Last Name" : "Company Name"} htmlFor={recipientInputId}>
                  <input
                    id={recipientInputId}
                    type="text"
                    value={recipientName}
                    onChange={(e) => setRecipientName(e.target.value)}
                    placeholder={recipientKind === "individual" ? "Alice Example" : "Northwind GmbH"}
                    className="cloak-input w-full"
                  />
                </FormRow>
                <FormRow label="Country (ISO-2, optional)" hint="Defaults to IBAN country">
                  <input
                    type="text"
                    maxLength={2}
                    value={recipientCountry}
                    onChange={(e) => setRecipientCountry(e.target.value.toUpperCase())}
                    placeholder="DE"
                    className="cloak-input font-mono-cloak w-full"
                  />
                </FormRow>
              </div>
              <FormRow
                label="Amount (EUR)"
                htmlFor={amountInputId}
                hint={
                  parsedLiveCents !== null
                    ? `Exact integer cents: ${formatEurCents(parsedLiveCents)}`
                    : "Up to 2 decimal places (exact cents, no floats)"
                }
              >
                <input
                  id={amountInputId}
                  type="text"
                  inputMode="decimal"
                  value={amountEur}
                  onChange={(e) => setAmountEur(e.target.value)}
                  placeholder="125.50"
                  className="cloak-input font-mono-cloak w-full"
                />
              </FormRow>

              <FormRow
                label="Recipient SEPA IBAN"
                htmlFor={ibanInputId}
                hint={
                  normalizedLiveIban
                    ? `Valid ISO 13616 IBAN: ${formatIbanDisplay(normalizedLiveIban)}`
                    : recipientIban.trim()
                      ? "Checking ISO 13616 MOD-97 checksum…"
                      : "Example: DE89 3704 0044 0532 0130 00"
                }
              >
                <input
                  id={ibanInputId}
                  type="text"
                  value={recipientIban}
                  onChange={(e) => setRecipientIban(e.target.value)}
                  placeholder="DE89 3704 0044 0532 0130 00"
                  className="cloak-input font-mono-cloak w-full"
                />
              </FormRow>

              <FormRow label="SEPA Reference / Memo (optional)" htmlFor={memoInputId}>
                <input
                  id={memoInputId}
                  type="text"
                  maxLength={140}
                  value={memo}
                  onChange={(e) => setMemo(e.target.value)}
                  placeholder="Invoice #2026-04"
                  className="cloak-input w-full"
                />
              </FormRow>

              <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
                <button
                  type="button"
                  disabled={
                    busy
                    || !sourceAddress.trim()
                    || !recipientName.trim()
                    || !normalizedLiveIban
                    || parsedLiveCents === null
                  }
                  onClick={handlePrepareOrder}
                  className="cloak-btn-primary inline-flex items-center gap-1.5"
                >
                  <Send aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Review Clear-Sign Preview</span>
                </button>
              </div>
            </div>
          </SectionCard>
        </div>
      )}

      {tab === "activity" && (
        <div className="space-y-4">
          {envIntents.length > 0 && (
            <SectionCard
              title="Pre-Broadcast Order Journal"
              subtitle="Durable local intent states prevent duplicate SEPA transfers across restarts."
            >
              <div className="space-y-2">
                {envIntents.map((intent: MoneriumOrderIntentDto) => (
                  <SubtlePanel
                    key={intent.intentId}
                    className="flex flex-wrap items-center justify-between gap-2"
                  >
                    <div className="min-w-0 flex-1 space-y-0.5">
                      <p className="text-[12.5px] font-semibold text-ink break-words select-text">
                        {formatEurCents(intent.amountCents)} → {intent.recipientName}
                      </p>
                      <p className="font-mono-cloak text-[11px] text-sec truncate select-text">
                        {formatIbanDisplay(intent.recipientIban)} · {intent.chain} · {intent.phase}
                      </p>
                      {intent.errorMessage && (
                        <p className="text-[11px] text-err select-text">{intent.errorMessage}</p>
                      )}
                    </div>
                    <span className="font-mono-cloak text-[11px] text-muted select-text">
                      {intent.moneriumOrderId ?? intent.intentId.slice(0, 8)}
                    </span>
                  </SubtlePanel>
                ))}
              </div>
            </SectionCard>
          )}

          <SectionCard
            title={`SEPA & EURe Orders (${status?.journal.orders.length ?? 0})`}
            subtitle="Incoming SEPA Instant EURe mints and outgoing EURe redemptions."
            actions={
              (status?.journal.orders.length ?? 0) > 0 ? (
                <button
                  type="button"
                  disabled={busy}
                  onClick={handleClearHistory}
                  className="cloak-btn-secondary inline-flex items-center gap-1.5 text-[12px]"
                >
                  <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                  <span>Clear Displayed</span>
                </button>
              ) : undefined
            }
          >
            {(status?.journal.orders.length ?? 0) > 5 && (
              <div className="relative">
                <Search
                  aria-hidden="true"
                  className="pointer-events-none absolute top-2.5 left-2.5 h-3.5 w-3.5 text-muted"
                />
                <input
                  type="search"
                  aria-label="Filter Monerium orders"
                  value={orderSearch}
                  onChange={(e) => setOrderSearch(e.target.value)}
                  placeholder="Filter by recipient, IBAN, chain, memo, or state…"
                  className="cloak-input w-full pl-8 text-[12.5px]"
                />
              </div>
            )}

            {filteredOrders.length > 0 ? (
              <VirtualOrderList orders={filteredOrders} />
            ) : (
              <SubtlePanel>
                <p className="text-[12.5px] text-sec">
                  {(status?.journal.orders.length ?? 0) === 0
                    ? "No Monerium orders synced yet."
                    : "No orders match your filter."}
                </p>
              </SubtlePanel>
            )}
          </SectionCard>
        </div>
      )}

      {/* OAuth PKCE Connect Modal */}
      <Modal
        open={oauthOpen}
        onClose={() => !busy && setOauthOpen(false)}
        title={`Connect Monerium (${env === "sandbox" ? "Sandbox" : "Production"})`}
        subtitle="OAuth 2.0 PKCE (S256). Tokens are sealed locally and never written in plaintext."
      >
        <div className="space-y-3">
          <FormRow
            label="OAuth Client ID"
            hint={
              status?.clientIdSource
                ? `Active source: ${status.clientIdSource}`
                : "Register a PKCE app in Monerium Portal or set CLOAK_MONERIUM_*_CLIENT_ID."
            }
          >
            <div className="flex flex-wrap gap-2">
              <input
                type="text"
                value={oauthClientId}
                onChange={(e) => setOauthClientId(e.target.value)}
                placeholder="Monerium OAuth UUID"
                className="cloak-input font-mono-cloak min-w-0 flex-1"
              />
              <button
                type="button"
                disabled={busy}
                onClick={handleSaveClientId}
                className="cloak-btn-secondary shrink-0"
              >
                Save
              </button>
              <OutsideLink
                href={env === "production" ? "https://monerium.app" : "https://monerium.dev"}
                label="Portal"
                variant="inline"
                className="shrink-0 self-center text-[12px]"
              />
            </div>
          </FormRow>
          <FormRow label="Email prefill (optional)">
            <input
              type="email"
              value={oauthEmail}
              onChange={(e) => setOauthEmail(e.target.value)}
              placeholder="you@example.com"
              className="cloak-input w-full"
            />
          </FormRow>
          {env === "sandbox" && (
            <label className="flex cursor-pointer items-center gap-2 text-[12.5px]">
              <input
                type="checkbox"
                checked={oauthSkipKyc}
                onChange={(e) => setOauthSkipKyc(e.target.checked)}
              />
              <span>Use Sandbox instant-KYC shortcut</span>
            </label>
          )}
          {oauthStarted && (
            <SubtlePanel className="space-y-2">
              <p className="text-[12px] text-sec select-text">
                Listening on <code className="font-mono-cloak">{oauthStarted.redirectUri}</code>.
                If your browser did not redirect back, paste the authorization code below.
              </p>
              <FormRow label="Manual authorization code (fallback)">
                <input
                  type="text"
                  value={oauthManualCode}
                  onChange={(e) => setOauthManualCode(e.target.value)}
                  placeholder="Paste ?code=… value"
                  className="cloak-input font-mono-cloak w-full"
                />
              </FormRow>
              <div className="flex justify-end">
                <button
                  type="button"
                  disabled={busy || !oauthManualCode.trim()}
                  onClick={handleCompleteOAuthManual}
                  className="cloak-btn-secondary"
                >
                  Complete with Code
                </button>
              </div>
            </SubtlePanel>
          )}
          <ConfirmActionBar
            confirmLabel="Open Monerium Sign-In"
            busyLabel="Opening…"
            busy={busy}
            onCancel={() => setOauthOpen(false)}
            onConfirm={handleStartOAuth}
          />
        </div>
      </Modal>

      {/* EIP-4361 SIWE Address Link Modal */}
      <Modal
        open={siweOpen}
        onClose={() => !busy && setSiweOpen(false)}
        title="Link Self-Custody Wallet (EIP-4361 SIWE)"
        subtitle="Sign the ownership declaration locally with your EOA or Safe v1.4.1 wallet."
      >
        <div className="space-y-3">
          <FormRow label="Chain">
            <SegmentedControl<MoneriumChain>
              ariaLabel="SIWE chain"
              value={siweChain}
              onChange={setSiweChain}
              options={MONERIUM_CHAIN_OPTIONS}
            />
          </FormRow>
          <FormRow label="Wallet Address">
            <input
              type="text"
              value={siweAddress}
              onChange={(e) => setSiweAddress(e.target.value)}
              placeholder="0x…"
              className="cloak-input font-mono-cloak w-full"
            />
          </FormRow>
          <div className="flex flex-wrap justify-end gap-2">
            {activeWalletMatches(siweAddress) && (
              <button
                type="button"
                disabled={busy || !status?.session.defaultProfile}
                onClick={handleSignAndLinkWallet}
                className="cloak-btn-primary"
              >
                Sign &amp; Link with Cloak Wallet ({authLabel})
              </button>
            )}
            <button
              type="button"
              disabled={busy || !siweAddress.trim()}
              onClick={handleBuildSiwe}
              className="cloak-btn-secondary"
            >
              Build Ownership Challenge
            </button>
          </div>
          {siweChallenge && (
            <SubtlePanel className="space-y-2">
              <CopyableField
                label="Monerium Ownership Message"
                value={siweChallenge.ownershipMessage}
                onAnnounce={onAnnounce}
              />
              <CopyableField
                label="EIP-191 Digest"
                value={siweChallenge.ownershipEip191DigestHex}
                onAnnounce={onAnnounce}
              />
              <FormRow label="Signed Ownership Signature (0x…)">
                <input
                  type="text"
                  value={siweSignature}
                  onChange={(e) => setSiweSignature(e.target.value)}
                  placeholder="0x…"
                  className="cloak-input font-mono-cloak w-full"
                />
              </FormRow>
            </SubtlePanel>
          )}
          <ConfirmActionBar
            confirmLabel={`Link Address (${authLabel})`}
            busyLabel="Linking…"
            busy={busy}
            disabled={!siweChallenge || !siweSignature.trim() || !status?.session.defaultProfile}
            onCancel={() => setSiweOpen(false)}
            onConfirm={handleLinkAddress}
          />
        </div>
      </Modal>

      {/* ERC-7730 Clear-Sign Review + Owner Presence Modal */}
      <Modal
        open={prepared !== null}
        onClose={() => !busy && setPrepared(null)}
        title="ERC-7730 Clear-Sign SEPA Review"
        subtitle={`Verify every field below before authorizing with ${authLabel}.`}
        maxWidth="max-w-xl"
      >
        {prepared && (
          <div className="space-y-3">
            <SubtlePanel className="space-y-2">
              <div className="flex items-center justify-between gap-2">
                <span className="min-w-0 text-[13px] font-semibold text-ink break-words select-text">
                  {prepared.intent.preview.summary}
                </span>
                <CheckCircle2 aria-hidden="true" className="h-4 w-4 shrink-0 text-ok" />
              </div>
              <KvList
                rows={prepared.intent.preview.fields.map((f) => ({
                  label: f.label,
                  value: f.value,
                  mono: f.monospaced,
                }))}
              />
            </SubtlePanel>

            <CopyableField
              label="Monerium placeOrderMessage (sign with your wallet)"
              value={prepared.intent.preview.placeOrderMessage}
              onAnnounce={onAnnounce}
            />

            <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted select-text">
              <span className="font-mono-cloak truncate">
                ApprovalBindingV3 · Epoch {prepared.intent.approvalBinding.policyEpoch}
              </span>
              <CopyButton
                value={prepared.intent.preview.clearSignDigestSha256}
                label="Copy Digest"
                size="xs"
                onAnnounce={onAnnounce}
              />
            </div>

            {prepared.intent.preview.risks.length > 0 && (
              <div className="space-y-2">
                {prepared.intent.preview.risks.map((risk) => (
                  <AlertBanner
                    key={risk.code}
                    tone={risk.severity === "critical" ? "err" : risk.severity === "caution" ? "warn" : "info"}
                    title={risk.title}
                  >
                    <p className="text-sec">{risk.detail}</p>
                  </AlertBanner>
                ))}
              </div>
            )}

            {prepared.intent.preview.requiresRiskAck && (
              <label className="flex cursor-pointer items-start gap-2 text-[12.5px]">
                <input
                  type="checkbox"
                  className="mt-0.5"
                  checked={reviewRiskAck}
                  onChange={(e) => setReviewRiskAck(e.target.checked)}
                />
                <span>
                  I verified the recipient IBAN, EUR amount, and chain above and accept the clear-sign risk notices.
                </span>
              </label>
            )}

            <FormRow
              label={
                useWalletForReview
                  ? "External / Safe Signature Override (optional — Cloak Wallet ready)"
                  : "Wallet Signature over placeOrderMessage (0x…)"
              }
              hint={
                useWalletForReview
                  ? "Leave blank to sign directly with your open Cloak Wallet after owner confirmation."
                  : "Paste the 65-byte EIP-191 or Safe EIP-1271 signature from your local wallet."
              }
            >
              <input
                type="text"
                value={reviewSig}
                onChange={(e) => setReviewSig(e.target.value)}
                placeholder="0x…"
                className="cloak-input font-mono-cloak w-full"
              />
            </FormRow>

            {reviewGate && !reviewGate.canAuthorize && reviewGate.blockingReason && (
              <p className="text-[11.5px] text-warn select-text">
                {reviewGate.blockingReason}
              </p>
            )}

            <ConfirmActionBar
              confirmLabel={
                useWalletForReview
                  ? `Sign & Send with Cloak Wallet (${authLabel})`
                  : `Authorize with ${authLabel}`
              }
              busyLabel="Authorizing…"
              busy={busy}
              disabled={!reviewGate?.canAuthorize}
              danger={prepared.intent.environment === "production"}
              onCancel={() => setPrepared(null)}
              onConfirm={handleExecuteOrder}
            />
          </div>
        )}
      </Modal>
    </div>
  );
}

export default MoneriumView;
