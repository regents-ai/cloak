import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { KeyRound, Plus, QrCode, RefreshCw, Server, ShieldCheck, Smartphone, Trash2, Unlink, Wifi } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, ConfirmActionBar, CopyButton, FormRow, QrCodeSvg, SectionCard, ShowMoreFooter, SubtlePanel, useQuoteCountdown } from "./primitives";
import { formatCountdown } from "../lib/format";
import { useAsyncAction, usePolling, useTauriEvent } from "../lib/hooks";
import { cloakIpc, plural } from "../lib/ipc";
import type { MeshPeerConfigDto, PhoneCompanionStatusDto, PhonePairingInviteDto } from "../types/cloak";
import { type CloakPlatform, deviceNoun } from "../lib/platform";

const EMPTY_MESH = { id: "", name: "", baseUrl: "", spkiSha256Pin: "", ed25519PubkeyHex: "", tailscaleHost: "" };
const MESH_FIELDS: [keyof typeof EMPTY_MESH, string, string, string, boolean, boolean][] = [
  ["id", "Peer ID", "mesh-peer-id", "home-gpu-4090", true, true], ["name", "Display name", "mesh-peer-name", "Home RTX 4090", false, false],
  ["baseUrl", "HTTPS Mesh URL", "mesh-peer-url", "https://gpu-rig.tailnet.ts.net:9443", true, false], ["spkiSha256Pin", "TLS SPKI SHA-256 Pin (64 hex)", "mesh-peer-spki", "64 lowercase hex characters", true, false],
  ["ed25519PubkeyHex", "Ed25519 Public Key (64 hex)", "mesh-peer-ed25519", "64 lowercase hex characters", true, false], ["tailscaleHost", "Optional Tailscale Hostname", "mesh-peer-ts", "gpu-rig.tailnet.ts.net", true, false],
];
const ItemList = ({ title, rows }: { title?: string; rows: Array<{ key: string; primary: ReactNode; secondary?: ReactNode; mono?: boolean; action: ReactNode }> }) => (
  <div className="space-y-1.5">{title && <p className="text-[12px] font-medium text-sec">{title}</p>}<ul className="space-y-1.5">{rows.map((r) => <li key={r.key} className="flex flex-wrap items-center justify-between gap-2 rounded-[6px] border border-hairline bg-subtle px-3 py-2 text-[12px]"><div className="min-w-0 flex-1">{typeof r.primary === "string" ? <p className="truncate font-medium" title={r.primary}>{r.primary}</p> : <div className="min-w-0 font-medium">{r.primary}</div>}{r.secondary && <p className={`truncate text-[11px] text-muted ${r.mono ? "font-mono-cloak" : ""}`} title={typeof r.secondary === "string" ? r.secondary : undefined}>{r.secondary}</p>}</div>{r.action}</li>)}</ul></div>
);

