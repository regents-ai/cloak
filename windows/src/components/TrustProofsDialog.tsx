import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { Bell, CheckCircle2, Cpu, FileCheck2, FileDown, FileSearch, FunctionSquare, LoaderCircle, RefreshCw, ShieldCheck, Signature, TriangleAlert, XCircle } from "lucide-react";
import { cloakIpc, plural } from "../lib/ipc";
import { errText, formatDateTime, shortMiddle } from "../lib/format";
import { useKeyedAsync, useTauriEvent } from "../lib/hooks";
import { SECURITY_PROFILE_META, formatRelativeTime, type CloudReceipt, type ExpiryCareDto, type ExpiryScheduleStatus, type ExpiryTrust, type ProofFreshness, type RegentsAccountStatusDto, type SignatureStatus, type TrustProofsSnapshotDto, type VerifyReceiptBundleResultDto } from "../types/cloak";
import { Disclosure, Modal, StatusPill } from "./Controls";
import { CopyButton, KvList, SectionCard, SubtlePanel } from "./primitives";
import { OutsideLink } from "./Feedback";

type Tone = "green" | "amber" | "red" | "neutral";
interface Note { tone: Tone; text: string }
const RECEIPTS_SHOWN = 5, HELPER_MISSING = "The part of Cloak that checks NEAR is missing. Reinstall Cloak.";
const FRESHNESS: Record<ProofFreshness, string> = { everyMessage: "Cloak checks NEAR's hardware before every message.", tenMinutes: "Cloak checks NEAR's hardware before a message when the last check is over 10 minutes old.", oneHour: "Cloak checks NEAR's hardware before a message when the last check is over an hour old." };
const SIG_PILL: Record<SignatureStatus, [string, Tone]> = { signed: ["Signed", "green"], unsigned: ["Unsigned", "amber"], altered: ["Altered", "red"], untrusted: ["Untrusted", "red"], unverified: ["Unchecked", "neutral"] };
const EXP_PILL: Record<ExpiryScheduleStatus, [string, Tone]> = { scheduled: ["Alerts scheduled", "green"], cleared: ["No alerts due", "neutral"], refused: ["Alerts off", "amber"], failed: ["Alert check failed", "amber"], unverified: ["Unchecked", "neutral"] };
const REMINDER_LABEL: Record<ExpiryCareDto["reminders"][number]["tag"], string> = { "10d": "10 days before", "7d": "7 days before", "5d": "5 days before", "2d": "2 days before", "1d": "24 hours before" };
const RECEIPT_SIG: Record<string, [string, Tone]> = { provider_tee: ["Model signed", "green"], gateway: ["Gateway signed", "green"], unverified: ["Unsigned", "amber"] };
const TONE_COLOR: Record<Tone, string> = { green: "text-ok", red: "text-err", amber: "text-warn", neutral: "text-sec" };

