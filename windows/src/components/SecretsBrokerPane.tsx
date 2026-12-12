// Cloak Secrets & SSH Broker UI (Windows & Linux), built on nearai/op-broker (MIT): https://github.com/nearai/op-broker.
import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowUpRight, KeyRound, RefreshCw, Signature, Trash2, X } from "lucide-react";
import type { AppStateSnapshot, SecretsBrokerPolicyDto, SecretsBrokerSnapshotDto } from "../types/cloak";
import { errText } from "../lib/format";
import { useCopyText, usePolling } from "../lib/hooks";
import { cloakIpc } from "../lib/ipc";
import { deviceNoun } from "../lib/platform";
import { CopySnippet, Disclosure, StatusPill } from "./Controls";
import { AlertBanner, SectionCard } from "./primitives";

const OP_BROKER_URL = "https://github.com/nearai/op-broker";
const EMPTY_HOST = { alias: "", address: "", port: "", replace: false };
const TUNNEL_META: Record<string, { label: string; tone: "green" | "amber" | "red" | "neutral"; active: boolean }> = {
  running: { label: "SSH running", tone: "neutral", active: true }, connecting: { label: "Connecting…", tone: "amber", active: true },
  retrying: { label: "Reconnecting…", tone: "amber", active: true }, error: { label: "Error", tone: "red", active: false },
};
const auditTone = (d: string): "green" | "amber" | "red" | "neutral" => d === "approved" ? "green" : d === "ended" ? "neutral" : d.startsWith("blocked") ? "red" : "amber";
const Prereq = ({ label, ok, note }: { label: string; ok: boolean; note: string }) => <span title={note} className="inline-flex items-center gap-1.5 rounded-full border border-hairline bg-subtle px-2.5 py-0.5 text-[11px] font-medium"><span aria-hidden="true" className={`h-1.5 w-1.5 rounded-full ${ok ? "bg-ok" : "bg-muted/60"}`} /><span className={ok ? "text-ink" : "text-sec"}>{label}</span></span>;

