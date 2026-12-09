import { useCallback, useEffect, useId, useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, Copy, Info, Loader2, RefreshCw, ShieldAlert, Usb } from "lucide-react";
import { StatusPill } from "./Controls";
import { AlertBanner, FormRow, KvList, SectionCard, SubtlePanel } from "./primitives";
import type { HardwareDeviceDto, HardwareDevicesResponseDto, HardwareDeriveResultDto } from "../types/shieldedWallet";
import { formatHardwareModelName, formatHardwareTransport, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { deviceNoun, secretBackingName, type CloakPlatform } from "../lib/platform";
import { errText, formatInt } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";

const MonoInput = ({ id, label, value, placeholder, type = "text", onChange }: { id: string; label: string; value: string; placeholder: string; type?: string; onChange: (v: string) => void }) => (
  <FormRow label={label} htmlFor={id}><input id={id} type={type} autoComplete="off" placeholder={placeholder} value={value} onChange={(e) => onChange(e.target.value)} className="cloak-input font-mono-cloak w-full" /></FormRow>
);

export function ShieldedHardwareCustodyCard({ platform, hasWallet, sidecarVerified, onCopyText, onDerived, onAnnounce }: {
  platform: CloakPlatform; hasWallet: boolean; sidecarVerified: boolean;
  onCopyText: (text: string, label: string, sensitive: boolean) => void;
  onDerived: (result: HardwareDeriveResultDto) => void; onAnnounce: (msg: string) => void;
}) {
  const vaultName = secretBackingName(platform), dev = deviceNoun(platform);
  const [data, setData] = useState<HardwareDevicesResponseDto | null>(null), [loading, setLoading] = useState(false);
  const [accountIndex, setAccountIndex] = useState(0), [selectedId, setSelectedId] = useState("");
  const [form, setForm] = useState({ address: "", sig: "", fw: "", app: "", ack: false });
  const [scanErr, setScanErr] = useState<string | null>(null), [showMinVer, setShowMinVer] = useState(false);
  const id = useId(), scanSeqRef = useRef(0);

  const refreshDevices = useCallback(async (idx: number) => {
    const seq = ++scanSeqRef.current; setLoading(true); setScanErr(null);
    try {
      const resp = await shieldedWalletIpc.hardwareDevices(idx);
      if (scanSeqRef.current !== seq) return;
      setData(resp); setSelectedId((prev) => prev && resp.devices.some((d) => d.deviceId === prev && d.versionAllowed) ? prev : (resp.devices.find((d) => d.versionAllowed)?.deviceId ?? ""));
    } catch (err) { if (scanSeqRef.current === seq) setScanErr(errText(err)); } finally { if (scanSeqRef.current === seq) setLoading(false); }
  }, []);
  useEffect(() => { void refreshDevices(accountIndex); }, [accountIndex, refreshDevices]);

  const sel: HardwareDeviceDto | null = data?.devices.find((d) => d.deviceId === selectedId && d.versionAllowed) ?? null;
  const verifiedSel = Boolean(sel && sel.versionVerified === true);
  const needsFw = Boolean(sel && (!verifiedSel || !sel.firmwareVersion)), needsApp = Boolean(sel && sel.vendor === "ledger" && (!verifiedSel || !sel.appVersion));
  const deriveAct = useAsyncAction(async () => {
    if (!sel) return;
    setScanErr(null);
    const firmwareVersion = (verifiedSel && sel.firmwareVersion ? sel.firmwareVersion : form.fw).trim(), appVersion = sel.vendor === "ledger" ? (verifiedSel && sel.appVersion ? sel.appVersion : form.app).trim() : null;
    const checks: Array<[boolean, string]> = [
      [!form.ack, "Acknowledge the hardware-derived software custody disclosure before deriving keys."],
      [!firmwareVersion, "Enter the firmware version shown on your USB hardware wallet screen (e.g. 2.2.4)."],
      [sel.vendor === "ledger" && !appVersion, "Enter the Ledger Ethereum app version shown on your device screen (minimum 1.11.0)."],
      [!form.address.trim(), "Enter the EIP-55 checksummed 0x address shown on your USB device."],
      [!form.sig.trim(), "Paste the 65-byte hex signature produced by signing the USB challenge."],
    ];
    const failed = checks.find(([bad]) => bad);
    if (failed) throw new Error(failed[1]);
    const result = await shieldedWalletIpc.hardwareDerive({ vendor: sel.vendor, model: sel.model, transport: sel.transport, firmwareVersion, appVersion, accountIndex, deviceAddress: form.address.trim(), signatureHex: form.sig.trim(), disclosureAcknowledged: form.ack });
    setForm((p) => ({ ...p, sig: "", ack: false }));
    onAnnounce(`Derived Cloak Private Funds wallet from ${formatHardwareModelName(result.custody.model)} and sealed to ${vaultName}`);
    onDerived(result); void refreshDevices(accountIndex);
  });

  const verifiedCount = data?.devices.filter((d) => d.versionAllowed && d.versionVerified === true).length ?? 0, unverifiedCount = data?.devices.filter((d) => d.versionAllowed && d.versionVerified !== true).length ?? 0, blocked = (data?.devices.length ?? 0) - verifiedCount - unverifiedCount, minVer = data?.minimumVersions;
  return (
    <SectionCard headingId={`${id}-heading`} title="Hardware-Derived Custody (Ledger & Trezor)" icon={<Usb aria-hidden="true" className="h-4 w-4 shrink-0" />} className="p-5 space-y-4"
      badge={<StatusPill tone="amber" icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}>USB policy · manual sign</StatusPill>}
      subtitle={<>Deterministically derive your RAILGUN <code className="font-mono-cloak">0zk</code> wallet from a one-time USB challenge signature, sealed inside {vaultName}.</>}
      actions={<button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={loading || deriveAct.busy} onClick={() => void refreshDevices(accountIndex)}><RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} /><span>{loading ? "Scanning USB…" : "Scan USB"}</span></button>}>
      <div role="note" className="flex items-start gap-2.5 rounded-[8px] px-3.5 py-3 text-[12.5px] cloak-tone-warn">
        <ShieldAlert aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
        <div className="space-y-1"><p className="font-semibold text-warn">Honest custody disclosure: hardware-derived software custody (NOT on-device 0zk signing)</p><p className="text-sec">{data?.disclosureSummary ?? `Your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted in ${vaultName} on this ${dev} — spending proofs are NOT signed on the hardware screen.`}</p></div>
      </div>
      {data?.activeCustody && (
        <AlertBanner tone="ok" icon={<CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" />} title={`Active custody: ${formatHardwareModelName(data.activeCustody.model)} (${formatHardwareTransport(data.activeCustody.transport)})`} actions={<StatusPill tone="neutral">hardware_derived_software</StatusPill>}>
          <KvList className="grid gap-1 sm:grid-cols-2 text-[12px]" rows={[{ label: "Firmware", value: `v${data.activeCustody.firmwareVersion}${data.activeCustody.appVersion ? ` · ETH App v${data.activeCustody.appVersion}` : ""}` }, { label: "Path", value: data.activeCustody.derivationPath, mono: true }, { label: "Signing device address", value: shortShieldedAddress(data.activeCustody.deviceAddress), mono: true }]} />
        </AlertBanner>
      )}
      {data && !data.engineSupported && data.reason && <AlertBanner tone="neutral" role="status" icon={<Info aria-hidden="true" className="h-3.5 w-3.5" />}><span className="text-sec">{data.reason}</span></AlertBanner>}
      {(deriveAct.error ?? scanErr) && <AlertBanner tone="err" role="alert"><span>{deriveAct.error ?? scanErr}</span></AlertBanner>}

      <div className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="text-[12.5px] font-semibold">Detected hardware devices{data && <span className="ml-2 font-normal text-[11.5px] tabular-nums text-sec">{formatInt(verifiedCount)} verified{unverifiedCount > 0 ? ` · ${formatInt(unverifiedCount)} unverified` : ""} · {formatInt(blocked)} blocked</span>}</p>
          <button type="button" className="text-[11.5px] underline cursor-pointer text-sec" aria-expanded={showMinVer} onClick={() => setShowMinVer((v) => !v)}>{showMinVer ? "Hide minimum firmware policy" : "Minimum firmware policy"}</button>
        </div>
        {showMinVer && minVer && <SubtlePanel className="text-[11.5px] grid gap-1.5 sm:grid-cols-2 text-sec">{([["Ledger Ethereum App", `≥ ${minVer.ledgerEthereumApp}`], ["Ledger Nano S", "Blocked (EOL)", true], ["Ledger Nano S Plus", `≥ ${minVer.ledgerNanoSPlus}`], ["Ledger Nano X (USB only)", `≥ ${minVer.ledgerNanoX}`], ["Ledger Stax / Flex", `≥ ${minVer.ledgerStax} / ${minVer.ledgerFlex}`], ["Trezor One / Model T", `≥ ${minVer.trezorOne} / ${minVer.trezorModelT}`], ["Trezor Safe 3 / Safe 5", `≥ ${minVer.trezorSafe3} / ${minVer.trezorSafe5}`]] as Array<[string, string, boolean?]>).map(([k, v, err]) => <div key={k}>{k}: {err ? <strong className="text-err">{v}</strong> : <code className="font-mono-cloak">{v}</code>}</div>)}</SubtlePanel>}
        {!data?.devices.length ? <SubtlePanel className="p-3.5 text-[12.5px] text-sec">{platform === "linux" ? "USB HID hardware wallet scanning is not available on Linux yet." : <>No USB Ledger or Trezor device detected. Connect your hardware wallet directly with a USB cable (Bluetooth/wireless bridges are refused) and click <strong>Scan USB</strong>.</>}</SubtlePanel> : (
          <ul role={!hasWallet ? "radiogroup" : undefined} className="space-y-2" aria-label="Detected hardware wallet devices">
            {data.devices.map((d) => {
              const isSel = selectedId === d.deviceId && d.versionAllowed, verOk = d.versionAllowed && d.versionVerified === true;
              return (
                <li key={d.deviceId} className={`rounded-[8px] p-3 space-y-1.5 ${!d.versionAllowed ? "cloak-tone-err" : isSel ? "bg-active border-[1.5px] border-strong" : "bg-subtle border border-hairline"}`}>
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2 min-w-0">
                      {!hasWallet && <input type="radio" name={`${id}-device`} id={`${id}-dev-${d.deviceId}`} checked={isSel} disabled={!d.versionAllowed} onChange={() => setSelectedId(d.deviceId)} aria-describedby={d.blockReason ? `${id}-reason-${d.deviceId}` : undefined} />}
                      <label htmlFor={!hasWallet ? `${id}-dev-${d.deviceId}` : undefined} className={`text-[13px] font-semibold ${!hasWallet && d.versionAllowed ? "cursor-pointer" : ""}`}>{formatHardwareModelName(d.model)}</label>
                      <StatusPill tone={d.transport === "usb_hid" ? "neutral" : "red"}>{formatHardwareTransport(d.transport)}</StatusPill>
                      {verOk && d.firmwareVersion ? <span className="text-[11.5px] font-mono-cloak text-sec">FW v{d.firmwareVersion}{d.appVersion ? ` · ETH v${d.appVersion}` : ""}</span> : d.versionAllowed && <span className="text-[11.5px] text-warn">Version unverified over USB HID — verify &amp; enter below</span>}
                    </div>
                    <StatusPill tone={!d.versionAllowed ? "red" : verOk ? "green" : "amber"} icon={verOk ? <CheckCircle2 aria-hidden="true" className="h-3 w-3" /> : <AlertTriangle aria-hidden="true" className="h-3 w-3" />}>{!d.versionAllowed ? "Blocked" : verOk ? "Version verified" : "Unverified"}</StatusPill>
                  </div>
                  {d.blockReason && <p id={`${id}-reason-${d.deviceId}`} className="min-w-0 text-[12px] text-err [overflow-wrap:anywhere]">{d.blockReason}</p>}
                </li>
              );
            })}
          </ul>
        )}
      </div>

      {!hasWallet && data && (
        <form onSubmit={(e) => { e.preventDefault(); if (!deriveAct.busy) void deriveAct.run(); }} className="space-y-3.5 pt-2 border-t border-hairline" noValidate>
          <div className="grid gap-3 sm:grid-cols-2">
            <FormRow label="Account index" htmlFor={`${id}-account`}><input id={`${id}-account`} type="number" min={0} max={99} disabled={deriveAct.busy} value={accountIndex} onChange={(e) => { const n = Number.parseInt(e.target.value, 10); setAccountIndex(Number.isFinite(n) && n >= 0 ? Math.min(99, n) : 0); }} className="cloak-input w-full tabular-nums" /></FormRow>
            <FormRow label="Derivation path"><SubtlePanel className="flex items-center justify-between gap-2 px-3 py-2 text-[12px]"><code className="font-mono-cloak">{data.derivationPath}</code><button type="button" aria-label="Copy derivation path" className="text-[11.5px] underline cursor-pointer" onClick={() => onCopyText(data.derivationPath, "Derivation path", false)}>Copy</button></SubtlePanel></FormRow>
          </div>
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2"><span className="text-[12px] font-medium">1. Sign this exact challenge on your USB device</span><button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]" onClick={() => onCopyText(data.challengeMessage, "Challenge message", false)}><Copy aria-hidden="true" className="h-3 w-3" /><span>Copy challenge</span></button></div>
            <pre className="rounded-[7px] bg-subtle border border-hairline p-3 text-[11.5px] font-mono-cloak whitespace-pre-wrap break-words text-ink">{data.challengeMessage}</pre>
          </div>
          {(needsFw || needsApp) && sel && <SubtlePanel className="grid gap-3 sm:grid-cols-2">{needsFw && <MonoInput id={`${id}-fw`} label={`Firmware version (shown on ${formatHardwareModelName(sel.model)})`} placeholder="e.g. 2.2.4" value={form.fw} onChange={(fw) => setForm((p) => ({ ...p, fw }))} />}{needsApp && <MonoInput id={`${id}-app`} label={`Ledger Ethereum app version (≥ ${data.minimumVersions.ledgerEthereumApp})`} placeholder="e.g. 1.12.0" value={form.app} onChange={(app) => setForm((p) => ({ ...p, app }))} />}</SubtlePanel>}
          <div className="grid gap-3 sm:grid-cols-2">
            <MonoInput id={`${id}-addr`} label="2. Device Ethereum address (EIP-55 checksummed)" placeholder="0x742d35Cc6634C0532925a3b844Bc454e4438f44e" value={form.address} onChange={(address) => setForm((p) => ({ ...p, address }))} />
            <MonoInput id={`${id}-sig`} type="password" label="3. 65-byte challenge signature (hex)" placeholder="0x… (130 hex characters)" value={form.sig} onChange={(sig) => setForm((p) => ({ ...p, sig }))} />
          </div>
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer"><input type="checkbox" className="mt-0.5" checked={form.ack} onChange={(e) => setForm((p) => ({ ...p, ack: e.target.checked }))} /><span>I understand this uses <strong>hardware-derived software custody</strong> (not on-device <code className="font-mono-cloak">0zk</code> signing) and seals derived keys inside {vaultName} on this {dev}.</span></label>
          <div className="flex justify-end"><button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!sel || !form.ack || !data.engineSupported || !sidecarVerified || deriveAct.busy}>{deriveAct.busy ? <><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /><span>Deriving &amp; sealing…</span></> : <><Usb aria-hidden="true" className="h-3.5 w-3.5" /><span>Derive &amp; save to local vault</span></>}</button></div>
        </form>
      )}
    </SectionCard>
  );
}
