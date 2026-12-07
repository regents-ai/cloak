import { useCallback, useEffect, useRef, useState } from "react";
import { KeyRound, Plus, QrCode, RefreshCw, Server, ShieldCheck, Smartphone, Trash2, Unlink, Wifi } from "lucide-react";
import { Modal, StatusPill } from "./Controls";
import { AlertBanner, CopyButton, FormRow, QrCodeSvg, SubtlePanel } from "./primitives";
import { cloakIpc } from "../lib/ipc";
import type { MeshPeerConfigDto, PhoneCompanionStatusDto, PhonePairingInviteDto } from "../types/cloak";
import { type CloakPlatform, deviceNoun } from "../lib/platform";

interface PhoneCompanionCardProps { platform: CloakPlatform; onAnnounce: (msg: string) => void }

function formatCountdown(expiresAtIso: string, nowMs: number): { text: string; expired: boolean } {
  const target = Date.parse(expiresAtIso);
  if (Number.isNaN(target)) return { text: "5:00", expired: false };
  const diffSec = Math.max(0, Math.floor((target - nowMs) / 1000));
  return { text: `${Math.floor(diffSec / 60)}:${String(diffSec % 60).padStart(2, "0")}`, expired: diffSec === 0 };
}

export function PhoneCompanionCard({ platform, onAnnounce }: PhoneCompanionCardProps) {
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
  const [meshForm, setMeshForm] = useState({ id: "", name: "", baseUrl: "", spkiSha256Pin: "", ed25519PubkeyHex: "", tailscaleHost: "" });
  const [nowMs, setNowMs] = useState(() => Date.now());
  const mountedRef = useRef(true);
  const busyRef = useRef(false);
  const guardianBusyRef = useRef(false);
  const meshBusyRef = useRef(false);
  const pollingRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const loadStatus = useCallback(async (syncWallets = false) => {
    try {
      const next = await cloakIpc.getPhoneCompanionStatus(syncWallets);
      if (!mountedRef.current) return;
      setStatus(next);
      setTailscaleInput((prev) => (prev ? prev : (next.savedTailscaleOrigin ?? "")));
      if (!next.inviting && !next.pendingDeviceName) setInvite(null);
    } catch { /* keep last known local status */ }
  }, []);

  const loadMeshPeers = useCallback(async () => {
    try {
      const next = await cloakIpc.listMeshPeers();
      if (mountedRef.current) setMeshPeers(next);
    } catch { /* keep last known peers */ }
  }, []);

  useEffect(() => {
    void loadStatus(false);
    void loadMeshPeers();
    let active = true;
    let unlisten: (() => void) | undefined;
    void cloakIpc.onPhoneCompanionUpdated(() => { if (active) { void loadStatus(false); void loadMeshPeers(); } }).then((fn) => {
      if (active) unlisten = fn; else fn();
    });
    return () => { active = false; unlisten?.(); };
  }, [loadStatus, loadMeshPeers]);

  const pairedName = status?.pairedDeviceName ?? null;
  const inviteExpired = invite ? formatCountdown(invite.expiresAt, nowMs).expired : false;

  useEffect(() => {
    if (!invite || inviteExpired) return;
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [invite, inviteExpired]);

  // Chained 2s pairing poll decoupled from on-chain wallet RPCs (`syncWallets = false`),
  // active only while pairing/awaiting approval and stopped once paired or expired.
  useEffect(() => {
    const shouldPoll = !pairedName && (Boolean(status?.pendingDeviceName) || Boolean(status?.inviting) || (pairModalOpen && Boolean(invite) && !inviteExpired));
    if (!shouldPoll) return;
    let active = true;
    let timer: number | undefined;
    const tick = () => {
      timer = window.setTimeout(async () => {
        if (!active) return;
        if (!pollingRef.current) {
          pollingRef.current = true;
          try { await loadStatus(false); } finally { pollingRef.current = false; }
        }
        if (active) tick();
      }, 2000);
    };
    tick();
    return () => { active = false; if (timer !== undefined) window.clearTimeout(timer); };
  }, [pairedName, pairModalOpen, invite, inviteExpired, status?.pendingDeviceName, status?.inviting, loadStatus]);

  const runAction = async (fn: () => Promise<PhoneCompanionStatusDto>, msg: string, after?: (next: PhoneCompanionStatusDto) => void) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true); setError(null); setModalError(null);
    try {
      const next = await fn();
      if (!mountedRef.current) return;
      setStatus(next);
      after?.(next);
      onAnnounce(msg);
    } catch (err) {
      if (!mountedRef.current) return;
      const m = err instanceof Error ? err.message : String(err);
      setError(m); setModalError(m);
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleCreateInvite = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true); setModalError(null); setError(null);
    try {
      const nextInvite = await cloakIpc.createPhonePairingInvite(tailscaleInput.trim() || null);
      if (!mountedRef.current) return;
      setInvite(nextInvite);
      setNowMs(Date.now());
      await loadStatus(false);
    } catch (err) {
      if (mountedRef.current) setModalError(err instanceof Error ? err.message : String(err));
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };

  const handleStageGuardian = async () => {
    if (guardianBusyRef.current) return;
    setGuardianError(null);
    if (guardianPassphrase.trim().length < 12) return setGuardianError("Use a recovery passphrase of at least 12 characters.");
    if (guardianPassphrase !== guardianConfirm) return setGuardianError("Passphrases do not match.");
    guardianBusyRef.current = true;
    setGuardianBusy(true);
    try {
      const next = await cloakIpc.stagePhoneGuardianVault(guardianPassphrase);
      if (!mountedRef.current) return;
      setStatus(next);
      setGuardianPassphrase(""); setGuardianConfirm(""); setGuardianModalOpen(false);
      onAnnounce("Encrypted .cloakvault recovery envelope staged for iPhone Guardian.");
    } catch (err) {
      if (mountedRef.current) setGuardianError(err instanceof Error ? err.message : String(err));
    } finally {
      guardianBusyRef.current = false;
      if (mountedRef.current) setGuardianBusy(false);
    }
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
      setMeshModalOpen(false);
      setMeshForm({ id: "", name: "", baseUrl: "", spkiSha256Pin: "", ed25519PubkeyHex: "", tailscaleHost: "" });
      await loadMeshPeers();
      onAnnounce(`Paired Cloak Mesh peer ${peer.name}.`);
    } catch (err) {
      if (mountedRef.current) setMeshError(err instanceof Error ? err.message : String(err));
    } finally {
      meshBusyRef.current = false;
      if (mountedRef.current) setMeshBusy(false);
    }
  };

  const handleUnpairMeshPeer = async (peer: MeshPeerConfigDto) => {
    if (meshBusyRef.current) return;
    meshBusyRef.current = true; setMeshBusy(true); setError(null);
    try {
      await cloakIpc.unpairMeshPeer(peer.id);
      if (!mountedRef.current) return;
      await loadMeshPeers();
      onAnnounce(`Unpaired Cloak Mesh peer ${peer.name}.`);
    } catch (err) {
      if (mountedRef.current) setError(err instanceof Error ? err.message : String(err));
    } finally {
      meshBusyRef.current = false;
      if (mountedRef.current) setMeshBusy(false);
    }
  };

  const noun = deviceNoun(platform);
  const available = status?.available ?? true;
  const pendingName = status?.pendingDeviceName ?? null;
  const pendingApprovals = (status?.approvals ?? []).filter((a) => a.status === "pending");
  const countdown = invite ? formatCountdown(invite.expiresAt, nowMs) : null;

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
            <span className="inline-flex items-center gap-1.5">
              <Wifi aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
              <span>LAN ready · <code className="font-mono-cloak">{status.detectedLanOrigin}</code></span>
            </span>
            {status.savedTailscaleOrigin && <span className="font-mono-cloak text-[11.5px] text-muted">Failover: {status.savedTailscaleOrigin}</span>}
          </SubtlePanel>
        )}

        {pendingName && status?.requestId && (
          <AlertBanner tone="warn" actions={
            <>
              <button type="button" className="cloak-btn-secondary" disabled={busy}
                onClick={() => void runAction(() => cloakIpc.revokePhonePairing(), "Disconnected iPhone companion.", () => { setInvite(null); setConfirmDisconnect(false); })}>
                Decline
              </button>
              <button type="button" className="cloak-btn-primary" disabled={busy}
                onClick={() => void runAction(() => cloakIpc.approvePhonePairing(status.requestId!), `Paired ${pendingName} as Cloak Companion.`, () => { setInvite(null); setPairModalOpen(false); })}>
                Allow iPhone
              </button>
            </>
          }>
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
                {confirmDisconnect ? (
                  <>
                    <button type="button" className="cloak-btn-secondary" disabled={busy} onClick={() => setConfirmDisconnect(false)}>Cancel</button>
                    <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5 text-err" disabled={busy}
                      onClick={() => void runAction(() => cloakIpc.revokePhonePairing(), "Disconnected iPhone companion.", () => { setInvite(null); setConfirmDisconnect(false); })}>
                      Confirm Disconnect
                    </button>
                  </>
                ) : (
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
                  <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1" disabled={busy}
                    onClick={() => void runAction(() => cloakIpc.clearPhoneGuardianVault(), "Cleared staged iPhone Guardian vault envelope.")}>
                    <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />Clear
                  </button>
                )}
                <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={busy}
                  onClick={() => { setGuardianError(null); setGuardianModalOpen(true); }}>
                  <KeyRound aria-hidden="true" className="h-3.5 w-3.5" />
                  {status?.hasGuardianBundle ? "Update Guardian…" : "Sync .cloakvault…"}
                </button>
              </div>
            </SubtlePanel>

            {pendingApprovals.length > 0 && (
              <div className="space-y-1.5">
                <p className="text-[12px] font-medium text-sec">Waiting for Face ID on iPhone</p>
                <ul className="space-y-1.5">
                  {pendingApprovals.map((req) => (
                    <li key={req.id} className="flex items-center justify-between gap-2 rounded-[6px] bg-subtle border border-hairline px-3 py-2 text-[12.5px]">
                      <div className="min-w-0">
                        <p className="truncate font-medium">{req.title}</p>
                        <p className="truncate text-[11.5px] text-muted">{req.formattedAmount} · {req.reason}</p>
                      </div>
                      <button type="button" className="cloak-btn-secondary shrink-0" disabled={busy}
                        onClick={() => void runAction(() => cloakIpc.cancelPhoneApproval(req.id), "Cancelled remote Face ID approval request.")}>Cancel</button>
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
                      <div className="min-w-0">
                        <p className="truncate font-medium">{item.title} ({item.messageCount} messages)</p>
                        {item.preview && <p className="truncate text-[11.5px] text-muted">{item.preview}</p>}
                      </div>
                      <button type="button" className="cloak-btn-secondary shrink-0" disabled={busy}
                        onClick={() => void runAction(() => cloakIpc.ackPhoneTransfer(item.id), "Dismissed received iPhone chat transfer.")}>Dismiss</button>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        ) : (
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            <span className="text-[12px] text-muted">Scan once with Regents Mobile on the same Wi-Fi. No account required.</span>
            <button type="button" className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5" disabled={!available || busy}
              onClick={() => { setModalError(null); setPairModalOpen(true); }}>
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
          {meshPeers.length === 0 ? (
            <p className="text-[12px] text-muted">No desktop mesh peers paired yet.</p>
          ) : (
            <ul className="space-y-1.5">
              {meshPeers.map((peer) => (
                <li key={peer.id} className="flex flex-wrap items-center justify-between gap-2 rounded-[6px] border border-hairline bg-subtle px-3 py-2 text-[12px]">
                  <div className="min-w-0">
                    <p className="flex items-center gap-1.5 font-medium truncate">
                      <Server aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-sec" />
                      <span>{peer.name}</span>
                      <StatusPill tone={peer.enabled ? "green" : "neutral"}>{peer.enabled ? "Pinned TLS" : "Disabled"}</StatusPill>
                    </p>
                    <p className="font-mono-cloak truncate text-[11px] text-muted">{peer.baseUrl} · spki:{peer.spkiSha256Pin.slice(0, 12)}…</p>
                  </div>
                  <button type="button" className="cloak-btn-secondary shrink-0 inline-flex items-center gap-1" disabled={meshBusy} onClick={() => void handleUnpairMeshPeer(peer)}>
                    <Unlink aria-hidden="true" className="h-3 w-3" />Unpair
                  </button>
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
          <FormRow label="Peer ID" htmlFor="mesh-peer-id">
            <input id="mesh-peer-id" value={meshForm.id} onChange={(e) => setMeshForm((p) => ({ ...p, id: e.target.value }))} placeholder="home-gpu-4090" className="cloak-input w-full font-mono-cloak" data-autofocus />
          </FormRow>
          <FormRow label="Display name" htmlFor="mesh-peer-name">
            <input id="mesh-peer-name" value={meshForm.name} onChange={(e) => setMeshForm((p) => ({ ...p, name: e.target.value }))} placeholder="Home RTX 4090" className="cloak-input w-full" />
          </FormRow>
          <FormRow label="HTTPS Mesh URL" htmlFor="mesh-peer-url">
            <input id="mesh-peer-url" type="url" value={meshForm.baseUrl} onChange={(e) => setMeshForm((p) => ({ ...p, baseUrl: e.target.value }))} placeholder="https://gpu-rig.tailnet.ts.net:9443" className="cloak-input w-full font-mono-cloak" />
          </FormRow>
          <FormRow label="TLS SPKI SHA-256 Pin (64 hex)" htmlFor="mesh-peer-spki">
            <input id="mesh-peer-spki" value={meshForm.spkiSha256Pin} onChange={(e) => setMeshForm((p) => ({ ...p, spkiSha256Pin: e.target.value }))} placeholder="64 lowercase hex characters" className="cloak-input w-full font-mono-cloak" />
          </FormRow>
          <FormRow label="Ed25519 Public Key (64 hex)" htmlFor="mesh-peer-ed25519">
            <input id="mesh-peer-ed25519" value={meshForm.ed25519PubkeyHex} onChange={(e) => setMeshForm((p) => ({ ...p, ed25519PubkeyHex: e.target.value }))} placeholder="64 lowercase hex characters" className="cloak-input w-full font-mono-cloak" />
          </FormRow>
          <FormRow label="Optional Tailscale Hostname" htmlFor="mesh-peer-ts">
            <input id="mesh-peer-ts" value={meshForm.tailscaleHost} onChange={(e) => setMeshForm((p) => ({ ...p, tailscaleHost: e.target.value }))} placeholder="gpu-rig.tailnet.ts.net" className="cloak-input w-full font-mono-cloak" />
          </FormRow>
          {meshError && <p role="alert" className="text-[12px] text-err">{meshError}</p>}
          <div className="flex items-center justify-end gap-2 pt-1">
            <button type="button" className="cloak-btn-secondary" disabled={meshBusy} onClick={() => setMeshModalOpen(false)}>Cancel</button>
            <button type="button" className="cloak-btn-primary" disabled={meshBusy} onClick={() => void handlePairMeshPeer()}>{meshBusy ? "Pairing…" : "Pair Peer"}</button>
          </div>
        </div>
      </Modal>

      <Modal open={pairModalOpen} title="Pair Regents Mobile (iPhone)" onClose={() => setPairModalOpen(false)} maxWidth="max-w-md">
        <div className="space-y-4">
          <p className="text-[12.5px] leading-relaxed text-sec">
            Open the Universal QR Scanner in Regents Mobile on the same Wi-Fi network. Optionally add this {noun}&apos;s Tailscale HTTPS Serve address for automatic failover away from home.
          </p>
          <FormRow label="Optional Tailscale HTTPS address" htmlFor="phone-tailscale-origin">
            <input id="phone-tailscale-origin" type="url" value={tailscaleInput} onChange={(e) => setTailscaleInput(e.target.value)}
              placeholder="https://my-pc.tailnet.ts.net:8443" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px] font-mono-cloak" />
          </FormRow>
          {invite && !countdown?.expired ? (
            <div className="flex flex-col items-center gap-3">
              <QrCodeSvg value={invite.url} size={196} ariaLabel="QR code to pair Regents Mobile on iPhone with this Cloak companion" />
              <div className="flex items-center gap-2 text-[12px] text-sec">
                <span>5-minute single-use invite</span><span aria-hidden="true">·</span>
                <span className="tabular-nums font-medium">Expires in {countdown?.text}</span>
              </div>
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
            <AlertBanner tone="warn" actions={
              <button type="button" className="cloak-btn-primary" disabled={busy}
                onClick={() => void runAction(() => cloakIpc.approvePhonePairing(status.requestId!), `Paired ${pendingName} as Cloak Companion.`, () => { setInvite(null); setPairModalOpen(false); })}>
                Allow iPhone
              </button>
            }>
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

      <Modal open={guardianModalOpen} title="Sync .cloakvault to iPhone Guardian"
        onClose={() => { setGuardianModalOpen(false); setGuardianPassphrase(""); setGuardianConfirm(""); setGuardianError(null); }} maxWidth="max-w-md">
        <div className="space-y-3.5">
          <p className="text-[12.5px] leading-relaxed text-sec">
            Encrypts your local wallets with PBKDF2-HMAC-SHA512 (600,000 rounds) and ChaCha20-Poly1305 before staging the ciphertext for your paired iPhone&apos;s Face ID Keychain. Plaintext private keys never leave this {noun}.
          </p>
          <FormRow label="Recovery passphrase (12+ characters)" htmlFor="guardian-passphrase">
            <input id="guardian-passphrase" type="password" value={guardianPassphrase} onChange={(e) => setGuardianPassphrase(e.target.value)}
              placeholder="At least 12 characters" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px]" data-autofocus />
          </FormRow>
          <FormRow label="Confirm passphrase" htmlFor="guardian-passphrase-confirm">
            <input id="guardian-passphrase-confirm" type="password" value={guardianConfirm} onChange={(e) => setGuardianConfirm(e.target.value)}
              placeholder="Re-enter passphrase" className="w-full rounded-[7px] bg-subtle border border-strong px-3 py-1.5 text-[12.5px]" />
          </FormRow>
          {guardianError && <p role="alert" className="text-[12px] text-err">{guardianError}</p>}
          <div className="flex items-center justify-end gap-2 pt-1">
            <button type="button" className="cloak-btn-secondary" disabled={guardianBusy}
              onClick={() => { setGuardianModalOpen(false); setGuardianPassphrase(""); setGuardianConfirm(""); }}>Cancel</button>
            <button type="button" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={guardianBusy} onClick={() => void handleStageGuardian()}>
              <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" />{guardianBusy ? "Encrypting…" : "Stage Guardian Backup"}
            </button>
          </div>
        </div>
      </Modal>
    </>
  );
}