const FORMAL_CHECKS: Array<[string, string, "Mac app" | "Both apps" | "Shared core" | "Shared engine", string]> = [
  ["Chat mode", "ModeIsolation.tla", "Mac app", "A chat keeps the mode it started in, and files shared with a local chat never go to the cloud."],
  ["Masking & Incognito", "CloakDoorFailClosed.tla", "Both apps", "Secrets are never sent or paid for, a failed rewrite never sends the original, a failed PII check stops the message, and masked names never go back into tool requests."],
  ["Expiry guard", "ZkApiExpiryGuard.tla", "Both apps", "Cloak never starts an automatic withdrawal during a reply or without enough gas to finish it, and nothing stays held once it is withdrawn."],
  ["Boundless channel", "TempoChannel.tla", "Both apps", "Boundless payments stay within the deposit, settle once, wait out the 15-minute grace period, and stop when the channel closes."],
  ["Session history", "SessionHistoryIsolation.tla", "Both apps", "Raw secrets never reach the Sealed VM's saved chat history, its tools can't read that history, and alternate encodings don't slip past masking."],
  ["Guest filesystem", "GuestFilesystemIsolation.tla", "Both apps", "Writable /workspace and /tmp stay isolated from read-only /opt/cloak/wrapper and /var/lib/cloak-pay, including canonicalized symlink escape attempts."],
  ["Spend ledger", "SpendLedger.tla", "Both apps", "Daily caps are never exceeded, corrupt ledgers block spend fail-closed, idempotency replays never double-charge, and every reservation terminates."],
  ["Arc bridge journal", "ArcBridgeJournal.tla", "Both apps", "Pending CCTP burns are never double-claimed or dropped on corrupt or full journals, mints wait for a ready attestation, and persisted burns eventually settle."],
  ["Security profile gate", "SecurityProfileGate.tla", "Both apps", "Local-only never starts cloud services, non-Private Cloud profiles stop direct senders, and switching to local-only shuts cloud paths down."],
  ["Shielded wallet", "ShieldedWallet.tla", "Shared engine", "No double-broadcast per quote, no broadcast after fee drift or without full simulation, and view-only, offline, or damaged states stay blocked."],
  ["Keychain safety", "KeychainKeySafety.tla", "Mac app", "Existing keys are never overwritten, new keys are never minted over sealed data, and isolated dev builds never touch legacy Keychain items."],
  ["Shielded broadcast", "ShieldedWalletBroadcast.tla", "Shared engine", "Broadcaster retries never double-pay, fee caps hold, Tor policy blocks clearnet leaks, and unverified prover artifacts are rejected."],
  ["Shielded swaps & AI fund", "ShieldedWalletPhase3SwapAndAIFund.tla", "Shared engine", "No replay or tampered quote execution, no ephemeral address reuse or EOA linkage, stale oracle or excess slippage blocks, and no clearnet leak under Anon policy."],
  ["Surplus payments", "SurplusPaymentAndPrivacy.tla", "Shared core", "Surplus stays inside Private Cloud, never silently downgrades ZDR, never double-signs while uncertain, caps per-turn spend, and enforces Permit2 allowances."],
  ["Hardware custody", "ShieldedWalletHardwareCustody.tla", "Shared engine", "USB HID only (blocks Bluetooth/wireless), enforces safe Ledger/Trezor firmware and app versions, requires verified EIP-191 ecrecover signatures, and requires custody disclosure plus OS key wrapping."],
  ["Privacy Pools v2", "PrivacyPoolsV2Lifecycle.tla", "Shared engine", "Refuses mismatched verifiers, blocks spending ASP-pending notes, blocks expired quotes or stale ASP roots, forbids silent self-relay or ragequit fallback, and prevents double-spends after timeouts or crashes."],
  ["Regents account link", "RegentsAccountLink.tla", "Shared core", "Zero Regents/Privy network calls outside All modes, single-use expiring QR/PKCE challenges, immediate offline local token wipe on disconnect, and strict custody isolation from Cloak Private Funds, zkAPI, and Library keys."],
  ["PQ account signing (experimental)", "PqFramesAccountLifecycle.tla", "Shared engine", "Dev-only experimental post-quantum account signing (software LeanSPHINCS keys on Daisugi profile only; does not claim PQ pool privacy or hardware PQ signing): blocks unactivated chains/versions, requires full multi-frame intent approval, reconciles partial frame reverts honestly, prevents duplicate nonce submits, and enforces Tor-only broker RPC."],
  ["LeanPCS & WHIR prototype (experimental)", "ShieldedWalletLeanPcs.tla", "Shared engine", "Dev-only experimental leanPCS PR #15 / WHIR & Daisugi devnet-0 prototype (synthetic non-ZK witnesses only; never consumes real wallet notes or claims PQ pool privacy): binds clear-signed review to tx hash, requires local verification of returned aggregates, enforces SpecFingerprint and non-ZK witness guards, fails closed across all 11 Tor request classes, and blocks stateful key reuse or spends during incomplete recovery."],
  ["VM boundary (Z3)", "cloak-guest-boundary.yaml · cloak-guest-readonly-boundary.yaml", "Both apps", "All 6 OpenShell Z3 SMT checks pass with 0 undecided: 4 network/L4/root boundary checks plus 2 read-only filesystem write-denial checks (/opt/cloak/wrapper and /var/lib/cloak-pay)."],
];

