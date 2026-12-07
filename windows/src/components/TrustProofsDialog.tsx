import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  Bell, CheckCircle2, Cpu, FileCheck2, FileDown, FileSearch, FunctionSquare,
  LoaderCircle, RefreshCw, ShieldCheck, Signature, TriangleAlert, XCircle,
} from "lucide-react";
import { cloakIpc, plural } from "../lib/ipc";
import {
  SECURITY_PROFILE_META, formatRelativeTime, type CloudReceipt, type ExpiryCareDto,
  type ExpiryScheduleStatus, type ExpiryTrust, type HardwareTrust, type ProofFreshness,
  type RegentsAccountStatusDto, type ReleaseTrust, type SignatureStatus,
  type TrustProofsSnapshotDto, type VerifyReceiptBundleResultDto,
} from "../types/cloak";
import { CopySnippet, Disclosure, Modal, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";

type Tone = "green" | "amber" | "red" | "neutral";
interface Note { tone: Tone; text: string }

const RECEIPTS_SHOWN = 5;
const HELPER_MISSING = "The part of Cloak that checks NEAR is missing. Reinstall Cloak.";

const FRESHNESS: Record<ProofFreshness, string> = {
  everyMessage: "Cloak checks NEAR's hardware before every message.",
  tenMinutes: "Cloak checks NEAR's hardware before a message when the last check is over 10 minutes old.",
  oneHour: "Cloak checks NEAR's hardware before a message when the last check is over an hour old.",
};

const SIGNATURE_PILL: Record<SignatureStatus, { label: string; tone: Tone }> = {
  signed: { label: "Signed", tone: "green" },
  unsigned: { label: "Unsigned", tone: "amber" },
  altered: { label: "Altered", tone: "red" },
  untrusted: { label: "Untrusted", tone: "red" },
  unverified: { label: "Unchecked", tone: "neutral" },
};

const EXPIRY_SCHEDULE_PILL: Record<ExpiryScheduleStatus, { label: string; tone: Tone }> = {
  scheduled: { label: "Alerts scheduled", tone: "green" },
  cleared: { label: "No alerts due", tone: "neutral" },
  refused: { label: "Alerts off", tone: "amber" },
  failed: { label: "Alert check failed", tone: "amber" },
  unverified: { label: "Unchecked", tone: "neutral" },
};

const REMINDER_LABEL: Record<ExpiryCareDto["reminders"][number]["tag"], string> = {
  "10d": "10 days before", "7d": "7 days before", "5d": "5 days before", "2d": "2 days before", "1d": "24 hours before",
};

const FORMAL_CHECKS: Array<{ title: string; spec: string; covers: string; scope: "Mac app" | "Both apps" | "Shared core" | "Shared engine" }> = [
  { title: "Chat mode", spec: "ModeIsolation.tla", scope: "Mac app", covers: "A chat keeps the mode it started in, and files shared with a local chat never go to the cloud." },
  { title: "Masking & door", spec: "CloakDoorFailClosed.tla", scope: "Both apps", covers: "Secrets are never sent or paid for, a failed rewrite never sends the original, a failed PII check stops the message, and masked names never go back into tool requests." },
  { title: "Expiry guard", spec: "ZkApiExpiryGuard.tla", scope: "Both apps", covers: "Cloak never starts an automatic withdrawal during a reply or without enough gas to finish it, and nothing stays held once it is withdrawn." },
  { title: "Boundless channel", spec: "TempoChannel.tla", scope: "Both apps", covers: "Boundless payments stay within the deposit, settle once, wait out the 15-minute grace period, and stop when the channel closes." },
  { title: "Session history", spec: "SessionHistoryIsolation.tla", scope: "Both apps", covers: "Raw secrets never reach the Sealed VM's saved chat history, its tools can't read that history, and alternate encodings don't slip past masking." },
  { title: "Guest filesystem", spec: "GuestFilesystemIsolation.tla", scope: "Both apps", covers: "Writable /workspace and /tmp stay isolated from read-only /opt/cloak/wrapper and /var/lib/cloak-pay, including canonicalized symlink escape attempts." },
  { title: "Spend ledger", spec: "SpendLedger.tla", scope: "Both apps", covers: "Daily caps are never exceeded, corrupt ledgers block spend fail-closed, idempotency replays never double-charge, and every reservation terminates." },
  { title: "Arc bridge journal", spec: "ArcBridgeJournal.tla", scope: "Both apps", covers: "Pending CCTP burns are never double-claimed or dropped on corrupt or full journals, mints wait for a ready attestation, and persisted burns eventually settle." },
  { title: "Security profile gate", spec: "SecurityProfileGate.tla", scope: "Both apps", covers: "Local-only never starts cloud services, non-Private Cloud profiles stop direct senders, and switching to local-only shuts cloud paths down." },
  { title: "Shielded wallet", spec: "ShieldedWallet.tla", scope: "Shared engine", covers: "No double-broadcast per quote, no broadcast after fee drift or without full simulation, and view-only, offline, or damaged states stay blocked." },
  { title: "Keychain safety", spec: "KeychainKeySafety.tla", scope: "Mac app", covers: "Existing keys are never overwritten, new keys are never minted over sealed data, and isolated dev builds never touch legacy Keychain items." },
  { title: "Shielded broadcast", spec: "ShieldedWalletBroadcast.tla", scope: "Shared engine", covers: "Broadcaster retries never double-pay, fee caps hold, Tor policy blocks clearnet leaks, and unverified prover artifacts are rejected." },
  { title: "Shielded swaps & AI fund", spec: "ShieldedWalletPhase3SwapAndAIFund.tla", scope: "Shared engine", covers: "No replay or tampered quote execution, no ephemeral address reuse or EOA linkage, stale oracle or excess slippage blocks, and no clearnet leak under Anon policy." },
  { title: "Surplus payments", spec: "SurplusPaymentAndPrivacy.tla", scope: "Shared core", covers: "Surplus stays inside Private Cloud, never silently downgrades ZDR, never double-signs while uncertain, caps per-turn spend, and enforces Permit2 allowances." },
  { title: "Hardware custody", spec: "ShieldedWalletHardwareCustody.tla", scope: "Shared engine", covers: "USB HID only (blocks Bluetooth/wireless), enforces safe Ledger/Trezor firmware and app versions, requires verified EIP-191 ecrecover signatures, and requires custody disclosure plus OS key wrapping." },
  { title: "Privacy Pools v2", spec: "PrivacyPoolsV2Lifecycle.tla", scope: "Shared engine", covers: "Refuses mismatched verifiers, blocks spending ASP-pending notes, blocks expired quotes or stale ASP roots, forbids silent self-relay or ragequit fallback, and prevents double-spends after timeouts or crashes." },
  { title: "Regents account link", spec: "RegentsAccountLink.tla", scope: "Shared core", covers: "Zero Regents/Privy network calls outside All modes, single-use expiring QR/PKCE challenges, immediate offline local token wipe on disconnect, and strict custody isolation from Shielded Wallet, zkAPI, and Library keys." },
  { title: "PQ account signing (experimental)", spec: "PqFramesAccountLifecycle.tla", scope: "Shared engine", covers: "Dev-only experimental post-quantum account signing (software LeanSPHINCS keys on Daisugi profile only; does not claim PQ pool privacy or hardware PQ signing): blocks unactivated chains/versions, requires full multi-frame intent approval, reconciles partial frame reverts honestly, prevents duplicate nonce submits, and enforces Tor-only broker RPC." },
  { title: "LeanPCS & WHIR prototype (experimental)", spec: "ShieldedWalletLeanPcs.tla", scope: "Shared engine", covers: "Dev-only experimental leanPCS PR #15 / WHIR & Daisugi devnet-0 prototype (synthetic non-ZK witnesses only; never consumes real wallet notes or claims PQ pool privacy): binds clear-signed review to tx hash, requires local verification of returned aggregates, enforces SpecFingerprint and non-ZK witness guards, fails closed across all 11 Tor request classes, and blocks stateful key reuse or spends during incomplete recovery." },
  { title: "VM boundary (Z3)", spec: "cloak-guest-boundary.yaml · cloak-guest-readonly-boundary.yaml", scope: "Both apps", covers: "All 6 OpenShell Z3 SMT checks pass with 0 undecided: 4 network/L4/root boundary checks plus 2 read-only filesystem write-denial checks (/opt/cloak/wrapper and /var/lib/cloak-pay)." },
];

const message = (err: unknown) => (err instanceof Error ? err.message : String(err));
const TONE_COLOR: Record<Tone, string> = { green: "text-ok", red: "text-err", amber: "text-warn", neutral: "text-sec" };

const CardHeader = ({ icon, title, action }: { icon: ReactNode; title: string; action?: ReactNode }) => (
  <div className="flex flex-wrap items-center justify-between gap-2">
    <h3 className="flex items-center gap-1.5 text-[12px] font-semibold text-sec">{icon}<span>{title}</span></h3>
    {action && <div className="flex items-center gap-2">{action}</div>}
  </div>
);

const KvRow = ({ label, children }: { label: string; children: ReactNode }) => (
  <div className="grid grid-cols-1 gap-1 text-[12.5px] sm:grid-cols-[112px_minmax(0,1fr)] sm:items-center sm:gap-3">
    <span className="text-sec">{label}</span>
    <div className="flex min-w-0 flex-wrap items-center gap-2">{children}</div>
  </div>
);

const Muted = ({ children }: { children: ReactNode }) => <p className="text-[12px] leading-relaxed text-sec">{children}</p>;

function NoteLine({ note }: { note: Note | null }) {
  const Icon = note?.tone === "green" ? CheckCircle2 : note?.tone === "red" ? XCircle : TriangleAlert;
  return (
    <p role="status" className={`flex min-h-9 items-start gap-1.5 text-[12px] leading-[18px] ${note ? TONE_COLOR[note.tone] : "text-sec"}`}>
      {note && (
        <>
          {note.tone !== "neutral" && <Icon aria-hidden="true" className="mt-[2px] h-3.5 w-3.5 shrink-0" />}
          <span className="min-w-0 [overflow-wrap:anywhere]" title={note.text}>{note.text}</span>
        </>
      )}
    </p>
  );
}

function ActionButton({
  busy, disabled = false, primary = false, icon, label, busyLabel, onClick,
}: {
  busy: boolean; disabled?: boolean; primary?: boolean; icon?: ReactNode; label: string; busyLabel: string; onClick: () => void;
}) {
  return (
    <button type="button" className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`}
      disabled={busy || disabled} onClick={onClick}>
      {busy ? <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : icon}
      {busy ? busyLabel : label}
    </button>
  );
}

function HardwareCard({
  hardware, profileTitle, note, checking, startingTor, onCheck, onStartTor,
}: {
  hardware: HardwareTrust; profileTitle: string; note: Note | null; checking: boolean; startingTor: boolean;
  onCheck: () => void; onStartTor: () => void;
}) {
  const torStopped = hardware.nearTor && !hardware.torRunning;
  const check = hardware.check;
  const hint: Note | null = !hardware.helperInstalled ? { tone: "neutral", text: HELPER_MISSING }
    : torStopped ? { tone: "neutral", text: "Start Tor to check NEAR's hardware through Tor." } : null;

  return (
    <section className="cloak-card space-y-2.5 p-4">
      <CardHeader icon={<Cpu aria-hidden="true" className="h-3.5 w-3.5" />} title="Hardware" action={hardware.allowsNear && (
        <>
          {torStopped && <ActionButton busy={startingTor} label="Start Tor" busyLabel="Starting…" onClick={onStartTor} />}
          <ActionButton busy={checking} disabled={!hardware.helperInstalled || torStopped}
            icon={<RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />} label="Check" busyLabel="Checking…" onClick={onCheck} />
        </>
      )} />
      {!hardware.allowsNear ? (
        <Muted>{profileTitle} turns off NEAR AI, so Cloak makes no hardware checks.</Muted>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            {check ? <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Verified</StatusPill>
              : hardware.helperInstalled ? <StatusPill tone="neutral">Not checked</StatusPill>
              : <StatusPill tone="amber">Helper missing</StatusPill>}
            <span className="min-w-0 truncate text-[12px] text-sec">
              {check ? `${hardware.model} · ${plural(check.modelServers, "server", "servers")}, ${plural(check.gpus, "GPU", "GPUs")} · checked ${formatRelativeTime(check.checkedAt)}` : hardware.model}
            </span>
          </div>
          <NoteLine note={note ?? (hardware.checkStop ? { tone: "amber", text: hardware.checkStop } : hint)} />
          <div className="space-y-1.5 pt-2 border-t border-hairline">
            <KvRow label="Connection">
              <span>{check ? `${check.postQuantum ? "Post-quantum" : "Standard"} encryption · ${check.viaTor ? "Tor" : "Direct"}${check.tlsProtocol ? ` (${[check.tlsProtocol, check.tlsKeyExchange].filter(Boolean).join(" · ")})` : ""}` : "Not checked yet"}</span>
            </KvRow>
            <KvRow label="Cipher">
              <span className={check?.tlsCipherSuite ? "font-mono-cloak text-[11.5px]" : undefined}>{check ? (check.tlsCipherSuite ?? "Not reported") : "Not checked yet"}</span>
            </KvRow>
            <div className="grid grid-cols-1 gap-1 text-[12.5px] sm:grid-cols-[112px_minmax(0,1fr)] sm:gap-3">
              <span className="text-sec">Sessions</span>
              <div className="min-h-20 max-h-28 min-w-0 overflow-y-auto text-[12px] leading-4 text-sec">
                {hardware.sessions.length === 0 ? <p>No NEAR session recorded yet</p> : (
                  <>
                    <p>Recent local sessions ({hardware.sessions.length}, in-memory only)</p>
                    {hardware.sessions.slice(0, 4).map((s) => {
                      const line = `${new Date(s.recordedAt).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })} · ${s.viaTor ? "Tor" : "Direct"} · ${s.tlsProtocol} · ${s.tlsKeyExchange}`;
                      return <p key={s.recordedAt} className="truncate font-mono-cloak text-[11px]" title={line}>{line}</p>;
                    })}
                  </>
                )}
              </div>
            </div>
            <KvRow label="Signatures">
              <span>{hardware.requireSignature ? "Cloak blocks replies without a valid signature." : "Chat warns when a reply has no signature. Cloak blocks invalid signatures."}</span>
            </KvRow>
            <Muted>{FRESHNESS[hardware.freshness]}</Muted>
          </div>
        </>
      )}
    </section>
  );
}

function ReleaseCard({ release, onAnnounce }: { release: ReleaseTrust; onAnnounce?: (msg: string) => void }) {
  const [showCommands, setShowCommands] = useState(false);
  const pill = SIGNATURE_PILL[release.signature.status];
  return (
    <section className="cloak-card space-y-2.5 p-4">
      <CardHeader icon={<Signature aria-hidden="true" className="h-3.5 w-3.5" />} title="Release" />
      <div className="space-y-2">
        <KvRow label="Version">{release.version ? <span className="font-medium">{release.version}</span> : <StatusPill tone="neutral">Unavailable</StatusPill>}</KvRow>
        <KvRow label="Fingerprint">
          {release.binarySha256 ? <div className="w-full"><CopySnippet value={release.binarySha256} label="app fingerprint" onCopied={onAnnounce} /></div> : <StatusPill tone="neutral">Unavailable</StatusPill>}
        </KvRow>
        <KvRow label="Signature">
          <StatusPill tone={pill.tone}>{pill.label}</StatusPill>
          <span className="text-[12px] text-sec">{release.signature.detail}</span>
        </KvRow>
        {release.signature.signer && <KvRow label="Signer"><span>{release.signature.signer}</span></KvRow>}
        {release.signature.thumbprint && (
          <KvRow label="Thumbprint"><div className="w-full"><CopySnippet value={release.signature.thumbprint} label="certificate thumbprint" onCopied={onAnnounce} /></div></KvRow>
        )}
        <KvRow label="Update key">
          {release.updateKeyId ? <div className="w-full"><CopySnippet value={release.updateKeyId} label="update key" onCopied={onAnnounce} /></div> : <StatusPill tone="neutral">Unavailable</StatusPill>}
        </KvRow>
        <KvRow label="Compare Against">
          <OutsideLink href="https://github.com/regents-ai/cloak/releases" label="GitHub Releases" />
          <OutsideLink href="https://regents.sh/cloak" label="regents.sh/cloak" />
        </KvRow>
        {release.commands.length > 0 && (
          <Disclosure title="Commands" subtitle={plural(release.commands.length, "check", "checks")} open={showCommands} onToggle={() => setShowCommands((v) => !v)}>
            <Muted>An app can&apos;t vouch for itself. Run these in PowerShell and compare the results with the release page.</Muted>
            <div className="space-y-2">
              {release.commands.map((cmd) => (
                <div key={cmd.label} className="space-y-1">
                  <p className="text-[11.5px] font-semibold text-sec">{cmd.label}</p>
                  <CopySnippet value={cmd.command} label={cmd.label} onCopied={onAnnounce} />
                </div>
              ))}
            </div>
          </Disclosure>
        )}
      </div>
    </section>
  );
}

function FormalCard({
  regentsAccount, disconnectingAccount, onDisconnectAccount,
}: {
  regentsAccount: RegentsAccountStatusDto | null; disconnectingAccount: boolean; onDisconnectAccount: () => void;
}) {
  const [showChecks, setShowChecks] = useState(false);
  return (
    <section className="cloak-card space-y-2.5 p-4">
      <CardHeader icon={<FunctionSquare aria-hidden="true" className="h-3.5 w-3.5" />} title="Formal Checks" />
      <div className="flex flex-wrap items-center gap-2">
        <StatusPill tone="neutral">19 models (89 configs)</StatusPill>
        <StatusPill tone="green">6 VM checks · 0 undecided</StatusPill>
      </div>
      <KvRow label="Account">
        {regentsAccount?.connected ? (
          <>
            <StatusPill tone={regentsAccount.suspendedByProfile ? "amber" : "green"}>{regentsAccount.suspendedByProfile ? "Paused" : "Linked"}</StatusPill>
            <span className="text-[12px] text-sec">{regentsAccount.suspendedByProfile ? "Regents account linked (paused outside All modes)" : "Regents account linked (All modes only)"}</span>
            <ActionButton busy={disconnectingAccount} label="Disconnect" busyLabel="Disconnecting…" onClick={onDisconnectAccount} />
          </>
        ) : (
          <>
            <StatusPill tone="neutral">Not linked</StatusPill>
            <span className="text-[12px] text-sec">Cloak needs no Regents account.</span>
          </>
        )}
      </KvRow>
      <Muted>
        Everystate TLA+ and OpenShell Z3 checks run in the repository&apos;s formal/ suite at build and review time, not inside this app at runtime. Bounded models verify stated invariants within each spec&apos;s bounds across shared core, Sealed VM, and Mac components; they do not prove the compiled code bug-free or replace a security audit.
      </Muted>
      <Disclosure title="Details" open={showChecks} onToggle={() => setShowChecks((v) => !v)}>
        <ul className="space-y-2">
          {FORMAL_CHECKS.map((item) => (
            <li key={item.title} className="space-y-1 rounded-[7px] bg-subtle border border-hairline p-2.5">
              <div className="flex flex-wrap items-center gap-2 text-[12px]">
                <span className="font-semibold">{item.title}</span>
                <span className="font-mono text-[10.5px] text-muted">{item.spec}</span>
                <StatusPill tone="neutral">{item.scope}</StatusPill>
              </div>
              <p className="text-[11.5px] leading-relaxed text-sec">{item.covers}</p>
            </li>
          ))}
        </ul>
      </Disclosure>
    </section>
  );
}

function expiryState(expiry: ExpiryTrust, profileTitle: string): { pill: string; tone: Tone; text: string } {
  switch (expiry.state) {
    case "off": return { pill: "Off", tone: "neutral", text: `${profileTitle} doesn't use zkAPI.` };
    case "notRunning": return { pill: "VM stopped", tone: "neutral", text: "Start the Sealed VM to read your deposit." };
    case "noDeposit": return { pill: "No deposit", tone: "neutral", text: "You have no zkAPI deposit right now." };
    case "deposit": return { pill: "Active", tone: "neutral", text: `Your deposit expires ${new Date(expiry.expiresAt).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}.` };
    case "unreadable": return { pill: "Unreadable", tone: "amber", text: expiry.reason };
  }
}

