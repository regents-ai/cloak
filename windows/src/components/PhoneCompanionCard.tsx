import { useCallback, useEffect, useRef, useState } from "react";
import { KeyRound, Plus, QrCode, RefreshCw, Server, ShieldCheck, Smartphone, Trash2, Unlink, Wifi } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, CopyButton, FormRow, QrCodeSvg, SubtlePanel } from "./primitives";
import { errText } from "../lib/format";
import { useTauriEvent } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import type { MeshPeerConfigDto, PhoneCompanionStatusDto, PhonePairingInviteDto } from "../types/cloak";
import { type CloakPlatform, deviceNoun } from "../lib/platform";

interface PhoneCompanionCardProps { platform: CloakPlatform; onAnnounce: (msg: string) => void; openPairModalSeq?: number }
const EMPTY_MESH = { id: "", name: "", baseUrl: "", spkiSha256Pin: "", ed25519PubkeyHex: "", tailscaleHost: "" };
const MESH_FIELDS: [keyof typeof EMPTY_MESH, string, string, string, boolean, boolean][] = [
  ["id", "Peer ID", "mesh-peer-id", "home-gpu-4090", true, true],
  ["name", "Display name", "mesh-peer-name", "Home RTX 4090", false, false],
  ["baseUrl", "HTTPS Mesh URL", "mesh-peer-url", "https://gpu-rig.tailnet.ts.net:9443", true, false],
  ["spkiSha256Pin", "TLS SPKI SHA-256 Pin (64 hex)", "mesh-peer-spki", "64 lowercase hex characters", true, false],
  ["ed25519PubkeyHex", "Ed25519 Public Key (64 hex)", "mesh-peer-ed25519", "64 lowercase hex characters", true, false],
  ["tailscaleHost", "Optional Tailscale Hostname", "mesh-peer-ts", "gpu-rig.tailnet.ts.net", true, false],
];

function formatCountdown(expiresAtIso: string, nowMs: number) {
  const target = Date.parse(expiresAtIso);
  if (Number.isNaN(target)) return { text: "5:00", expired: false };
  const s = Math.max(0, Math.floor((target - nowMs) / 1000));
  return { text: `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`, expired: s === 0 };
}

