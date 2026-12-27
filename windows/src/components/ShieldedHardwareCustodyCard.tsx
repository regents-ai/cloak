import { useEffect, useId, useState } from "react";
import { AlertTriangle, CheckCircle2, Info, Loader2, ShieldAlert, Usb } from "lucide-react";
import { StatusPill } from "./Controls";
import { AlertBanner, CopyButton, FormRow, KvList, RefreshButton, SectionCard, SubtlePanel, TitledCodeBlock } from "./primitives";
import type { HardwareDeviceDto, HardwareDevicesResponseDto, HardwareDeriveResultDto } from "../types/shieldedWallet";
import { formatHardwareModelName, formatHardwareTransport, isNonZeroEvmAddress, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import { deviceNoun, secretBackingName, type CloakPlatform } from "../lib/platform";
import { formatInt } from "../lib/format";
import { useAsyncAction, useGuardedAsync } from "../lib/hooks";

const MonoInput = ({ id, label, value, placeholder, type = "text", onChange }: { id: string; label: string; value: string; placeholder: string; type?: string; onChange: (v: string) => void }) => (
  <FormRow label={label} htmlFor={id}><input id={id} type={type} autoComplete="off" placeholder={placeholder} value={value} onChange={(e) => onChange(e.target.value)} className="cloak-input font-mono-cloak w-full" /></FormRow>
);

export function ShieldedHardwareCustodyCard({ platform, hasWallet, sidecarVerified, onCopyText, onDerived, onAnnounce }: {
  platform: CloakPlatform; hasWallet: boolean; sidecarVerified: boolean;
  onCopyText: (text: string, label: string, sensitive: boolean) => void;
  onDerived: (result: HardwareDeriveResultDto) => void; onAnnounce: (msg: string) => void;
}) {
  const vaultName = secretBackingName(platform), dev = deviceNoun(platform);
  const [data, setData] = useState<HardwareDevicesResponseDto | null>(null);
  const [accountIndex, setAccountIndex] = useState(0), [selectedId, setSelectedId] = useState("");
  const [form, setForm] = useState({ address: "", sig: "", fw: "", app: "", ack: false });
  const [showMinVer, setShowMinVer] = useState(false);
  const id = useId();

  const scanAct = useGuardedAsync(async (isCurrent, idx: number) => {
    const resp = await shieldedWalletIpc.hardwareDevices(idx);
    if (!isCurrent()) return;
    setData(resp);
    setSelectedId((prev) =>
      prev && resp.devices.some((d) => d.deviceId === prev && d.versionAllowed)
        ? prev
        : (resp.devices.find((d) => d.versionAllowed)?.deviceId ?? "")
    );
  });
  useEffect(() => { void scanAct.run(accountIndex); }, [accountIndex, scanAct.run]);

  const sel: HardwareDeviceDto | null = data?.devices.find((d) => d.deviceId === selectedId && d.versionAllowed) ?? null;
  const verifiedSel = Boolean(sel && sel.versionVerified === true);
  const needsFw = Boolean(sel && (!verifiedSel || !sel.firmwareVersion)), needsApp = Boolean(sel && sel.vendor === "ledger" && (!verifiedSel || !sel.appVersion));
  const deriveAct = useAsyncAction(async () => {
    if (!sel) return;
    scanAct.clearError();
    const firmwareVersion = (verifiedSel && sel.firmwareVersion ? sel.firmwareVersion : form.fw).trim(), appVersion = sel.vendor === "ledger" ? (verifiedSel && sel.appVersion ? sel.appVersion : form.app).trim() : null;
    const addr = form.address.trim(), sig = form.sig.trim();
    const checks: Array<[boolean, string]> = [
      [!form.ack, "Acknowledge the hardware-derived software custody disclosure before deriving keys."],
      [!firmwareVersion, "Enter the firmware version shown on your USB hardware wallet screen (e.g. 2.2.4)."],
      [sel.vendor === "ledger" && !appVersion, "Enter the Ledger Ethereum app version shown on your device screen (minimum 1.11.0)."],
      [!isNonZeroEvmAddress(addr), "Enter a valid 42-character EIP-55 0x Ethereum address shown on your USB device."],
      [!/^0x[0-9a-fA-F]{130}$/.test(sig), "Paste a valid 65-byte (0x + 130 hex chars) signature produced by signing the USB challenge."],
    ];
    const failed = checks.find(([bad]) => bad);
    if (failed) throw new Error(failed[1]);
    const result = await shieldedWalletIpc.hardwareDerive({ vendor: sel.vendor, model: sel.model, transport: sel.transport, firmwareVersion, appVersion, accountIndex, deviceAddress: addr, signatureHex: sig, disclosureAcknowledged: form.ack });
    setForm((p) => ({ ...p, sig: "", ack: false }));
    onAnnounce(`Derived Cloak Private Funds wallet from ${formatHardwareModelName(result.custody.model)} and sealed to ${vaultName}`);
    onDerived(result); void scanAct.run(accountIndex);
  });

  const verifiedCount = data?.devices.filter((d) => d.versionAllowed && d.versionVerified === true).length ?? 0, unverifiedCount = data?.devices.filter((d) => d.versionAllowed && d.versionVerified !== true).length ?? 0, blocked = (data?.devices.length ?? 0) - verifiedCount - unverifiedCount, minVer = data?.minimumVersions;
  return (
    <SectionCard headingId={`${id}-heading`} title="Hardware-Derived Custody (Ledger & Trezor)" icon={<Usb aria-hidden="true" className="h-4 w-4 shrink-0" />} className="p-5 space-y-4"
      badge={<StatusPill tone="amber" icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}>USB only</StatusPill>}
      subtitle={<>Derive your private <code className="font-mono-cloak">0zk</code> wallet from a one-time USB signature, stored encrypted in {vaultName}.</>}
      actions={
        <RefreshButton
          busy={scanAct.busy}
          disabled={platform === "linux" || deriveAct.busy}
          label={platform === "linux" ? "USB Scan (Unavailable on Linux)" : "Scan USB"}
          busyLabel="Scanning USB…"
          onClick={() => void scanAct.run(accountIndex)}
        />
      }
      >
      <div role="note" className="flex items-start gap-2.5 rounded-[8px] px-3.5 py-3 text-[12.5px] cloak-tone-warn">
        <ShieldAlert aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
        <div className="space-y-1"><p className="font-semibold text-warn">Hardware-derived software custody (not on-device 0zk signing)</p><p className="text-sec">{data?.disclosureSummary ?? `Your Ledger or Trezor signs a one-time USB message to derive your private 0zk wallet. Derived keys are stored encrypted in ${vaultName} on this ${dev} — spending proofs are NOT signed on the hardware screen.`}</p></div>
      </div>
      {data?.activeCustody && (
        <AlertBanner tone="ok" icon={<CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" />} title={`Active custody: ${formatHardwareModelName(data.activeCustody.model)} (${data.activeCustody.transport === "usb_hid" ? "USB" : formatHardwareTransport(data.activeCustody.transport)})`} actions={<span className="text-[11.5px] font-medium text-sec">Hardware-derived</span>}>
          <KvList className="grid gap-1 sm:grid-cols-2 text-[12px]" rows={[{ label: "Firmware", value: `v${data.activeCustody.firmwareVersion}${data.activeCustody.appVersion ? ` · ETH App v${data.activeCustody.appVersion}` : ""}` }, { label: "Path", value: data.activeCustody.derivationPath, mono: true }, { label: "Signing device address", value: shortShieldedAddress(data.activeCustody.deviceAddress), mono: true }]} />
        </AlertBanner>
      )}
      {data && !data.engineSupported && data.reason && <AlertBanner tone="neutral" role="status" icon={<Info aria-hidden="true" className="h-3.5 w-3.5" />}><span className="text-sec">{data.reason}</span></AlertBanner>}
      {(deriveAct.error ?? scanAct.error) && <AlertBanner tone="err" role="alert"><span>{deriveAct.error ?? scanAct.error}</span></AlertBanner>}

      <div className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="text-[12.5px] font-semibold">Detected hardware devices{data && <span className="ml-2 font-normal text-[11.5px] tabular-nums text-sec">{formatInt(verifiedCount)} verified{unverifiedCount > 0 ? ` · ${formatInt(unverifiedCount)} unverified` : ""} · {formatInt(blocked)} blocked</span>}</p>
          <button type="button" className="text-[11.5px] underline cursor-pointer text-sec" aria-expanded={showMinVer} onClick={() => setShowMinVer((v) => !v)}>{showMinVer ? "Hide minimum firmware policy" : "Minimum firmware policy"}</button>
        </div>
        {showMinVer && minVer && <SubtlePanel className="text-[11.5px] grid gap-1.5 sm:grid-cols-2 text-sec">{([["Ledger Ethereum App", `≥ ${minVer.ledgerEthereumApp}`], ["Ledger Nano S", "Blocked (EOL)", true], ["Ledger Nano S Plus", `≥ ${minVer.ledgerNanoSPlus}`], ["Ledger Nano X (USB only)", `≥ ${minVer.ledgerNanoX}`], ["Ledger Stax / Flex", `≥ ${minVer.ledgerStax} / ${minVer.ledgerFlex}`], ["Trezor One / Model T", `≥ ${minVer.trezorOne} / ${minVer.trezorModelT}`], ["Trezor Safe 3 / Safe 5", `≥ ${minVer.trezorSafe3} / ${minVer.trezorSafe5}`]] as Array<[string, string, boolean?]>).map(([k, v, err]) => <div key={k}>{k}: {err ? <strong className="text-err">{v}</strong> : <code className="font-mono-cloak">{v}</code>}</div>)}</SubtlePanel>}
        {!data?.devices.length ? (
          <SubtlePanel className="p-3.5 text-[12.5px] text-sec">
            {platform === "linux" ? (
              "USB HID hardware wallet scanning is not available on Linux yet."
            ) : (
              <>
                No USB Ledger or Trezor device detected. Connect your hardware wallet
                directly with a USB cable (Bluetooth/wireless bridges are refused)
                and click <strong>Scan USB</strong>.
              </>
            )}
          </SubtlePanel>
        ) : (
          <ul role={!hasWallet ? "radiogroup" : undefined} className="space-y-2" aria-label="Detected hardware wallet devices">
            {data.devices.map((d) => {
              const isSel = selectedId === d.deviceId && d.versionAllowed, verOk = d.versionAllowed && d.versionVerified === true;
              return (
                <li
                  key={d.deviceId}
                  className={`rounded-[8px] p-3 space-y-1.5 ${
                    !d.versionAllowed
                      ? "cloak-tone-err"
                      : isSel
                      ? "bg-active border-[1.5px] border-strong"
                      : "bg-subtle border border-hairline"
                  }`}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2 min-w-0">
                      {!hasWallet && (
                        <input
                          type="radio"
                          name={`${id}-device`}
                          id={`${id}-dev-${d.deviceId}`}
                          checked={isSel}
                          disabled={!d.versionAllowed}
                          onChange={() => setSelectedId(d.deviceId)}
                          aria-describedby={
                            d.blockReason ? `${id}-reason-${d.deviceId}` : undefined
                          }
                        />
                      )}
                      <label
                        htmlFor={!hasWallet ? `${id}-dev-${d.deviceId}` : undefined}
                        className={`text-[13px] font-semibold ${!hasWallet && d.versionAllowed ? "cursor-pointer" : ""}`}
                      >
                        {formatHardwareModelName(d.model)}
                      </label>
                      {d.transport === "usb_hid" ? <span className="text-[11.5px] text-sec">USB</span> : <StatusPill tone="red">{formatHardwareTransport(d.transport)}</StatusPill>}
                      {verOk && d.firmwareVersion ? (
                        <span className="text-[11.5px] font-mono-cloak text-sec">
                          FW v{d.firmwareVersion}
                          {d.appVersion ? ` · ETH v${d.appVersion}` : ""}
                        </span>
                      ) : (
                        d.versionAllowed && (
                          <span className="text-[11.5px] text-warn">
                            Version couldn&apos;t be verified automatically — enter below
                          </span>
                        )
                      )}
                    </div>
                    <StatusPill
                      tone={!d.versionAllowed ? "red" : verOk ? "green" : "amber"}
                      icon={
                        verOk ? (
                          <CheckCircle2 aria-hidden="true" className="h-3 w-3" />
                        ) : (
                          <AlertTriangle aria-hidden="true" className="h-3 w-3" />
                        )
                      }
                    >
                      {!d.versionAllowed ? "Blocked" : verOk ? "Version verified" : "Unverified"}
                    </StatusPill>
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
            <FormRow label="Derivation path"><SubtlePanel className="flex items-center justify-between gap-2 px-3 py-2 text-[12px]"><code className="font-mono-cloak">{data.derivationPath}</code><CopyButton value={data.derivationPath} label="Copy" size="xs" ariaLabel="Copy derivation path" onCopy={() => onCopyText(data.derivationPath, "Derivation path", false)} /></SubtlePanel></FormRow>
          </div>
          <TitledCodeBlock title="1. Sign this exact challenge on your USB device" code={data.challengeMessage} copyLabel="Copy challenge" onAnnounce={onAnnounce} />
          {(needsFw || needsApp) && sel && <SubtlePanel className="grid gap-3 sm:grid-cols-2">{needsFw && <MonoInput id={`${id}-fw`} label={`Firmware version (shown on ${formatHardwareModelName(sel.model)})`} placeholder="e.g. 2.2.4" value={form.fw} onChange={(fw) => setForm((p) => ({ ...p, fw }))} />}{needsApp && <MonoInput id={`${id}-app`} label={`Ledger Ethereum app version (≥ ${data.minimumVersions.ledgerEthereumApp})`} placeholder="e.g. 1.12.0" value={form.app} onChange={(app) => setForm((p) => ({ ...p, app }))} />}</SubtlePanel>}
          <div className="grid gap-3 sm:grid-cols-2">
            <MonoInput id={`${id}-addr`} label="2. Hardware wallet Ethereum address" placeholder="0x…" value={form.address} onChange={(address) => setForm((p) => ({ ...p, address }))} />
            <MonoInput id={`${id}-sig`} type="password" label="3. Challenge signature from device" placeholder="0x… signature" value={form.sig} onChange={(sig) => setForm((p) => ({ ...p, sig }))} />
          </div>
          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer"><input type="checkbox" className="mt-0.5" checked={form.ack} onChange={(e) => setForm((p) => ({ ...p, ack: e.target.checked }))} /><span>I understand this uses <strong>hardware-derived software custody</strong> (not on-device <code className="font-mono-cloak">0zk</code> signing) and seals derived keys inside {vaultName} on this {dev}.</span></label>
          {(() => {
            const addrOk = isNonZeroEvmAddress(form.address);
            const sigOk = /^0x[0-9a-fA-F]{130}$/.test(form.sig.trim());
            const fwOk = Boolean(!needsFw || form.fw.trim()), appOk = Boolean(!needsApp || form.app.trim());
            const formReady = Boolean(sel && form.ack && data.engineSupported && sidecarVerified && addrOk && sigOk && fwOk && appOk);
            return <div className="flex justify-end"><button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5" disabled={!formReady || deriveAct.busy}>{deriveAct.busy ? <><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /><span>Deriving &amp; sealing…</span></> : <><Usb aria-hidden="true" className="h-3.5 w-3.5" /><span>Derive &amp; save to local vault</span></>}</button></div>;
          })()}
        </form>
      )}
    </SectionCard>
  );
}