const fmtAt = (iso: string) => formatDateTime(iso, { dateStyle: "medium", timeStyle: "short" });
const NoteLine = ({ note }: { note: Note | null }) => { const Icon = note?.tone === "green" ? CheckCircle2 : note?.tone === "red" ? XCircle : TriangleAlert; return <p role="status" className={`flex min-h-9 items-start gap-1.5 text-[12px] leading-[18px] ${note ? TONE_COLOR[note.tone] : "text-sec"}`}>{note && <>{note.tone !== "neutral" && <Icon aria-hidden="true" className="mt-[2px] h-3.5 w-3.5 shrink-0" />}<span className="min-w-0 [overflow-wrap:anywhere]" title={note.text}>{note.text}</span></>}</p>; };
const ActionBtn = ({ busy, disabled = false, primary = false, icon, label, busyLabel, onClick }: { busy: boolean; disabled?: boolean; primary?: boolean; icon?: ReactNode; label: string; busyLabel: string; onClick: () => void }) => <button type="button" className={`${primary ? "cloak-btn-primary" : "cloak-btn-secondary"} inline-flex items-center gap-1.5`} disabled={busy || disabled} onClick={onClick}>{busy ? <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /> : icon}{busy ? busyLabel : label}</button>;
const ReminderList = ({ items, prefix = "" }: { items: ExpiryCareDto["reminders"]; prefix?: string }) => !items.length ? null : <ul className="space-y-1 pt-0.5">{items.map((r) => <li key={`${prefix}${r.tag}`} className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] bg-subtle border border-hairline px-2.5 py-1.5 text-[11.5px]"><span className="font-medium">{REMINDER_LABEL[r.tag]} · {r.title}</span><span className="tabular-nums text-sec">{fmtAt(r.fireAt)}</span></li>)}</ul>;
const expiryState = (e: ExpiryTrust, title: string): [string, Tone, string] => e.state === "off" ? ["Off", "neutral", `${title} doesn't use zkAPI.`] : e.state === "notRunning" ? ["VM stopped", "neutral", "Start the Sealed VM to read your deposit."] : e.state === "noDeposit" ? ["No deposit", "neutral", "You have no zkAPI deposit right now."] : e.state === "deposit" ? ["Active", "neutral", `Your deposit expires ${fmtAt(e.expiresAt)}.`] : ["Unreadable", "amber", e.reason];
const verifyNote = (r: VerifyReceiptBundleResultDto): Note => {
  if (r.outcome === "intact") {
    const signed = r.isCryptographicallySigned === true, honesty = r.honestySummary ?? "Unkeyed SHA-256 integrity checksum matches (detects accidental edits; not cryptographically signed).";
    return { tone: signed ? "green" : "amber", text: `${r.fileName}: ${honesty} ${plural(r.entryCount, "receipt", "receipts")} from Cloak ${r.release}, SHA-256 ${r.bundleSha256.slice(0, 12)}…${r.usageSummary ? ` · Usage: ${r.usageSummary}` : ""}` };
  }
  if (r.honestySummary) return { tone: r.outcome === "unsupported" ? "amber" : "red", text: `${r.fileName}: ${r.honestySummary}` };
  return r.outcome === "altered" ? { tone: "red", text: `${r.fileName} changed after it was saved.` }
    : r.outcome === "unsupported" ? { tone: "amber", text: `${r.fileName} comes from a newer version of Cloak.` }
    : r.outcome === "tooLarge" ? { tone: "red", text: `${r.fileName} is too large to be a Cloak receipt.` }
    : { tone: "red", text: `${r.fileName} isn't a Cloak receipt, or Cloak couldn't open it.` };
};
const receiptUsage = (u: CloudReceipt["usage"]) => !u ? null : u.diemCreditsMicroUSD && u.diemCreditsMicroUSD > 0 ? `${(u.diemCreditsMicroUSD / 1_000_000).toFixed(4)} DIEM` : u.usdCreditsMicroUSD && u.usdCreditsMicroUSD > 0 ? `$${(u.usdCreditsMicroUSD / 1_000_000).toFixed(4)} credits` : u.computeValueMicroUSD && u.computeValueMicroUSD > 0 ? `$${(u.computeValueMicroUSD / 1_000_000).toFixed(4)}` : null;

export default function TrustProofsDialog({ platform, onClose, onAnnounce }: { platform?: string; onClose: () => void; onAnnounce?: (msg: string) => void }) {
  const isLinux = platform === "linux", [snapshot, setSnapshot] = useState<TrustProofsSnapshotDto | null>(null), [account, setAccount] = useState<RegentsAccountStatusDto | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null), [openDisc, setOpenDisc] = useState({ cmds: false, checks: false }), [notes, setNotes] = useState<Partial<Record<"hw" | "exp" | "rcpt", Note | null>>>({});
  const act = useKeyedAsync(), refreshSeqRef = useRef(0);

  const refresh = useCallback(async () => {
    const seq = ++refreshSeqRef.current;
    try { const [next, acc] = await Promise.all([cloakIpc.getTrustProofsSnapshot(), cloakIpc.getRegentsAccountState().catch(() => null)]); if (refreshSeqRef.current !== seq) return; setSnapshot(next); setAccount(acc); setLoadError(null); } catch (err) { if (refreshSeqRef.current === seq) setLoadError(errText(err)); }
  }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useTauriEvent(cloakIpc.onTorChanged, () => { void refresh(); });

  const runSlot = (key: string, slot: "hw" | "exp" | "rcpt" | null, fn: () => Promise<void>) => void act.run(key, async () => {
    if (slot) setNotes((p) => ({ ...p, [slot]: null }));
    try { await fn(); } catch (err) { if (slot) setNotes((p) => ({ ...p, [slot]: { tone: "amber", text: errText(err) } })); }
  });
  const hashRow = (label: string, val: string | null | undefined, what: string, hide = false) => ({
    label, value: val ? shortMiddle(val, 12, 10) : <StatusPill tone="neutral">Unavailable</StatusPill>, mono: Boolean(val), show: !hide || Boolean(val),
    actions: val && <CopyButton value={val} ariaLabel={`Copy ${what}`} onAnnounce={onAnnounce} announceMsg={`Copied ${what}`} className="cloak-btn-secondary px-2 py-0.5 text-[11px]" />,
  });

  return (
    <Modal open title="Trust & Proofs" subtitle="Proof of what Cloak runs and sends." onClose={onClose} maxWidth="max-w-2xl">
      {snapshot ? (() => {
        const title = SECURITY_PROFILE_META[snapshot.profile].title, hw = snapshot.hardware, rel = snapshot.release, care = snapshot.expiryCare;
        const torStopped = hw.nearTor && !hw.torRunning, check = hw.check, hwHint: Note | null = !hw.helperInstalled ? { tone: "neutral", text: HELPER_MISSING } : torStopped ? { tone: "neutral", text: "Start Tor to check NEAR's hardware through Tor." } : null;
        const [sigLabel, sigTone] = SIG_PILL[rel.signature.status], [expPill, expTone, expText] = expiryState(snapshot.expiry, title), [schedLabel, schedTone] = EXP_PILL[care.status], hidden = snapshot.receipts.length - RECEIPTS_SHOWN;
        return (
          <div className="space-y-3.5">
            <div className="flex justify-end"><StatusPill tone={snapshot.profile === "localOnly" ? "green" : "neutral"} icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>{title}</StatusPill></div>
            <SectionCard title="Hardware" icon={<Cpu aria-hidden="true" className="h-3.5 w-3.5 text-sec" />} className="space-y-2.5"
              actions={hw.allowsNear && (<>{torStopped && <ActionBtn busy={act.isBusy("tor")} label="Start Tor" busyLabel="Starting…" onClick={() => runSlot("tor", "hw", async () => { await cloakIpc.startTorDaemon(); await refresh(); })} />}<ActionBtn busy={act.isBusy("check")} disabled={!hw.helperInstalled || torStopped} icon={<RefreshCw aria-hidden="true" className="h-3.5 w-3.5" />} label="Check" busyLabel="Checking…" onClick={() => runSlot("check", "hw", async () => { await cloakIpc.verifyNearTee(hw.model); await refresh(); })} /></>)}>
              {!hw.allowsNear ? <p className="text-[12px] text-sec">{title} turns off NEAR AI, so Cloak makes no hardware checks.</p> : (<>
                <div className="flex flex-wrap items-center gap-2">{check ? <StatusPill tone="green" icon={<CheckCircle2 aria-hidden="true" className="h-3 w-3" />}>Verified</StatusPill> : hw.helperInstalled ? <StatusPill tone="neutral">Not checked</StatusPill> : <StatusPill tone="amber">Helper missing</StatusPill>}<span className="min-w-0 truncate text-[12px] text-sec" title={check ? `${hw.model} · ${plural(check.modelServers, "server", "servers")}, ${plural(check.gpus, "GPU", "GPUs")} · checked ${formatRelativeTime(check.checkedAt)}` : hw.model}>{check ? `${hw.model} · ${plural(check.modelServers, "server", "servers")}, ${plural(check.gpus, "GPU", "GPUs")} · checked ${formatRelativeTime(check.checkedAt)}` : hw.model}</span></div>
                <NoteLine note={notes.hw ?? (hw.checkStop ? { tone: "amber", text: hw.checkStop } : hwHint)} />
                <div className="space-y-2 pt-2 border-t border-hairline">
                  <KvList rows={[{ label: "Connection", value: check ? `${check.postQuantum ? "Post-quantum" : "Standard"} encryption · ${check.viaTor ? "Tor" : "Direct"}${check.tlsProtocol ? ` (${[check.tlsProtocol, check.tlsKeyExchange].filter(Boolean).join(" · ")})` : ""}` : "Not checked yet" }, { label: "Cipher", value: check ? (check.tlsCipherSuite ?? "Not reported") : "Not checked yet", mono: Boolean(check?.tlsCipherSuite) }, { label: "Signatures", value: hw.requireSignature ? "Blocks unsigned replies" : "Warns if unsigned; blocks invalid" }]} />
                  <div className="text-[12px] text-sec space-y-0.5"><p>{!hw.sessions.length ? "No NEAR session recorded yet" : `Recent local sessions (${hw.sessions.length}, in-memory only)`}</p>{hw.sessions.slice(0, 4).map((s) => { const line = `${formatDateTime(s.recordedAt, { hour: "numeric", minute: "2-digit" })} · ${s.viaTor ? "Tor" : "Direct"} · ${s.tlsProtocol} · ${s.tlsKeyExchange}`; return <p key={s.recordedAt} className="truncate font-mono-cloak text-[11px]" title={line}>{line}</p>; })}</div>
                  <p className="text-[12px] text-sec">{FRESHNESS[hw.freshness]}</p>
                </div>
              </>)}
            </SectionCard>

            <SectionCard title="Release" icon={<Signature aria-hidden="true" className="h-3.5 w-3.5 text-sec" />} className="space-y-2.5">
              <KvList rows={[
                { label: "Version", value: rel.version ?? <StatusPill tone="neutral">Unavailable</StatusPill> }, hashRow("Fingerprint", rel.binarySha256, "app fingerprint"),
                { label: "Signature", value: rel.signature.detail, badge: <StatusPill tone={sigTone}>{sigLabel}</StatusPill> }, { label: "Signer", value: rel.signature.signer, show: Boolean(rel.signature.signer) },
                hashRow("Thumbprint", rel.signature.thumbprint, "certificate thumbprint", true), hashRow("Update key", rel.updateKeyId, "update key"),
                { label: "Compare Against", value: <span className="flex flex-wrap gap-1.5"><OutsideLink href="https://github.com/regents-ai/cloak/releases" label="GitHub Releases" /><OutsideLink href="https://regents.sh/cloak" label="regents.sh/cloak" /></span> },
              ]} />
              {rel.commands.length > 0 && (
                <Disclosure title="Commands" subtitle={plural(rel.commands.length, "check", "checks")} open={openDisc.cmds} onToggle={() => setOpenDisc((p) => ({ ...p, cmds: !p.cmds }))}>
                  <p className="text-[12px] text-sec">An app can&apos;t vouch for itself. Run these in {isLinux ? "your terminal" : "PowerShell"} and compare the results with the release page.</p>
                  <div className="space-y-2">{rel.commands.map((cmd) => <div key={cmd.label} className="space-y-1"><div className="flex items-center justify-between gap-2"><p className="text-[11.5px] font-semibold text-sec">{cmd.label}</p><CopyButton value={cmd.command} ariaLabel={`Copy ${cmd.label}`} onAnnounce={onAnnounce} announceMsg={`Copied ${cmd.label}`} className="cloak-btn-secondary px-2 py-0.5 text-[11px]" /></div><code className="block truncate rounded-[6px] border border-hairline bg-input px-2.5 py-1.5 font-mono-cloak text-[11.5px] select-all" title={cmd.command}>{cmd.command}</code></div>)}</div>
                </Disclosure>
              )}
            </SectionCard>

            <SectionCard title="Formal Checks" icon={<FunctionSquare aria-hidden="true" className="h-3.5 w-3.5 text-sec" />} className="space-y-2.5">
              <div className="flex flex-wrap items-center gap-2"><StatusPill tone="neutral">19 models (89 configs)</StatusPill><StatusPill tone="green">6 VM checks · 0 undecided</StatusPill></div>
              <KvList rows={[{
                label: "Account",
                value: account?.connected ? (account.suspendedByProfile ? "Linked (paused outside All modes)" : "Linked (All modes only)") : "Cloak needs no Regents account.",
                badge: <StatusPill tone={account?.connected ? (account.suspendedByProfile ? "amber" : "green") : "neutral"}>{account?.connected ? (account.suspendedByProfile ? "Paused" : "Linked") : "Not linked"}</StatusPill>,
                actions: account?.connected && <ActionBtn busy={act.isBusy("disconnect")} label="Disconnect" busyLabel="Disconnecting…" onClick={() => runSlot("disconnect", null, async () => { try { setAccount(await cloakIpc.disconnectRegentsAccount()); onAnnounce?.("Disconnected Regents account"); } catch { await refresh(); } })} />,
              }]} />
              <p className="text-[12px] leading-relaxed text-sec">Everystate TLA+ and OpenShell Z3 checks run in the repository&apos;s formal/ suite at build and review time, not inside this app at runtime. Bounded models verify stated invariants within each spec&apos;s bounds across shared core, Sealed VM, and Mac components; they do not prove the compiled code bug-free or replace a security audit.</p>
              <Disclosure title="Details" open={openDisc.checks} onToggle={() => setOpenDisc((p) => ({ ...p, checks: !p.checks }))}>
                <ul className="space-y-2">{FORMAL_CHECKS.map(([t, spec, scope, covers]) => <li key={t} className="space-y-1 rounded-[7px] bg-subtle border border-hairline p-2.5"><div className="flex flex-wrap items-center gap-2 text-[12px]"><span className="font-semibold">{t}</span><span className="font-mono text-[10.5px] text-muted">{spec}</span><StatusPill tone="neutral">{scope}</StatusPill></div><p className="text-[11.5px] leading-relaxed text-sec">{covers}</p></li>)}</ul>
              </Disclosure>
            </SectionCard>

            <SectionCard title="Expiry" icon={<Bell aria-hidden="true" className="h-3.5 w-3.5 text-sec" />} className="space-y-2.5" actions={<ActionBtn busy={act.isBusy("expiry")} label="Test Alert" busyLabel="Testing…" onClick={() => runSlot("expiry", "exp", async () => { const res = await cloakIpc.sendExpiryTestAlert(); setNotes((p) => ({ ...p, exp: { tone: res.ok ? "green" : "amber", text: res.message } })); if (res.ok) await refresh(); })} />}>
              <div className="flex flex-wrap items-center gap-2"><StatusPill tone={expTone}>{expPill}</StatusPill><span className="min-w-0 text-[12px] text-sec [overflow-wrap:anywhere]">{expText}</span></div>
              <KvList rows={[{ label: "Reminders", value: care.detail, badge: <StatusPill tone={schedTone}>{schedLabel}</StatusPill> }, { label: "Auto-withdraw", value: care.autoWithdrawBeforeExpiry ? "3 days before expiry while running" : "Off (enable in zkAPI wallet)", badge: <StatusPill tone={care.autoWithdrawBeforeExpiry ? "green" : "neutral"}>{care.autoWithdrawBeforeExpiry ? "On (3 days before)" : "Off"}</StatusPill> }]} />
              <ReminderList items={care.reminders} />
              {care.veniceKeyExpiry && (() => { const v = care.veniceKeyExpiry, [vl, vt] = EXP_PILL[v.status]; return <SubtlePanel className="space-y-1.5 p-2.5"><div className="flex flex-wrap items-center justify-between gap-2 text-[12px]"><span className="font-semibold">Venice API key expiry</span><StatusPill tone={vt}>{vl}</StatusPill></div><p className="text-[11.5px] text-sec [overflow-wrap:anywhere]" title={v.detail}>Expires <span className="tabular-nums">{formatDateTime(v.expiresAt, { dateStyle: "medium" })}</span> · {v.detail}</p><ReminderList items={v.reminders} prefix="venice-" /></SubtlePanel>; })()}
              <p className="text-[12px] leading-relaxed text-sec">Cloak schedules {isLinux ? "native systemd user timers" : "Windows notifications"} 10, 5, 2, and 1 day before a zkAPI deposit expires (and 7 days and 24 hours before an expiring Venice API key) so alerts arrive even when Cloak is closed. Test Alert verifies that {isLinux ? "your desktop" : "Windows"} allows alerts from Cloak.</p>
              <NoteLine note={notes.exp ?? null} />
            </SectionCard>

            <SectionCard title="Receipts" icon={<FileCheck2 aria-hidden="true" className="h-3.5 w-3.5 text-sec" />} className="space-y-2.5"
              actions={<>
                <ActionBtn busy={act.isBusy("verify")} icon={<FileSearch aria-hidden="true" className="h-3.5 w-3.5" />} label="Check integrity…" busyLabel="Checking…" onClick={() => runSlot("verify", "rcpt", async () => { const res = await cloakIpc.verifyTrustReceiptFile(); if (res) setNotes((p) => ({ ...p, rcpt: verifyNote(res) })); })} />
                <ActionBtn busy={act.isBusy("export")} primary icon={<FileDown aria-hidden="true" className="h-3.5 w-3.5" />} label="Export…" busyLabel="Saving…" onClick={() => runSlot("export", "rcpt", async () => { const saved = await cloakIpc.exportTrustReceiptBundle(); if (saved) { setNotes((p) => ({ ...p, rcpt: { tone: "green", text: `Saved ${saved.fileName} with ${plural(saved.entryCount, "receipt", "receipts")}, SHA-256 ${saved.bundleSha256.slice(0, 12)}…` } })); onAnnounce?.(`Saved ${saved.fileName}`); } })} />
              </>}>
              <div><p className="text-[13px] font-medium">{plural(snapshot.receipts.length, "cloud receipt", "cloud receipts")} since Cloak started</p><p className="text-[12px] text-sec">Each receipt says where a message went and how, with an unkeyed SHA-256 integrity digest (not cryptographically signed). Never the message, secrets or masked details. Receipts are kept until Cloak quits.</p></div>
              {snapshot.receipts.length > 0 && (
                <ul className="space-y-1.5 pt-1">
                  {snapshot.receipts.slice(0, RECEIPTS_SHOWN).map((r) => { const sig = r.nearSignature?.kind ? RECEIPT_SIG[r.nearSignature.kind] : null; return (
                    <li key={r.receiptID} className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] bg-subtle border border-hairline px-2.5 py-2">
                      <div className="min-w-0"><p className="truncate text-[12px] font-medium" title={`${r.providerName} · ${r.modelName}`}>{r.providerName} · {r.modelName}</p><p className="truncate text-[11.5px] text-sec" title={r.destination}>{r.destination}</p><p className="text-[11px] tabular-nums text-muted">{[r.transport, formatRelativeTime(r.sentAt), r.rewrittenLocally && "Rewritten", r.replacementCount > 0 && `${r.replacementCount} masked`, receiptUsage(r.usage)].filter(Boolean).join(" · ")}</p></div>
                      {sig && <StatusPill tone={sig[1]}>{sig[0]}</StatusPill>}
                    </li>
                  ); })}
                  {hidden > 0 && <li className="text-[11.5px] text-muted">{plural(hidden, "earlier receipt", "earlier receipts")} also go in the export.</li>}
                </ul>
              )}
              <NoteLine note={notes.rcpt ?? null} />
            </SectionCard>
          </div>
        );
      })() : loadError ? <div className="space-y-3 py-4"><p className="text-[13px] text-err">{loadError}</p><button type="button" className="cloak-btn-secondary" onClick={() => void refresh()}>Retry</button></div> : <div className="flex items-center gap-2 py-8 text-[13px] text-sec"><LoaderCircle aria-hidden="true" className="h-4 w-4 animate-spin" /><span>Checking…</span></div>}
      <div className="mt-4 flex items-center justify-end gap-2 pt-3 border-t border-hairline"><button type="button" className="cloak-btn-primary" onClick={onClose}>Done</button></div>
    </Modal>
  );
}