function ExpiryCard({
  expiry, care, profileTitle, note, testing, onTest,
}: {
  expiry: ExpiryTrust; care: ExpiryCareDto; profileTitle: string; note: Note | null; testing: boolean; onTest: () => void;
}) {
  const state = expiryState(expiry, profileTitle);
  const schedulePill = EXPIRY_SCHEDULE_PILL[care.status];
  return (
    <section className="cloak-card space-y-2.5 p-4">
      <CardHeader icon={<Bell aria-hidden="true" className="h-3.5 w-3.5" />} title="Expiry"
        action={<ActionButton busy={testing} label="Test Alert" busyLabel="Testing…" onClick={onTest} />} />
      <div className="flex flex-wrap items-center gap-2">
        <StatusPill tone={state.tone}>{state.pill}</StatusPill>
        <span className="min-w-0 text-[12px] text-sec [overflow-wrap:anywhere]">{state.text}</span>
      </div>
      <div className="space-y-1.5 pt-0.5">
        <KvRow label="Reminders">
          <StatusPill tone={schedulePill.tone}>{schedulePill.label}</StatusPill>
          <span className="text-[12px] text-sec">{care.detail}</span>
        </KvRow>
        <KvRow label="Auto-withdraw">
          <StatusPill tone={care.autoWithdrawBeforeExpiry ? "green" : "neutral"}>{care.autoWithdrawBeforeExpiry ? "On (3 days before)" : "Off"}</StatusPill>
          <span className="text-[12px] text-sec">
            {care.autoWithdrawBeforeExpiry
              ? "Withdraws automatically to your funding wallet 3 days before expiry while Cloak runs."
              : "Turn on in Private Cloud → zkAPI wallet to withdraw automatically 3 days before expiry."}
          </span>
        </KvRow>
      </div>
      {care.reminders.length > 0 && (
        <ul className="space-y-1 pt-0.5">
          {care.reminders.map((r) => (
            <li key={r.tag} className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] bg-subtle border border-hairline px-2.5 py-1.5 text-[11.5px]">
              <span className="font-medium">{REMINDER_LABEL[r.tag]} · {r.title}</span>
              <span className="tabular-nums text-sec">{new Date(r.fireAt).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}</span>
            </li>
          ))}
        </ul>
      )}
      {care.veniceKeyExpiry && (
        <div className="space-y-1.5 rounded-[7px] bg-subtle border border-hairline p-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2 text-[12px]">
            <span className="font-semibold">Venice API key expiry</span>
            <StatusPill tone={EXPIRY_SCHEDULE_PILL[care.veniceKeyExpiry.status].tone}>{EXPIRY_SCHEDULE_PILL[care.veniceKeyExpiry.status].label}</StatusPill>
          </div>
          <p className="text-[11.5px] text-sec">
            Expires <span className="tabular-nums">{new Date(care.veniceKeyExpiry.expiresAt).toLocaleDateString(undefined, { dateStyle: "medium" })}</span> · {care.veniceKeyExpiry.detail}
          </p>
          {care.veniceKeyExpiry.reminders.length > 0 && (
            <ul className="space-y-1 pt-0.5">
              {care.veniceKeyExpiry.reminders.map((r) => (
                <li key={`venice-${r.tag}`} className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                  <span className="font-medium">{REMINDER_LABEL[r.tag]} · {r.title}</span>
                  <span className="tabular-nums text-sec">{new Date(r.fireAt).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
      <Muted>
        Cloak schedules Windows notifications 10, 5, 2, and 1 day before a zkAPI deposit expires (and 7 days and 24 hours before an expiring Venice API key) so Windows can deliver them even when Cloak is closed. Test Alert verifies that Windows allows alerts from Cloak.
      </Muted>
      <NoteLine note={note} />
    </section>
  );
}

const RECEIPT_SIG: Record<string, { label: string; tone: Tone }> = {
  provider_tee: { label: "Model signed", tone: "green" },
  gateway: { label: "Gateway signed", tone: "green" },
  unverified: { label: "Unsigned", tone: "amber" },
};

function verifyNote(r: VerifyReceiptBundleResultDto): Note {
  if (r.outcome === "intact") {
    return { tone: "green", text: `${r.fileName} hasn't changed: ${plural(r.entryCount, "receipt", "receipts")} from Cloak ${r.release}, fingerprint ${r.bundleSha256.slice(0, 12)}…${r.usageSummary ? ` · Usage: ${r.usageSummary}` : ""}` };
  }
  if (r.outcome === "altered") return { tone: "red", text: `${r.fileName} changed after it was saved.` };
  if (r.outcome === "unsupported") return { tone: "amber", text: `${r.fileName} comes from a newer version of Cloak.` };
  if (r.outcome === "tooLarge") return { tone: "red", text: `${r.fileName} is too large to be a Cloak receipt.` };
  return { tone: "red", text: `${r.fileName} isn't a Cloak receipt, or Cloak couldn't open it.` };
}

function receiptUsageLabel(u: CloudReceipt["usage"]): string | null {
  if (!u) return null;
  if (u.diemCreditsMicroUSD && u.diemCreditsMicroUSD > 0) return `${(u.diemCreditsMicroUSD / 1_000_000).toFixed(4)} DIEM`;
  if (u.usdCreditsMicroUSD && u.usdCreditsMicroUSD > 0) return `$${(u.usdCreditsMicroUSD / 1_000_000).toFixed(4)} credits`;
  if (u.computeValueMicroUSD && u.computeValueMicroUSD > 0) return `$${(u.computeValueMicroUSD / 1_000_000).toFixed(4)}`;
  return null;
}

function ReceiptsCard({
  receipts, note, exporting, verifying, onExport, onVerify,
}: {
  receipts: CloudReceipt[]; note: Note | null; exporting: boolean; verifying: boolean; onExport: () => void; onVerify: () => void;
}) {
  const hidden = receipts.length - RECEIPTS_SHOWN;
  return (
    <section className="cloak-card space-y-2.5 p-4">
      <CardHeader icon={<FileCheck2 aria-hidden="true" className="h-3.5 w-3.5" />} title="Receipts" action={
        <>
          <ActionButton busy={verifying} icon={<FileSearch aria-hidden="true" className="h-3.5 w-3.5" />} label="Verify…" busyLabel="Checking…" onClick={onVerify} />
          <ActionButton busy={exporting} primary icon={<FileDown aria-hidden="true" className="h-3.5 w-3.5" />} label="Export…" busyLabel="Saving…" onClick={onExport} />
        </>
      } />
      <div>
        <p className="text-[13px] font-medium">{plural(receipts.length, "cloud receipt", "cloud receipts")} since Cloak started</p>
        <Muted>Each receipt says where a message went and how, with a fingerprint of what was sent. Never the message, secrets or masked details. Receipts are kept until Cloak quits.</Muted>
      </div>
      {receipts.length > 0 && (
        <ul className="space-y-1.5 pt-1">
          {receipts.slice(0, RECEIPTS_SHOWN).map((r) => {
            const sig = r.nearSignature?.kind ? RECEIPT_SIG[r.nearSignature.kind] : null;
            const usage = receiptUsageLabel(r.usage);
            return (
              <li key={r.receiptID} className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] bg-subtle border border-hairline px-2.5 py-2">
                <div className="min-w-0">
                  <p className="truncate text-[12px] font-medium" title={`${r.providerName} · ${r.modelName}`}>{r.providerName} · {r.modelName}</p>
                  <p className="truncate text-[11.5px] text-sec" title={r.destination}>{r.destination}</p>
                  <p className="flex flex-wrap gap-x-1.5 text-[11px] tabular-nums text-muted">
                    <span>{r.transport}</span><span>·</span><span>{formatRelativeTime(r.sentAt)}</span>
                    {r.rewrittenLocally && <><span>·</span><span>Rewritten</span></>}
                    {r.replacementCount > 0 && <><span>·</span><span>{r.replacementCount} masked</span></>}
                    {usage && <><span>·</span><span>{usage}</span></>}
                  </p>
                </div>
                {sig && <StatusPill tone={sig.tone}>{sig.label}</StatusPill>}
              </li>
            );
          })}
          {hidden > 0 && <li className="text-[11.5px] text-muted">{plural(hidden, "earlier receipt", "earlier receipts")} also go in the export.</li>}
        </ul>
      )}
      <NoteLine note={note} />
    </section>
  );
}

export default function TrustProofsDialog({ onClose, onAnnounce }: { onClose: () => void; onAnnounce?: (msg: string) => void }) {
  const [snapshot, setSnapshot] = useState<TrustProofsSnapshotDto | null>(null);
  const [regentsAccount, setRegentsAccount] = useState<RegentsAccountStatusDto | null>(null);
  const [disconnectingAccount, setDisconnectingAccount] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [startingTor, setStartingTor] = useState(false);
  const [hardwareNote, setHardwareNote] = useState<Note | null>(null);
  const [testing, setTesting] = useState(false);
  const [expiryNote, setExpiryNote] = useState<Note | null>(null);
  const [exporting, setExporting] = useState(false);
  const [verifying, setVerifying] = useState(false);
  const [receiptsNote, setReceiptsNote] = useState<Note | null>(null);
  const mounted = useRef(true);

  const refresh = useCallback(async () => {
    try {
      const [next, account] = await Promise.all([
        cloakIpc.getTrustProofsSnapshot(),
        cloakIpc.getRegentsAccountState().catch(() => null),
      ]);
      if (!mounted.current) return;
      setSnapshot(next); setRegentsAccount(account); setLoadError(null);
    } catch (err) { if (mounted.current) setLoadError(message(err)); }
  }, []);

  useEffect(() => {
    mounted.current = true;
    void refresh();
    const unlisten = cloakIpc.onTorChanged(() => void refresh());
    return () => { mounted.current = false; void unlisten.then((stop) => stop()); };
  }, [refresh]);

  const runCardAction = async (
    setBusy: (b: boolean) => void, setNote: ((n: Note | null) => void) | null, fn: () => Promise<void>,
  ) => {
    setBusy(true); setNote?.(null);
    try { await fn(); }
    catch (err) { if (mounted.current) setNote?.({ tone: "amber", text: message(err) }); }
    finally { if (mounted.current) setBusy(false); }
  };

  const handleDisconnectAccount = async () => {
    setDisconnectingAccount(true);
    try {
      const next = await cloakIpc.disconnectRegentsAccount();
      if (mounted.current) { setRegentsAccount(next); onAnnounce?.("Disconnected Regents account"); }
    } catch { await refresh(); }
    finally { if (mounted.current) setDisconnectingAccount(false); }
  };

  const profileTitle = snapshot ? SECURITY_PROFILE_META[snapshot.profile].title : "";

  return (
    <Modal open title="Trust & Proofs" subtitle="Proof of what Cloak runs and sends." onClose={onClose} maxWidth="max-w-2xl">
      {snapshot ? (
        <div className="space-y-3.5">
          <div className="flex justify-end">
            <StatusPill tone={snapshot.profile === "localOnly" ? "green" : "neutral"} icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>
              {profileTitle}
            </StatusPill>
          </div>
          <HardwareCard
            hardware={snapshot.hardware} profileTitle={profileTitle} note={hardwareNote}
            checking={checking} startingTor={startingTor}
            onCheck={() => void runCardAction(setChecking, setHardwareNote, async () => { await cloakIpc.verifyNearTee(snapshot.hardware.model); await refresh(); })}
            onStartTor={() => void runCardAction(setStartingTor, setHardwareNote, async () => { await cloakIpc.startTorDaemon(); await refresh(); })}
          />
          <ReleaseCard release={snapshot.release} onAnnounce={onAnnounce} />
          <FormalCard regentsAccount={regentsAccount} disconnectingAccount={disconnectingAccount} onDisconnectAccount={() => void handleDisconnectAccount()} />
          <ExpiryCard
            expiry={snapshot.expiry} care={snapshot.expiryCare} profileTitle={profileTitle} note={expiryNote} testing={testing}
            onTest={() => void runCardAction(setTesting, setExpiryNote, async () => {
              const res = await cloakIpc.sendExpiryTestAlert();
              if (mounted.current) setExpiryNote({ tone: res.ok ? "green" : "amber", text: res.message });
              if (res.ok) await refresh();
            })}
          />
          <ReceiptsCard
            receipts={snapshot.receipts} note={receiptsNote} exporting={exporting} verifying={verifying}
            onExport={() => void runCardAction(setExporting, setReceiptsNote, async () => {
              const saved = await cloakIpc.exportTrustReceiptBundle();
              if (saved && mounted.current) {
                setReceiptsNote({ tone: "green", text: `Saved ${saved.fileName} with ${plural(saved.entryCount, "receipt", "receipts")}, fingerprint ${saved.bundleSha256.slice(0, 12)}…` });
                onAnnounce?.(`Saved ${saved.fileName}`);
              }
            })}
            onVerify={() => void runCardAction(setVerifying, setReceiptsNote, async () => {
              const result = await cloakIpc.verifyTrustReceiptFile();
              if (result && mounted.current) setReceiptsNote(verifyNote(result));
            })}
          />
        </div>
      ) : loadError ? (
        <div className="space-y-3 py-4">
          <p className="text-[13px] text-err">{loadError}</p>
          <button type="button" className="cloak-btn-secondary" onClick={() => void refresh()}>Retry</button>
        </div>
      ) : (
        <div className="flex items-center gap-2 py-8 text-[13px] text-sec">
          <LoaderCircle aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Checking…</span>
        </div>
      )}

      <div className="mt-4 flex items-center justify-end gap-2 pt-3 border-t border-hairline">
        <button type="button" className="cloak-btn-primary" onClick={onClose}>Done</button>
      </div>
    </Modal>
  );
}