export function SecretsBrokerPane({ state, onAnnounce }: { state: AppStateSnapshot; onAnnounce: (msg: string) => void }) {
  const [snap, setSnap] = useState<SecretsBrokerSnapshotDto | null>(null), [busy, setBusy] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null), [errMsg, setErrMsg] = useState<string | null>(null);
  const [hostDraft, setHostDraft] = useState(""), [newVault, setNewVault] = useState(""), [newKey, setNewKey] = useState("");
  const [newHost, setNewHost] = useState(EMPTY_HOST);
  const [showSockets, setShowSockets] = useState(false), [manualCopy, setManualCopy] = useState(false);
  const { copiedKey, copy } = useCopyText(onAnnounce);
  const [draft, setDraft] = useState<SecretsBrokerPolicyDto | null>(null);
  const [failedSave, setFailedSave] = useState<SecretsBrokerPolicyDto | null>(null);
  const writes = useRef(Promise.resolve()), revision = useRef(0), pending = useRef(0);
  const announce = useRef(onAnnounce);
  announce.current = onAnnounce;
  const remoteAllowed = state.securityProfile !== "localOnly", dev = deviceNoun(state.platform);
  const run = useCallback(async (action: string, params: Record<string, unknown> = {}, busyLabel?: string, background = false) => {
    const id = ++revision.current;
    pending.current++;
    if (!background) { setErrMsg(null); setStatusMsg(null); }
    if (busyLabel) setBusy(busyLabel);
    try {
      if (action === "status") await writes.current;
      const next = await cloakIpc.secretsBrokerAction(action, params);
      if (id === revision.current) {
        setSnap(next);
        if (action === "status" && !background) setHostDraft((cur) => cur || next.remoteHost);
        if (next.statusMessage) { setStatusMsg(next.statusMessage); announce.current(next.statusMessage); }
      }
      return next;
    } catch (e) {
      if (!background) setErrMsg(errText(e));
    } finally {
      pending.current--;
      if (busyLabel) setBusy(null);
    }
  }, []);
  useEffect(() => { void run("status"); }, [run]);
  usePolling(true, 10_000, () => { if (!pending.current) void run("status", {}, undefined, true); });

  const policy = draft ?? snap?.policy;
  const savePolicy = (next: SecretsBrokerPolicyDto) => {
    // Each write replaces the entire policy. Edit the latest draft while prior writes finish.
    setDraft(next);
    setFailedSave(null);
    writes.current = writes.current.then(async () => {
      const saved = await run("save_policy", { policy: next });
      if (saved) {
        setSnap((cur) => cur && { ...cur, policy: saved.policy });
        setDraft((cur) => cur === next ? null : cur);
      } else setFailedSave(next);
    });
  };
  const tm = TUNNEL_META[snap?.tunnelState.state ?? ""] ?? { label: "Stopped", tone: "neutral" as const, active: false };
  const authLabel = snap?.biometricsLabel ?? (state.platform === "windows" ? "Windows Hello" : "Linux Polkit");

  return (
    <div className="space-y-4">
      <SectionCard headingId="secrets-broker-overview" title="Secrets & SSH Broker" className="p-5 space-y-3.5"
        badge={<div className="flex items-center gap-1.5"><StatusPill tone={snap?.isRunning ? "green" : "neutral"}>{snap?.isRunning ? "Running" : "Stopped"}</StatusPill>{policy?.error && <StatusPill tone="amber">Policy error</StatusPill>}</div>}
        subtitle={`${authLabel} approval on this ${dev} for 1Password secrets, hostbound SSH keys, and Git signing — zero plaintext credentials stored on agents or remote VMs.`}
        actions={<>
          {snap?.isRunning ? <><button type="button" disabled={busy !== null} onClick={() => void run("stop_broker", {}, "Stopping…")} className="cloak-btn-secondary">Stop</button><button type="button" disabled={!snap.activeApprovals.length} onClick={() => void run("revoke_all_approvals")} className="cloak-btn-secondary">Revoke Approvals</button></>
            : <button type="button" disabled={busy !== null} onClick={() => void run("start_broker", {}, "Starting…")} className="cloak-btn-primary">Start Broker</button>}
          <button type="button" aria-label="Refresh broker status" onClick={() => void run("status")} className="cloak-btn-secondary inline-flex h-[30px] w-[30px] items-center justify-center p-0"><RefreshCw aria-hidden="true" className="h-3.5 w-3.5" /></button>
        </>}>
        <div className="flex flex-wrap gap-1.5">
          <Prereq label="1Password CLI" ok={Boolean(snap?.opCliPath)} note={snap?.opCliPath ?? "Install 1Password CLI (`op`) and enable 1Password Desktop CLI integration."} />
          <Prereq label="1Password SSH Agent" ok={Boolean(snap?.onePasswordAgentAvailable)} note={snap?.onePasswordAgentAvailable ? (snap.upstreamAgentPath ?? "") : "Enable Settings → Developer → Use the SSH agent in 1Password Desktop."} />
          <Prereq label={authLabel} ok={authLabel !== "Unavailable"} note="Used for per-request owner approval." />
          <Prereq label="Local CLI" ok={Boolean(snap?.localCliInstalled)} note="~/.local/bin/op-remote & git-ssh-sign" />
        </div>
        {policy?.error && <AlertBanner tone="warn" title={`Failing closed (0 vaults / 0 keys): ${policy.error}`} />}
        {busy && <p className="text-[12px] text-sec">{busy}</p>}{statusMsg && <p className="text-[12px] text-ok">{statusMsg}</p>}{errMsg && <p role="alert" className="text-[12px] text-err">{errMsg}</p>}
        {snap && <Disclosure title="Local Socket Paths & Directory" open={showSockets} onToggle={() => setShowSockets((v) => !v)}><div className="space-y-2"><CopySnippet label="Secrets socket" value={snap.secretsSocketPath} onCopied={onAnnounce} /><CopySnippet label="SSH agent socket" value={snap.agentSocketPath} onCopied={onAnnounce} /><CopySnippet label="Broker dir" value={snap.baseDir} onCopied={onAnnounce} /></div></Disclosure>}
        <p className="text-[11.5px] text-muted">Built on the design and wire protocol of <a href={OP_BROKER_URL} target="_blank" rel="noreferrer" className="inline-flex items-center gap-0.5 font-medium text-ink underline-offset-2 hover:underline">nearai/op-broker<ArrowUpRight aria-hidden="true" className="h-3 w-3" /></a> (MIT License).</p>
      </SectionCard>

      <SectionCard headingId="secrets-broker-targets" title="Local & Cloud Targets" className="p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0 flex-1"><p className="text-[13px] font-medium">Local Agents on This {dev}</p><p className="text-[12px] text-sec">Installs <code className="font-mono-cloak">op-remote</code> and <code className="font-mono-cloak">git-ssh-sign</code> into <code className="font-mono-cloak">~/.local/bin</code> without shadowing <code className="font-mono-cloak">op</code>. Works offline in Local-only mode.</p></div>
          <div className="flex shrink-0 flex-wrap gap-1.5">
            <button type="button" onClick={() => void run("install_local_cli")} className="cloak-btn-secondary">{snap?.localCliInstalled ? "Reinstall Local CLI" : "Install Local CLI"}</button>
            {snap?.agentInstructionsSnippet
              ? <button type="button" onClick={async () => setManualCopy(!(await copy(snap.agentInstructionsSnippet, "agent prompt")))} className="cloak-btn-secondary">{copiedKey && !manualCopy ? "Copied" : "Copy Agent Prompt"}</button>
              : <span className="text-[12px] text-sec">Agent prompt unavailable. Refresh broker status.</span>}
          </div>
        </div>
        {manualCopy && snap?.agentInstructionsSnippet && <div>
          <p role="alert" className="text-[12px] text-warn">Couldn’t copy automatically. Select and copy the prompt below.</p>
          <pre className="select-all whitespace-pre-wrap [overflow-wrap:anywhere] text-[12px]">{snap.agentInstructionsSnippet}</pre>
        </div>}
        <div className="space-y-2 border-t border-hairline pt-3">
          <div className="flex flex-wrap items-center gap-2"><p className="text-[13px] font-medium">Remote Linux / Cloud VM (Reverse SSH Tunnel)</p><StatusPill tone={tm.tone}>{tm.label}</StatusPill></div>
          <div className="flex flex-wrap items-center gap-2">
            <input value={hostDraft} onChange={(e) => setHostDraft(e.target.value)} onBlur={() => void run("set_remote_host", { host: hostDraft })} placeholder="SSH host alias (e.g. devbox)" aria-label="Remote SSH host alias" className="cloak-input min-w-[180px] flex-1" />
            {tm.active ? <button type="button" onClick={() => void run("stop_tunnel")} className="cloak-btn-secondary">Stop Tunnel</button>
              : <button type="button" disabled={!remoteAllowed || !hostDraft.trim()} onClick={() => void run("start_tunnel", { host: hostDraft })} className="cloak-btn-primary">Start Tunnel</button>}
            <button type="button" disabled={!remoteAllowed || busy !== null || !hostDraft.trim()} onClick={() => void run("install_remote_cli", { host: hostDraft }, `Installing op-remote on ${hostDraft.trim()}…`)} className="cloak-btn-secondary">Install Remote CLI…</button>
          </div>
          {snap?.tunnelState.state === "running" && <p className="text-[11.5px] text-sec">SSH started for {snap.tunnelState.host}. Cloak hasn’t verified the connection.</p>}
          {(snap?.tunnelState.state === "retrying" || snap?.tunnelState.state === "error") && <p className="text-[11.5px] text-warn">{snap.tunnelState.host ? `${snap.tunnelState.host}: ` : ""}{snap.tunnelState.detail}</p>}
          {!remoteAllowed && snap?.tunnelState.state === "stopped" && <p className="text-[11.5px] text-sec">Remote SSH tunnels pause in Local-only mode. Local agents on this {dev} remain available.</p>}
        </div>
      </SectionCard>

      {policy && (
        <SectionCard headingId="secrets-broker-policy" title="Policy (policy.json)" subtitle="Hot-reloaded and strictly validated on every request. Invalid or missing policy fails closed." className="p-5 space-y-3.5"
          actions={<><button type="button" onClick={() => void run("open_policy")} className="cloak-btn-secondary">Edit policy.json</button><button type="button" onClick={() => void run("status")} className="cloak-btn-secondary">Reload Policy</button></>}>
          {draft && (failedSave === draft
            ? <div role="alert" className="flex flex-wrap items-center gap-2 text-[12px] text-warn">Policy changes weren’t saved.
                <button type="button" className="cloak-btn-secondary" onClick={() => savePolicy(draft)}>Retry Save</button>
              </div>
            : <p role="status" className="text-[12px] text-sec">Saving policy…</p>)}
          <div className="flex flex-wrap items-center justify-between gap-2"><label htmlFor="sb-host-label" className="text-[12.5px] font-medium">Host label in prompts</label><input id="sb-host-label" key={policy.host_label} defaultValue={policy.host_label} onBlur={(e) => { const v = e.target.value.trim(); if (v && v !== policy.host_label) savePolicy({ ...policy, host_label: v }); }} className="cloak-input w-[180px]" /></div>
          <div className="space-y-1.5 border-t border-hairline pt-3">
            <p className="text-[12.5px] font-medium">Allowed 1Password vaults</p>
            {!policy.allowed_vaults.length ? <p className="text-[11.5px] text-sec">None (fail-closed). Add a vault name such as Agents.</p>
              : <div className="flex flex-wrap gap-1.5">{policy.allowed_vaults.map((v) => <span key={v} className="inline-flex items-center gap-1 rounded-full border border-hairline bg-subtle px-2.5 py-0.5 font-mono-cloak text-[11.5px]">{v}<button type="button" aria-label={`Remove vault ${v}`} onClick={() => savePolicy({ ...policy, allowed_vaults: policy.allowed_vaults.filter((x) => x !== v) })} className="text-muted hover:text-ink cursor-pointer"><X aria-hidden="true" className="h-3 w-3" /></button></span>)}</div>}
            <form className="flex gap-1.5" onSubmit={(e) => { e.preventDefault(); const v = newVault.trim(); if (v && !policy.allowed_vaults.includes(v)) savePolicy({ ...policy, allowed_vaults: [...policy.allowed_vaults, v] }); setNewVault(""); }}><input value={newVault} onChange={(e) => setNewVault(e.target.value)} placeholder="Vault name (e.g. Agents)" className="cloak-input min-w-0 flex-1" /><button type="submit" disabled={!newVault.trim()} className="cloak-btn-secondary">Add Vault</button></form>
          </div>
          <div className="space-y-1.5 border-t border-hairline pt-3">
            <p className="text-[12.5px] font-medium">Allowed 1Password SSH keys</p>
            {!policy.ssh_keys.length ? <p className="text-[11.5px] text-sec">None configured. Add exact 1Password SSH Key item titles below.</p>
              : <div className="space-y-1.5">{policy.ssh_keys.map((k) => { const ks = policy.key_settings[k] ?? { git_signing_only: false }; return <div key={k} className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] border border-hairline bg-subtle px-2.5 py-1.5 text-[12px]"><span className="inline-flex items-center gap-1.5 font-mono-cloak">{ks.git_signing_only ? <Signature aria-hidden="true" className="h-3.5 w-3.5 text-sec" /> : <KeyRound aria-hidden="true" className="h-3.5 w-3.5 text-sec" />}{k}</span><div className="flex items-center gap-2.5"><label className="inline-flex items-center gap-1.5 text-[11.5px] text-sec cursor-pointer"><input type="checkbox" checked={ks.git_signing_only} onChange={(e) => { const on = e.target.checked; savePolicy({ ...policy, key_settings: { ...policy.key_settings, [k]: { git_signing_only: on, cache_seconds: on && ks.cache_seconds == null ? 900 : ks.cache_seconds } } }); }} />Git signing only</label><button type="button" aria-label={`Remove SSH key ${k}`} onClick={() => { const nextKs = { ...policy.key_settings }; delete nextKs[k]; savePolicy({ ...policy, ssh_keys: policy.ssh_keys.filter((x) => x !== k), key_settings: nextKs }); }} className="text-muted hover:text-err cursor-pointer"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /></button></div></div>; })}</div>}
            <form className="flex gap-1.5" onSubmit={(e) => { e.preventDefault(); const k = newKey.trim(); if (k && !policy.ssh_keys.includes(k)) savePolicy({ ...policy, ssh_keys: [...policy.ssh_keys, k] }); setNewKey(""); }}><input value={newKey} onChange={(e) => setNewKey(e.target.value)} placeholder="1Password SSH key title (e.g. devbox-ssh)" className="cloak-input min-w-0 flex-1" /><button type="submit" disabled={!newKey.trim()} className="cloak-btn-secondary">Add Key</button></form>
          </div>
          <div className="grid gap-2.5 sm:grid-cols-3 border-t border-hairline pt-3 text-[12px]">
            <label className="space-y-1"><span className="text-sec block">Max timed SSH (min, 0=off)</span><input type="number" min={0} max={120} step={5} value={policy.ssh_approval_max_minutes} onChange={(e) => savePolicy({ ...policy, ssh_approval_max_minutes: Math.max(0, Math.min(120, Number(e.target.value) || 0)) })} className="cloak-input w-full tabular-nums" /></label>
            <label className="space-y-1"><span className="text-sec block">Approval cache (sec)</span><input type="number" min={0} max={3600} step={60} value={Math.round(policy.approval_cache_seconds)} onChange={(e) => savePolicy({ ...policy, approval_cache_seconds: Math.max(0, Math.min(3600, Number(e.target.value) || 0)) })} className="cloak-input w-full tabular-nums" /></label>
            <label className="space-y-1"><span className="text-sec block">Prompt timeout (sec)</span><input type="number" min={5} max={600} step={10} value={policy.approval_timeout_seconds} onChange={(e) => savePolicy({ ...policy, approval_timeout_seconds: Math.max(5, Math.min(600, Number(e.target.value) || 60)) })} className="cloak-input w-full tabular-nums" /></label>
          </div>
        </SectionCard>
      )}

      <SectionCard headingId="secrets-broker-hosts" title="Pinned SSH Hosts (known_hosts)" subtitle="Timed SSH approvals bind cryptographically to these host keys via OpenSSH 8.9+ publickey-hostbound-v00@openssh.com." className="p-5 space-y-3">
        {!snap?.knownHosts.length ? <p className="text-[12px] text-sec">No pinned hosts yet. Pin ED25519 host keys here to allow hostbound timed SSH approvals (<code className="font-mono-cloak">op ssh-request</code>).</p>
          : <div className="space-y-1.5">{snap.knownHosts.map((h) => <div key={h.id} className="flex items-center justify-between gap-2 rounded-[7px] border border-hairline bg-subtle px-3 py-2"><div className="min-w-0"><p className="text-[12.5px] font-medium truncate">{h.alias}</p><p className="font-mono-cloak text-[11px] text-sec truncate">{h.keyType} · {h.fingerprint}</p></div><button type="button" aria-label={`Remove pinned host ${h.alias}`} onClick={() => void run("remove_known_host", { alias: h.alias })} className="text-muted hover:text-err cursor-pointer"><Trash2 aria-hidden="true" className="h-3.5 w-3.5" /></button></div>)}</div>}
        <form className="flex flex-wrap items-center gap-1.5" onSubmit={async (e) => {
          e.preventDefault();
          const saved = await run("add_known_host", newHost, `Scanning ED25519 host key for ${newHost.alias}…`);
          if (saved) setNewHost((current) => current === newHost ? EMPTY_HOST : current);
        }}>
          <input aria-label="Host alias" value={newHost.alias} onChange={(e) => setNewHost({ ...newHost, alias: e.target.value })} placeholder="Alias (e.g. web01)" className="cloak-input w-[135px]" />
          <input aria-label="Host or IP" value={newHost.address} onChange={(e) => setNewHost({ ...newHost, address: e.target.value })} placeholder="Host or IP" className="cloak-input min-w-[140px] flex-1" />
          <input aria-label="Port" value={newHost.port} onChange={(e) => setNewHost({ ...newHost, port: e.target.value })} placeholder="22" className="cloak-input w-[64px] tabular-nums" />
          <label className="inline-flex items-center gap-1 text-[11.5px] text-sec cursor-pointer"><input type="checkbox" checked={newHost.replace} onChange={(e) => setNewHost({ ...newHost, replace: e.target.checked })} />Replace</label>
          <button type="submit" disabled={!newHost.alias.trim() || !newHost.address.trim() || busy !== null} className="cloak-btn-secondary">Scan &amp; Pin</button>
        </form>
      </SectionCard>

      <SectionCard headingId="secrets-broker-approvals" title="Active Timed SSH Approvals" className="p-5 space-y-2.5">
        {!snap?.activeApprovals.length ? <p className="text-[12px] text-sec">No active timed SSH approvals. Approvals live strictly in memory and clear immediately when the broker stops.</p>
          : <div className="space-y-1.5">{snap.activeApprovals.map((a) => <div key={a.id} className="flex flex-wrap items-center justify-between gap-2 rounded-[7px] border border-hairline bg-subtle px-3 py-2"><div className="min-w-0 space-y-0.5"><div className="flex items-center gap-2"><span className="text-[12.5px] font-medium">{a.hosts.join(", ")}</span><StatusPill tone="green">{Math.ceil(a.secondsLeft / 60)} min left</StatusPill></div><p className="text-[11.5px] text-sec">ID {a.id} · Keys: {a.keys.join(", ")} · {a.why}</p></div><button type="button" onClick={() => void run("revoke_approval", { id: a.id })} className="cloak-btn-secondary text-err">Revoke</button></div>)}</div>}
      </SectionCard>

      <SectionCard headingId="secrets-broker-audit" title="Audit Trail" className="p-5 space-y-2.5" actions={<button type="button" onClick={() => void run("open_audit")} className="cloak-btn-secondary">Open audit.log</button>}>
        {!snap?.recentAudit.length ? <p className="text-[12px] text-sec">No secret or SSH requests logged yet.</p>
          : <div className="space-y-1.5">{snap.recentAudit.slice(0, 10).map((e) => <div key={e.id} className="flex items-center gap-2.5 text-[12px]"><StatusPill tone={auditTone(e.decision)}>{e.decision}</StatusPill><div className="min-w-0 flex-1"><p className="font-mono-cloak truncate text-[11.5px]">{e.summary}</p><p className="text-[10.5px] tabular-nums text-muted">{e.kind} · {e.host} · {e.ts}</p></div></div>)}</div>}
        <p className="text-[11px] text-muted">0600 JSONL · never logs secret values · rotates at 10 MB</p>
      </SectionCard>
    </div>
  );
}