export function PhoneCompanionCard({ platform, onAnnounce, openPairModalSeq = 0 }: { platform: CloakPlatform; onAnnounce: (msg: string) => void; openPairModalSeq?: number }) {
  const [status, setStatus] = useState<PhoneCompanionStatusDto | null>(null), [meshPeers, setMeshPeers] = useState<MeshPeerConfigDto[]>([]);
  const [modal, setModal] = useState<null | "pair" | "guardian" | "mesh">(null), [invite, setInvite] = useState<PhonePairingInviteDto | null>(null);
  const [tailscale, setTailscale] = useState(""), [confirmDisconnect, setConfirmDisconnect] = useState(false), [guardian, setGuardian] = useState({ pass: "", confirm: "" }), [meshForm, setMeshForm] = useState(EMPTY_MESH), pollingRef = useRef(false), statusSeqRef = useRef(0), inviteGenRef = useRef(0);
  const [approvalsLimit, setApprovalsLimit] = useState(50), [inboxLimit, setInboxLimit] = useState(50);

  const loadStatus = useCallback(async (sync = false) => {
    const seq = ++statusSeqRef.current, invGen = inviteGenRef.current;
    try {
      const next = await cloakIpc.getPhoneCompanionStatus(sync);
      if (statusSeqRef.current !== seq) return;
      setStatus(next); setTailscale((p) => p || (next.savedTailscaleOrigin ?? ""));
      if (!next.inviting && !next.pendingDeviceName && inviteGenRef.current === invGen) setInvite(null);
    } catch { /* keep last */ }
  }, []);
  const loadPeers = useCallback(async () => { try { setMeshPeers(await cloakIpc.listMeshPeers()); } catch { /* keep last */ } }, []);
  useEffect(() => { void loadStatus(false); void loadPeers(); }, [loadStatus, loadPeers]);
  useEffect(() => { if (openPairModalSeq > 0) { cardAct.clearError(); setModal("pair"); } }, [openPairModalSeq]);
  useTauriEvent(cloakIpc.onPhoneCompanionUpdated, () => { void loadStatus(false); void loadPeers(); });

  const { secondsLeft, expired: inviteExpired } = useQuoteCountdown(invite ? Math.floor(Date.parse(invite.expiresAt) / 1000) || null : null);
  const pairedName = status?.pairedDeviceName ?? null, pendingName = status?.pendingDeviceName ?? null;
  usePolling(!pairedName && Boolean(pendingName || status?.inviting || (modal === "pair" && invite && !inviteExpired)), 2000, async () => { if (pollingRef.current) return; pollingRef.current = true; try { await loadStatus(false); } finally { pollingRef.current = false; } });

  const cardAct = useAsyncAction(async (fn: () => Promise<void>) => fn()), meshAct = useAsyncAction(async (fn: () => Promise<void>) => fn());
  const guardianAct = useAsyncAction(async () => {
    if (guardian.pass.trim().length < 12) throw new Error("Use a recovery passphrase of at least 12 characters.");
    if (guardian.pass !== guardian.confirm) throw new Error("Passphrases do not match.");
    setStatus(await cloakIpc.stagePhoneGuardianVault(guardian.pass)); setGuardian({ pass: "", confirm: "" }); setModal(null); onAnnounce("Encrypted .cloakvault recovery envelope staged for iPhone Guardian.");
  });
  const runPhone = (fn: () => Promise<PhoneCompanionStatusDto>, msg: string, after?: () => void) => void cardAct.run(async () => { const seq = ++statusSeqRef.current; const next = await fn(); if (statusSeqRef.current === seq) setStatus(next); after?.(); onAnnounce(msg); });
  const createInvite = () => void cardAct.run(async () => {
    const gen = ++inviteGenRef.current; statusSeqRef.current += 1;
    const created = await cloakIpc.createPhonePairingInvite(tailscale.trim() || null);
    if (inviteGenRef.current !== gen) return;
    setInvite(created); await loadStatus(false);
  });
  const revoke = () => runPhone(() => cloakIpc.revokePhonePairing(), "Disconnected iPhone companion.", () => { inviteGenRef.current += 1; setInvite(null); setConfirmDisconnect(false); });
  const approve = () => runPhone(() => cloakIpc.approvePhonePairing(status!.requestId!), `Paired ${pendingName} as Cloak Companion.`, () => { inviteGenRef.current += 1; setInvite(null); setModal(null); });
  const closePairModal = () => { statusSeqRef.current += 1; setModal(null); };
  const closeGuardian = () => { setModal(null); setGuardian({ pass: "", confirm: "" }); guardianAct.clearError(); };
  const noun = deviceNoun(platform), pendingApprovals = (status?.approvals ?? []).filter((a) => a.status === "pending");

  return (
    <>
      <SectionCard headingId="phone-companion-heading" title="iPhone Companion" className="p-5 space-y-3.5"
        badge={<span className="rounded-full bg-subtle border border-hairline px-2 py-0.5 text-[11px] font-medium text-sec">Regents iOS 3.0</span>}
        subtitle={<>Pair Regents Mobile on iPhone over local Wi-Fi or Tailscale for read-only local wallet visibility, local-model Chat Continuity on this {noun}, Face ID co-sign approvals, and encrypted <code className="font-mono-cloak">.cloakvault</code> Guardian backup.</>}
        actions={pairedName ? <StatusPill tone="green" icon={<Smartphone aria-hidden="true" className="h-3 w-3" />}>Paired</StatusPill> : pendingName ? <StatusPill tone="amber" icon={<Smartphone aria-hidden="true" className="h-3 w-3" />}>Awaiting approval</StatusPill> : <StatusPill tone="neutral">Not paired</StatusPill>}>
        {status?.detectedLanOrigin && <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-[12px] text-sec"><span className="inline-flex min-w-0 items-center gap-1.5 [overflow-wrap:anywhere]"><Wifi aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>LAN ready · <code className="font-mono-cloak [overflow-wrap:anywhere]">{status.detectedLanOrigin}</code></span></span>{status.savedTailscaleOrigin && <span className="min-w-0 font-mono-cloak text-[11.5px] text-muted [overflow-wrap:anywhere]">Failover: {status.savedTailscaleOrigin}</span>}</SubtlePanel>}
        {pendingName && status?.requestId && <AlertBanner tone="warn" actions={<><button type="button" className="cloak-btn-secondary" disabled={cardAct.busy} onClick={revoke}>Decline</button><button type="button" className="cloak-btn-primary" disabled={cardAct.busy} onClick={approve}>Allow iPhone</button></>}><p className="text-[12.5px] font-medium">Allow <strong>{pendingName}</strong> to connect as your Cloak companion?</p></AlertBanner>}

        {pairedName ? (
          <div className="space-y-3 pt-1">
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
              <div className="min-w-0 flex-1 space-y-0.5"><p className="truncate text-[13.5px] font-semibold" title={pairedName}>{pairedName}</p><p className="text-[11.5px] text-muted">Signed read-only wallet summary &amp; local-model Chat Continuity active</p></div>
              <div className="flex shrink-0 items-center gap-2">
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={cardAct.busy} onClick={() => runPhone(() => cloakIpc.getPhoneCompanionStatus(true), "iPhone Companion refreshed")}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${cardAct.busy ? "animate-spin" : ""}`} />Refresh</button>
                {confirmDisconnect ? <><button type="button" className="cloak-btn-secondary" disabled={cardAct.busy} onClick={() => setConfirmDisconnect(false)}>Cancel</button><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-err" disabled={cardAct.busy} onClick={revoke}>Confirm Disconnect</button></> : <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={cardAct.busy} onClick={() => setConfirmDisconnect(true)}><Unlink aria-hidden="true" className="h-3.5 w-3.5" />Disconnect</button>}
              </div>
            </SubtlePanel>
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
              <div className="flex min-w-0 flex-1 items-center gap-2 text-[12.5px]"><ShieldCheck aria-hidden="true" className={`h-4 w-4 shrink-0 ${status?.hasGuardianBundle ? "text-ok" : "text-muted"}`} /><span className="min-w-0 [overflow-wrap:anywhere]">{status?.hasGuardianBundle ? "Encrypted .cloakvault Guardian backup synced to iPhone" : "iPhone Guardian backup not staged yet"}</span></div>
              <div className="flex shrink-0 items-center gap-2">
                {status?.hasGuardianBundle && <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" disabled={cardAct.busy} onClick={() => runPhone(() => cloakIpc.clearPhoneGuardianVault(), "Cleared staged iPhone Guardian vault envelope.")}><Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Clear</button>}
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={cardAct.busy} onClick={() => { guardianAct.clearError(); setModal("guardian"); }}><KeyRound aria-hidden="true" className="h-3.5 w-3.5" />{status?.hasGuardianBundle ? "Update Guardian…" : "Sync .cloakvault…"}</button>
              </div>
            </SubtlePanel>
            {pendingApprovals.length > 0 && <>
              <ItemList title="Waiting for Face ID on iPhone" rows={pendingApprovals.slice(0, approvalsLimit).map((r) => ({ key: r.id, primary: r.title, secondary: `${r.formattedAmount} · ${r.reason}`, action: <button type="button" className="cloak-btn-secondary shrink-0" disabled={cardAct.busy} onClick={() => runPhone(() => cloakIpc.cancelPhoneApproval(r.id), "Cancelled remote Face ID approval request.")}>Cancel</button> }))} />
              <ShowMoreFooter shown={approvalsLimit} total={pendingApprovals.length} onMore={() => setApprovalsLimit((n) => n + 50)} />
            </>}
            {(status?.inbox.length ?? 0) > 0 && <>
              <ItemList title="Received chats from iPhone" rows={status!.inbox.slice(0, inboxLimit).map((i) => ({ key: i.id, primary: `${i.title} (${plural(i.messageCount, "message", "messages")})`, secondary: i.preview || undefined, action: <button type="button" className="cloak-btn-secondary shrink-0" disabled={cardAct.busy} onClick={() => runPhone(() => cloakIpc.ackPhoneTransfer(i.id), "Dismissed received iPhone chat transfer.")}>Dismiss</button> }))} />
              <ShowMoreFooter shown={inboxLimit} total={status!.inbox.length} onMore={() => setInboxLimit((n) => n + 50)} />
            </>}
          </div>
        ) : <div className="flex flex-wrap items-center justify-between gap-3 pt-1"><span className="text-[12px] text-muted">Scan once with Regents Mobile on the same Wi-Fi. No account required.</span><button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5" disabled={!(status?.available ?? true) || cardAct.busy} onClick={() => { cardAct.clearError(); setModal("pair"); }}><QrCode aria-hidden="true" className="h-3.5 w-3.5" />Pair iPhone…</button></div>}

        <div className="space-y-2.5 border-t border-hairline pt-3">
          <div className="flex flex-wrap items-center justify-between gap-2"><div className="min-w-0 flex-1"><p className="text-[13px] font-semibold">Cloak Mesh · Desktop &amp; GPU Rigs</p><p className="text-[11.5px] text-sec">Pair a remote Cloak Desktop or headless GPU host over pinned TLS 1.3 + Ed25519 Tailscale while keeping Privacy Shield local.</p></div><button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1" disabled={meshAct.busy} onClick={() => { meshAct.clearError(); setModal("mesh"); }}><Plus aria-hidden="true" className="h-3.5 w-3.5" />Pair GPU Rig…</button></div>
          {!meshPeers.length ? <p className="text-[12px] text-muted">No desktop mesh peers paired yet.</p> : (
            <ItemList rows={meshPeers.map((peer) => ({
              key: peer.id, mono: true, secondary: `${peer.baseUrl} · spki:${peer.spkiSha256Pin.slice(0, 12)}…`,
              primary: <div className="flex min-w-0 items-center gap-1.5"><Server aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" /><span className="min-w-0 truncate" title={peer.name}>{peer.name}</span><StatusPill tone={peer.enabled ? "green" : "neutral"}>{peer.enabled ? "Pinned TLS" : "Disabled"}</StatusPill></div>,
              action: <button type="button" className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1" disabled={meshAct.busy} onClick={() => void meshAct.run(async () => { await cloakIpc.unpairMeshPeer(peer.id); await loadPeers(); onAnnounce(`Unpaired Cloak Mesh peer ${peer.name}.`); })}><Unlink aria-hidden="true" className="h-3 w-3" />Unpair</button>,
            }))} />
          )}
        </div>
        {(cardAct.error || meshAct.error || status?.problem) && <p role="alert" className="text-[12px] text-err">{cardAct.error ?? meshAct.error ?? status?.problem}</p>}
      </SectionCard>

      <Modal open={modal === "mesh"} title="Pair Cloak Mesh Desktop / GPU Rig" onClose={() => setModal(null)} maxWidth="max-w-md">
        <div className="space-y-3">
          <p className="text-[12px] text-sec">Requires credential-free <code className="font-mono-cloak">https://</code> with a 64-hex TLS 1.3 SPKI pin and Ed25519 public key.</p>
          {MESH_FIELDS.map(([key, label, id, ph, mono, auto]) => <FormRow key={key} label={label} htmlFor={id}><input id={id} type={key === "baseUrl" ? "url" : "text"} maxLength={key === "spkiSha256Pin" || key === "ed25519PubkeyHex" ? 64 : undefined} value={meshForm[key]} onChange={(e) => setMeshForm((p) => ({ ...p, [key]: e.target.value }))} placeholder={ph} className={`cloak-input w-full${mono ? " font-mono-cloak" : ""}`} data-autofocus={auto || undefined} /></FormRow>)}
          {meshAct.error && <p role="alert" className="text-[12px] text-err">{meshAct.error}</p>}
          <ConfirmActionBar confirmLabel="Pair Peer" busyLabel="Pairing…" busy={meshAct.busy} onCancel={() => setModal(null)} onConfirm={() => void meshAct.run(async () => { const peer = await cloakIpc.pairMeshPeer({ id: meshForm.id.trim(), name: meshForm.name.trim(), baseUrl: meshForm.baseUrl.trim(), spkiSha256Pin: meshForm.spkiSha256Pin.trim(), ed25519PubkeyHex: meshForm.ed25519PubkeyHex.trim(), tailscaleHost: meshForm.tailscaleHost.trim() || null, enabled: true }); setModal(null); setMeshForm(EMPTY_MESH); await loadPeers(); onAnnounce(`Paired Cloak Mesh peer ${peer.name}.`); })} />
        </div>
      </Modal>

      <Modal open={modal === "pair"} title="Pair Regents Mobile (iPhone)" onClose={closePairModal} maxWidth="max-w-md">
        <div className="space-y-4">
          <ol className="list-decimal space-y-1 pl-4 text-[12.5px] leading-relaxed text-sec"><li>Open <strong>Regents Mobile</strong> on your iPhone on the same Wi-Fi (or add a Tailscale HTTPS address below for remote access).</li><li>Click <strong>Create five-minute pairing QR</strong> below.</li><li>Tap <strong>Scan QR</strong> in Regents Mobile, then click <strong>Allow iPhone</strong> here.</li></ol>
          <FormRow label="Optional Tailscale HTTPS address" htmlFor="phone-tailscale-origin"><input id="phone-tailscale-origin" type="url" maxLength={512} value={tailscale} onChange={(e) => setTailscale(e.target.value)} placeholder="https://my-pc.tailnet.ts.net:8443" className="cloak-input font-mono-cloak w-full" /></FormRow>
          {invite && !inviteExpired ? (
            <div className="flex flex-col items-center gap-3">
              <QrCodeSvg value={invite.url} size={196} ariaLabel="QR code to pair Regents Mobile on iPhone with this Cloak companion" />
              <div className="flex items-center gap-2 text-[12px] text-sec"><span>5-minute single-use invite</span><span aria-hidden="true">·</span><span className="tabular-nums font-medium">Expires in {formatCountdown(secondsLeft)}</span></div>
              <CopyButton value={invite.url} label="Copy pairing link" copiedLabel="Copied pairing link" onAnnounce={onAnnounce} announceMsg="Copied iPhone pairing link." />
            </div>
          ) : (
            <div className="flex justify-center pt-1">
              <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={cardAct.busy} onClick={createInvite} data-autofocus>
                <QrCode aria-hidden="true" className="h-3.5 w-3.5" />{cardAct.busy ? "Creating pairing QR…" : "Create five-minute pairing QR"}
              </button>
            </div>
          )}
          {pendingName && status?.requestId && <AlertBanner tone="warn" actions={<button type="button" className="cloak-btn-primary" disabled={cardAct.busy} onClick={approve}>Allow iPhone</button>}><span className="text-[12.5px] font-medium">Approve {pendingName}?</span></AlertBanner>}
          {cardAct.error && <p role="alert" className="text-[12px] text-err">{cardAct.error}</p>}
          <div className="flex items-center justify-end gap-2 pt-1">{invite && <button type="button" className="cloak-btn-secondary" disabled={cardAct.busy} onClick={createInvite}>Regenerate QR</button>}<button type="button" className="cloak-btn-secondary" onClick={closePairModal}>Close</button></div>
        </div>
      </Modal>

      <Modal open={modal === "guardian"} title="Sync .cloakvault to iPhone Guardian" onClose={closeGuardian} maxWidth="max-w-md">
        <div className="space-y-3.5">
          <p className="text-[12.5px] leading-relaxed text-sec">Encrypts your local wallets with PBKDF2-HMAC-SHA512 (600,000 rounds) and ChaCha20-Poly1305 before staging the ciphertext for your paired iPhone&apos;s Face ID Keychain. Plaintext private keys never leave this {noun}.</p>
          {([["pass", "Recovery passphrase (12+ characters)", "guardian-passphrase", "At least 12 characters", true], ["confirm", "Confirm passphrase", "guardian-passphrase-confirm", "Re-enter passphrase", false]] as const).map(([k, label, id, ph, auto]) => <FormRow key={k} label={label} htmlFor={id}><input id={id} type="password" value={guardian[k]} onChange={(e) => setGuardian((p) => ({ ...p, [k]: e.target.value }))} placeholder={ph} className="cloak-input w-full" data-autofocus={auto || undefined} /></FormRow>)}
          {guardianAct.error && <p role="alert" className="text-[12px] text-err">{guardianAct.error}</p>}
          <ConfirmActionBar confirmLabel="Stage Guardian Backup" busyLabel="Encrypting…" busy={guardianAct.busy} onCancel={closeGuardian} onConfirm={() => void guardianAct.run()} />
        </div>
      </Modal>
    </>
  );
}