export function PhoneCompanionCard({ platform, onAnnounce, openPairModalSeq = 0 }: PhoneCompanionCardProps) {
  const [status, setStatus] = useState<PhoneCompanionStatusDto | null>(null);
  const [pairModalOpen, setPairModalOpen] = useState(false);
  const [tailscaleInput, setTailscaleInput] = useState("");
  const [invite, setInvite] = useState<PhonePairingInviteDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [modalError, setModalError] = useState<string | null>(null);
  const [confirmDisconnect, setConfirmDisconnect] = useState(false);
  const [guardianModalOpen, setGuardianModalOpen] = useState(false);
  const [guardianPassphrase, setGuardianPassphrase] = useState("");
  const [guardianConfirm, setGuardianConfirm] = useState("");
  const [guardianError, setGuardianError] = useState<string | null>(null);
  const [guardianBusy, setGuardianBusy] = useState(false);
  const [meshPeers, setMeshPeers] = useState<MeshPeerConfigDto[]>([]);
  const [meshModalOpen, setMeshModalOpen] = useState(false);
  const [meshBusy, setMeshBusy] = useState(false);
  const [meshError, setMeshError] = useState<string | null>(null);
  const [meshForm, setMeshForm] = useState(EMPTY_MESH);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const mountedRef = useRef(true), busyRef = useRef(false), guardianBusyRef = useRef(false), meshBusyRef = useRef(false), pollingRef = useRef(false);

  useEffect(() => { mountedRef.current = true; return () => { mountedRef.current = false; }; }, []);

  const loadStatus = useCallback(async (syncWallets = false) => {
    try {
      const next = await cloakIpc.getPhoneCompanionStatus(syncWallets);
      if (!mountedRef.current) return;
      setStatus(next); setTailscaleInput((prev) => prev || (next.savedTailscaleOrigin ?? ""));
      if (!next.inviting && !next.pendingDeviceName) setInvite(null);
    } catch { /* keep last known local status */ }
  }, []);

  const loadMeshPeers = useCallback(async () => {
    try { const next = await cloakIpc.listMeshPeers(); if (mountedRef.current) setMeshPeers(next); } catch { /* keep last known peers */ }
  }, []);

  useEffect(() => { void loadStatus(false); void loadMeshPeers(); }, [loadStatus, loadMeshPeers]);
  useEffect(() => {
    if (openPairModalSeq > 0) {
      setModalError(null);
      setPairModalOpen(true);
    }
  }, [openPairModalSeq]);
  useTauriEvent(cloakIpc.onPhoneCompanionUpdated, () => { void loadStatus(false); void loadMeshPeers(); });

  const pairedName = status?.pairedDeviceName ?? null;
  const inviteExpired = invite ? formatCountdown(invite.expiresAt, nowMs).expired : false;

  useEffect(() => {
    if (!invite || inviteExpired) return;
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [invite, inviteExpired]);

  useEffect(() => {
    if (pairedName || !(status?.pendingDeviceName || status?.inviting || (pairModalOpen && invite && !inviteExpired))) return;
    let active = true, timer: number | undefined;
    const tick = () => {
      timer = window.setTimeout(async () => {
        if (!active) return;
        if (!pollingRef.current) { pollingRef.current = true; try { await loadStatus(false); } finally { pollingRef.current = false; } }
        if (active) tick();
      }, 2000);
    };
    tick();
    return () => { active = false; if (timer !== undefined) window.clearTimeout(timer); };
  }, [pairedName, pairModalOpen, invite, inviteExpired, status?.pendingDeviceName, status?.inviting, loadStatus]);

  const runAction = async (fn: () => Promise<PhoneCompanionStatusDto>, msg: string, after?: (next: PhoneCompanionStatusDto) => void) => {
    if (busyRef.current) return;
    busyRef.current = true; setBusy(true); setError(null); setModalError(null);
    try {
      const next = await fn();
      if (!mountedRef.current) return;
      setStatus(next); after?.(next); onAnnounce(msg);
    } catch (err) {
      if (mountedRef.current) { const m = errText(err); setError(m); setModalError(m); }
    } finally { busyRef.current = false; if (mountedRef.current) setBusy(false); }
  };

  const handleCreateInvite = async () => {
    if (busyRef.current) return;
    busyRef.current = true; setBusy(true); setModalError(null); setError(null);
    try {
      const nextInvite = await cloakIpc.createPhonePairingInvite(tailscaleInput.trim() || null);
      if (!mountedRef.current) return;
      setInvite(nextInvite); setNowMs(Date.now()); await loadStatus(false);
    } catch (err) { if (mountedRef.current) setModalError(errText(err)); }
    finally { busyRef.current = false; if (mountedRef.current) setBusy(false); }
  };

  const handleStageGuardian = async () => {
    if (guardianBusyRef.current) return;
    setGuardianError(null);
    if (guardianPassphrase.trim().length < 12) return setGuardianError("Use a recovery passphrase of at least 12 characters.");
    if (guardianPassphrase !== guardianConfirm) return setGuardianError("Passphrases do not match.");
    guardianBusyRef.current = true; setGuardianBusy(true);
    try {
      const next = await cloakIpc.stagePhoneGuardianVault(guardianPassphrase);
      if (!mountedRef.current) return;
      setStatus(next); setGuardianPassphrase(""); setGuardianConfirm(""); setGuardianModalOpen(false);
      onAnnounce("Encrypted .cloakvault recovery envelope staged for iPhone Guardian.");
    } catch (err) { if (mountedRef.current) setGuardianError(errText(err)); }
    finally { guardianBusyRef.current = false; if (mountedRef.current) setGuardianBusy(false); }
  };

  const handlePairMeshPeer = async () => {
    if (meshBusyRef.current) return;
    meshBusyRef.current = true; setMeshBusy(true); setMeshError(null);
    try {
      const peer = await cloakIpc.pairMeshPeer({
        id: meshForm.id.trim(), name: meshForm.name.trim(), baseUrl: meshForm.baseUrl.trim(),
        spkiSha256Pin: meshForm.spkiSha256Pin.trim(), ed25519PubkeyHex: meshForm.ed25519PubkeyHex.trim(),
        tailscaleHost: meshForm.tailscaleHost.trim() || null, enabled: true,
      });
      if (!mountedRef.current) return;
      setMeshModalOpen(false); setMeshForm(EMPTY_MESH); await loadMeshPeers();
      onAnnounce(`Paired Cloak Mesh peer ${peer.name}.`);
    } catch (err) { if (mountedRef.current) setMeshError(errText(err)); }
    finally { meshBusyRef.current = false; if (mountedRef.current) setMeshBusy(false); }
  };

  const handleUnpairMeshPeer = async (peer: MeshPeerConfigDto) => {
    if (meshBusyRef.current) return;
    meshBusyRef.current = true; setMeshBusy(true); setError(null);
    try { await cloakIpc.unpairMeshPeer(peer.id); if (mountedRef.current) { await loadMeshPeers(); onAnnounce(`Unpaired Cloak Mesh peer ${peer.name}.`); } }
    catch (err) { if (mountedRef.current) setError(errText(err)); }
    finally { meshBusyRef.current = false; if (mountedRef.current) setMeshBusy(false); }
  };

  const noun = deviceNoun(platform), available = status?.available ?? true, pendingName = status?.pendingDeviceName ?? null;
  const pendingApprovals = (status?.approvals ?? []).filter((a) => a.status === "pending");
  const countdown = invite ? formatCountdown(invite.expiresAt, nowMs) : null;
  const revokePairing = () => void runAction(() => cloakIpc.revokePhonePairing(), "Disconnected iPhone companion.", () => { setInvite(null); setConfirmDisconnect(false); });
  const approvePairing = () => void runAction(() => cloakIpc.approvePhonePairing(status!.requestId!), `Paired ${pendingName} as Cloak Companion.`, () => { setInvite(null); setPairModalOpen(false); });

  return (
    <>
      <section aria-labelledby="phone-companion-heading" className="cloak-card p-5 space-y-3.5">
        <div className="flex items-start justify-between gap-3">
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <h2 id="phone-companion-heading" className="text-[15px] font-semibold tracking-tight">iPhone Companion</h2>
              <span className="rounded-full bg-subtle border border-hairline px-2 py-0.5 text-[11px] font-medium text-sec">Regents iOS 3.0</span>
            </div>
            <p className="text-[12.5px] leading-relaxed text-sec">
              Pair Regents Mobile on iPhone over local Wi-Fi or Tailscale for read-only local wallet visibility, local-model Chat Continuity on this {noun}, Face ID co-sign approvals, and encrypted <code className="font-mono-cloak">.cloakvault</code> Guardian backup.
            </p>
          </div>
          <div className="shrink-0 whitespace-nowrap">
            {pairedName ? <StatusPill tone="green" icon={<Smartphone aria-hidden="true" className="h-3 w-3" />}>Paired</StatusPill>
              : pendingName ? <StatusPill tone="amber" icon={<Smartphone aria-hidden="true" className="h-3 w-3" />}>Awaiting approval</StatusPill>
              : <StatusPill tone="neutral">Not paired</StatusPill>}
          </div>
        </div>

        {status?.detectedLanOrigin && (
          <SubtlePanel className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-[12px] text-sec">
            <span className="inline-flex items-center gap-1.5"><Wifi aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /><span>LAN ready · <code className="font-mono-cloak">{status.detectedLanOrigin}</code></span></span>
            {status.savedTailscaleOrigin && <span className="font-mono-cloak text-[11.5px] text-muted">Failover: {status.savedTailscaleOrigin}</span>}
          </SubtlePanel>
        )}

        {pendingName && status?.requestId && (
          <AlertBanner tone="warn" actions={<>
            <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={revokePairing}>Decline</button>
            <button type="button" className="cloak-btn-primary" disabled={busy} onClick={approvePairing}>Allow iPhone</button>
          </>}>
            <p className="text-[12.5px] font-medium">Allow <strong>{pendingName}</strong> to connect as your Cloak companion?</p>
          </AlertBanner>
        )}

        {pairedName ? (
          <div className="space-y-3 pt-1">
            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
              <div className="min-w-0 space-y-0.5">
                <p className="truncate text-[13.5px] font-semibold">{pairedName}</p>
                <p className="text-[11.5px] text-muted">Signed read-only wallet summary &amp; local-model Chat Continuity active</p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void loadStatus(true)}>
                  <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} />Refresh
                </button>
                {confirmDisconnect ? <>
                  <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => setConfirmDisconnect(false)}>Cancel</button>
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-err" disabled={busy} onClick={revokePairing}>Confirm Disconnect</button>
                </> : (
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => setConfirmDisconnect(true)}>
                    <Unlink aria-hidden="true" className="h-3.5 w-3.5" />Disconnect
                  </button>
                )}
              </div>
            </SubtlePanel>

            <SubtlePanel className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
              <div className="flex items-center gap-2 text-[12.5px]">
                <ShieldCheck aria-hidden="true" className={`h-4 w-4 shrink-0 ${status?.hasGuardianBundle ? "text-ok" : "text-muted"}`} />
                <span>{status?.hasGuardianBundle ? "Encrypted .cloakvault Guardian backup synced to iPhone" : "iPhone Guardian backup not staged yet"}</span>
              </div>
              <div className="flex items-center gap-2">
                {status?.hasGuardianBundle && (
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" disabled={busy} onClick={() => void runAction(() => cloakIpc.clearPhoneGuardianVault(), "Cleared staged iPhone Guardian vault envelope.")}>
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Clear
                  </button>
                )}
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy} onClick={() => { setGuardianError(null); setGuardianModalOpen(true); }}>
                  <KeyRound aria-hidden="true" className="h-3.5 w-3.5" />{status?.hasGuardianBundle ? "Update Guardian…" : "Sync .cloakvault…"}
                </button>
              </div>
            </SubtlePanel>

            {pendingApprovals.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Waiting for Face ID on iPhone</p>
                <ul className="space-y-1.5">
                  {pendingApprovals.map((req) => (
                    <li key={req.id} className="flex items-center justify-between gap-2 rounded-[6px] bg-subtle border border-hairline px-3 py-2 text-[12.5px]">
                      <div className="min-w-0"><p className="truncate font-medium">{req.title}</p><p className="truncate text-[11.5px] text-muted">{req.formattedAmount} · {req.reason}</p></div>
                      <button type="button" className="cloak-btn-secondary shrink-0" disabled={busy} onClick={() => void runAction(() => cloakIpc.cancelPhoneApproval(req.id), "Cancelled remote Face ID approval request.")}>Cancel</button>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {(status?.inbox.length ?? 0) > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Received chats from iPhone</p>
                <ul className="space-y-1.5">
                  {status!.inbox.map((item) => (
                    <li key={item.id} className="flex items-center justify-between gap-2 rounded-[6px] bg-subtle border border-hairline px-3 py-2 text-[12.5px]">
                      <div className="min-w-0"><p className="truncate font-medium">{item.title} ({item.messageCount} messages)</p>{item.preview && <p className="truncate text-[11.5px] text-muted">{item.preview}</p>}</div>
                      <button type="button" className="cloak-btn-secondary shrink-0" disabled={busy} onClick={() => void runAction(() => cloakIpc.ackPhoneTransfer(item.id), "Dismissed received iPhone chat transfer.")}>Dismiss</button>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        ) : (
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <span className="text-[12px] text-muted">Scan once with Regents Mobile on the same Wi-Fi. No account required.</span>
            <button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5" disabled={!available || busy} onClick={() => { setModalError(null); setPairModalOpen(true); }}>
              <QrCode aria-hidden="true" className="h-3.5 w-3.5" />Pair iPhone…
            </button>
          </div>
        )}

        <div className="space-y-2.5 border-t border-hairline pt-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <p className="text-[13px] font-semibold">Cloak Mesh · Desktop &amp; GPU Rigs</p>
              <p className="text-[11.5px] text-sec">Pair a remote Cloak Desktop or headless GPU host over pinned TLS 1.3 + Ed25519 Tailscale while keeping Privacy Shield local.</p>
            </div>
            <button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1" disabled={meshBusy} onClick={() => { setMeshError(null); setMeshModalOpen(true); }}>
              <Plus aria-hidden="true" className="h-3.5 w-3.5" />Pair GPU Rig…
            </button>
          </div>
          {meshPeers.length === 0 ? <p className="text-[12px] text-muted">No desktop mesh peers paired yet.</p> : (
            <ul className="space-y-1.5">
              {meshPeers.map((peer) => (
                <li key={peer.id} className="flex flex-wrap items-center justify-between gap-2 rounded-[6px] border border-hairline bg-subtle px-3 py-2 text-[12px]">
                  <div className="min-w-0">
                    <p className="flex items-center gap-1.5 font-medium truncate"><Server aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" /><span>{peer.name}</span><StatusPill tone={peer.enabled ? "green" : "neutral"}>{peer.enabled ? "Pinned TLS" : "Disabled"}</StatusPill></p>
                    <p className="font-mono-cloak truncate text-[11px] text-muted">{peer.baseUrl} · spki:{peer.spkiSha256Pin.slice(0, 12)}…</p>
                  </div>
                  <button type="button" className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1" disabled={meshBusy} onClick={() => void handleUnpairMeshPeer(peer)}><Unlink aria-hidden="true" className="h-3 w-3" />Unpair</button>
                </li>
              ))}
            </ul>
          )}
        </div>
        {(error || status?.problem) && <p role="alert" className="text-[12px] text-err">{error ?? status?.problem}</p>}
      </section>

      <Modal open={meshModalOpen} title="Pair Cloak Mesh Desktop / GPU Rig" onClose={() => setMeshModalOpen(false)} maxWidth="max-w-md">
        <div className="space-y-3">
          <p className="text-[12px] text-sec">Requires credential-free <code className="font-mono-cloak">https://</code> with a 64-hex TLS 1.3 SPKI pin and Ed25519 public key.</p>
          {MESH_FIELDS.map(([key, label, id, placeholder, mono, auto]) => (
            <FormRow key={key} label={label} htmlFor={id}>
              <input id={id} type={key === "baseUrl" ? "url" : "text"} value={meshForm[key]} onChange={(e) => setMeshForm((p) => ({ ...p, [key]: e.target.value }))}
                placeholder={placeholder} className={`cloak-input w-full${mono ? " font-mono-cloak" : ""}`} data-autofocus={auto || undefined} />
            </FormRow>
          ))}
          {meshError && <p role="alert" className="text-[12px] text-err">{meshError}</p>}
          <div className="flex items-center justify-end gap-2 pt-1">
            <button type="button" className="cloak-btn-secondary" disabled={meshBusy} onClick={() => setMeshModalOpen(false)}>Cancel</button>
            <button type="button" className="cloak-btn-primary" disabled={meshBusy} onClick={() => void handlePairMeshPeer()}>{meshBusy ? "Pairing…" : "Pair Peer"}</button>
          </div>
        </div>
      </Modal>

      <Modal open={pairModalOpen} title="Pair Regents Mobile (iPhone)" onClose={() => setPairModalOpen(false)} maxWidth="max-w-md">
        <div className="space-y-4">
          <ol className="list-decimal space-y-1 pl-4 text-[12.5px] leading-relaxed text-sec">
            <li>Open <strong>Regents Mobile</strong> on your iPhone on the same Wi-Fi (or add a Tailscale HTTPS address below for remote access).</li>
            <li>Click <strong>Create five-minute pairing QR</strong> below.</li>
            <li>Tap <strong>Scan QR</strong> in Regents Mobile, then click <strong>Allow iPhone</strong> here.</li>
          </ol>
          <FormRow label="Optional Tailscale HTTPS address" htmlFor="phone-tailscale-origin">
            <input id="phone-tailscale-origin" type="url" value={tailscaleInput} onChange={(e) => setTailscaleInput(e.target.value)} placeholder="https://my-pc.tailnet.ts.net:8443" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px] font-mono-cloak" />
          </FormRow>
          {invite && !countdown?.expired ? (
            <div className="flex flex-col items-center gap-3">
              <QrCodeSvg value={invite.url} size={196} ariaLabel="QR code to pair Regents Mobile on iPhone with this Cloak companion" />
              <div className="flex items-center gap-2 text-[12px] text-sec"><span>5-minute single-use invite</span><span aria-hidden="true">·</span><span className="tabular-nums font-medium">Expires in {countdown?.text}</span></div>
              <CopyButton value={invite.url} label="Copy pairing link" copiedLabel="Copied pairing link" onAnnounce={onAnnounce} announceMsg="Copied iPhone pairing link." />
            </div>
          ) : (
            <div className="flex justify-center pt-1">
              <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={busy} onClick={() => void handleCreateInvite()} data-autofocus>
                <QrCode aria-hidden="true" className="h-3.5 w-3.5" />{busy ? "Creating pairing QR…" : "Create five-minute pairing QR"}
              </button>
            </div>
          )}
          {pendingName && status?.requestId && (
            <AlertBanner tone="warn" actions={<button type="button" className="cloak-btn-primary" disabled={busy} onClick={approvePairing}>Allow iPhone</button>}>
              <span className="text-[12.5px] font-medium">Approve {pendingName}?</span>
            </AlertBanner>
          )}
          {modalError && <p role="alert" className="text-[12px] text-err">{modalError}</p>}
          <div className="flex items-center justify-end gap-2 pt-1">
            {invite && <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => void handleCreateInvite()}>Regenerate QR</button>}
            <button type="button" className="cloak-btn-secondary" onClick={() => setPairModalOpen(false)}>Close</button>
          </div>
        </div>
      </Modal>

      <Modal open={guardianModalOpen} title="Sync .cloakvault to iPhone Guardian" onClose={() => { setGuardianModalOpen(false); setGuardianPassphrase(""); setGuardianConfirm(""); setGuardianError(null); }} maxWidth="max-w-md">
        <div className="space-y-3.5">
          <p className="text-[12.5px] leading-relaxed text-sec">Encrypts your local wallets with PBKDF2-HMAC-SHA512 (600,000 rounds) and ChaCha20-Poly1305 before staging the ciphertext for your paired iPhone&apos;s Face ID Keychain. Plaintext private keys never leave this {noun}.</p>
          <FormRow label="Recovery passphrase (12+ characters)" htmlFor="guardian-passphrase">
            <input id="guardian-passphrase" type="password" value={guardianPassphrase} onChange={(e) => setGuardianPassphrase(e.target.value)} placeholder="At least 12 characters" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px]" data-autofocus />
          </FormRow>
          <FormRow label="Confirm passphrase" htmlFor="guardian-passphrase-confirm">
            <input id="guardian-passphrase-confirm" type="password" value={guardianConfirm} onChange={(e) => setGuardianConfirm(e.target.value)} placeholder="Re-enter passphrase" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px]" />
          </FormRow>
          {guardianError && <p role="alert" className="text-[12px] text-err">{guardianError}</p>}
          <div className="flex items-center justify-end gap-2 pt-1">
            <button type="button" className="cloak-btn-secondary" disabled={guardianBusy} onClick={() => { setGuardianModalOpen(false); setGuardianPassphrase(""); setGuardianConfirm(""); }}>Cancel</button>
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={guardianBusy} onClick={() => void handleStageGuardian()}>
              <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />{guardianBusy ? "Encrypting…" : "Stage Guardian Backup"}
            </button>
          </div>
        </div>
      </Modal>
    </>
  );
}
