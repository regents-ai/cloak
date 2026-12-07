import { useCallback, useEffect, useId, useState } from "react";
import { AlertTriangle, CheckCircle2, Copy, Info, Loader2, RefreshCw, ShieldAlert, ShieldCheck, Usb } from "lucide-react";
import { StatusPill } from "./Controls";
import { AlertBanner, FormRow, SectionCard, SubtlePanel } from "./primitives";
import type { HardwareDeviceDto, HardwareDevicesResponseDto, HardwareDeriveResultDto } from "../types/shieldedWallet";
import { formatHardwareModelName, formatHardwareTransport, shortShieldedAddress } from "../lib/shieldedWallet";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";

export function ShieldedHardwareCustodyCard({
  hasWallet, sidecarVerified, onCopyText, onDerived, onAnnounce,
}: {
  hasWallet: boolean; sidecarVerified: boolean;
  onCopyText: (text: string, label: string, sensitive: boolean) => void;
  onDerived: (result: HardwareDeriveResultDto) => void;
  onAnnounce: (msg: string) => void;
}) {
  const [data, setData] = useState<HardwareDevicesResponseDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [accountIndex, setAccountIndex] = useState(0);
  const [selectedDeviceId, setSelectedDeviceId] = useState("");
  const [deviceAddress, setDeviceAddress] = useState("");
  const [signatureHex, setSignatureHex] = useState("");
  const [manualFirmwareVersion, setManualFirmwareVersion] = useState("");
  const [manualAppVersion, setManualAppVersion] = useState("");
  const [disclosureAck, setDisclosureAck] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [showMinVersions, setShowMinVersions] = useState(false);
  const idPrefix = useId();

  const refreshDevices = useCallback(async (idx: number) => {
    setLoading(true); setErrorMsg(null);
    try {
      const resp = await shieldedWalletIpc.hardwareDevices(idx);
      setData(resp);
      const firstAllowed = resp.devices.find((d) => d.versionAllowed);
      setSelectedDeviceId((prev) =>
        prev && resp.devices.some((d) => d.deviceId === prev && d.versionAllowed) ? prev : (firstAllowed?.deviceId ?? ""),
      );
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { void refreshDevices(accountIndex); }, [accountIndex, refreshDevices]);

  const selectedDevice: HardwareDeviceDto | null =
    data?.devices.find((d) => d.deviceId === selectedDeviceId && d.versionAllowed) ?? null;
  const needsFirmwareConfirmation = Boolean(selectedDevice && !selectedDevice.firmwareVersion);
  const needsLedgerAppConfirmation = Boolean(selectedDevice && selectedDevice.vendor === "ledger" && !selectedDevice.appVersion);

  const handleDerive = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!selectedDevice || submitting) return;
    setErrorMsg(null);
    if (!disclosureAck) return setErrorMsg("Acknowledge the hardware-derived software custody disclosure before deriving keys.");
    const resolvedFirmware = (selectedDevice.firmwareVersion ?? manualFirmwareVersion).trim();
    if (!resolvedFirmware) return setErrorMsg("Enter the firmware version shown on your USB hardware wallet screen (e.g. 2.2.4).");
    const resolvedAppVersion = selectedDevice.vendor === "ledger" ? (selectedDevice.appVersion ?? manualAppVersion).trim() : null;
    if (selectedDevice.vendor === "ledger" && !resolvedAppVersion) {
      return setErrorMsg("Enter the Ledger Ethereum app version shown on your device screen (minimum 1.11.0).");
    }
    if (!deviceAddress.trim()) return setErrorMsg("Enter the EIP-55 checksummed 0x address shown on your USB device.");
    if (!signatureHex.trim()) return setErrorMsg("Paste the 65-byte hex signature produced by signing the USB challenge.");

    setSubmitting(true);
    try {
      const result = await shieldedWalletIpc.hardwareDerive({
        vendor: selectedDevice.vendor, model: selectedDevice.model, transport: selectedDevice.transport,
        firmwareVersion: resolvedFirmware, appVersion: resolvedAppVersion, accountIndex,
        deviceAddress: deviceAddress.trim(), signatureHex: signatureHex.trim(), disclosureAcknowledged: disclosureAck,
      });
      setSignatureHex("");
      setDisclosureAck(false);
      onAnnounce(`Derived Shielded Wallet from ${formatHardwareModelName(result.custody.model)} and sealed to Windows DPAPI vault`);
      onDerived(result);
      void refreshDevices(accountIndex);
    } catch (err) {
      setErrorMsg(String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const allowedCount = data?.devices.filter((d) => d.versionAllowed).length ?? 0;
  const blockedCount = data?.devices.filter((d) => !d.versionAllowed).length ?? 0;

  return (
    <SectionCard
      headingId={`${idPrefix}-heading`}
      title="Hardware-Derived Custody (Ledger & Trezor)"
      icon={<Usb aria-hidden="true" className="h-4 w-4 shrink-0" />}
      badge={<StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>USB-only · Bluetooth blocked</StatusPill>}
      subtitle={<>Deterministically derive your RAILGUN <code className="font-mono-cloak">0zk</code> wallet from a one-time USB challenge signature, sealed inside your Windows DPAPI vault.</>}
      actions={
        <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1.5" disabled={loading} onClick={() => void refreshDevices(accountIndex)}>
          <RefreshCw aria-hidden="true" className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
          <span>{loading ? "Scanning USB…" : "Scan USB"}</span>
        </button>
      }
      className="p-5 space-y-4"
    >
      <div role="note" className="flex items-start gap-2.5 rounded-[8px] px-3.5 py-3 text-[12.5px] cloak-tone-warn">
        <ShieldAlert aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
        <div className="space-y-1">
          <p className="font-semibold text-warn">Honest custody disclosure: hardware-derived software custody (NOT on-device 0zk signing)</p>
          <p className="text-sec">
            {data?.disclosureSummary ??
              "Your Ledger or Trezor signs a one-time USB message to deterministically derive your RAILGUN 0zk wallet. Derived 0zk spending keys are stored encrypted in Windows DPAPI (wallet.cloakvault) on this PC — spending proofs are NOT signed on the hardware screen."}
          </p>
        </div>
      </div>

      {data?.activeCustody && (
        <div className="rounded-[8px] p-3.5 space-y-2 text-[12.5px] cloak-tone-ok">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1.5 font-semibold text-ok">
              <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" />
              <span>Active custody: {formatHardwareModelName(data.activeCustody.model)} ({formatHardwareTransport(data.activeCustody.transport)})</span>
            </span>
            <StatusPill tone="neutral">hardware_derived_software</StatusPill>
          </div>
          <div className="grid gap-1.5 sm:grid-cols-2 text-[12px] text-sec">
            <div>
              Firmware: <strong className="text-ink">v{data.activeCustody.firmwareVersion}</strong>
              {data.activeCustody.appVersion && <> · ETH App <strong className="text-ink">v{data.activeCustody.appVersion}</strong></>}
            </div>
            <div>Path: <code className="font-mono-cloak text-ink">{data.activeCustody.derivationPath}</code></div>
            <div className="sm:col-span-2">Signing device address: <code className="font-mono-cloak text-ink">{shortShieldedAddress(data.activeCustody.deviceAddress)}</code></div>
          </div>
        </div>
      )}

      {data && !data.engineSupported && data.reason && (
        <AlertBanner tone="neutral" role="status" icon={<Info aria-hidden="true" className="h-3.5 w-3.5" />}>
          <span className="text-sec">{data.reason}</span>
        </AlertBanner>
      )}
      {errorMsg && <AlertBanner tone="err" role="alert"><span>{errorMsg}</span></AlertBanner>}

      <div className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="text-[12.5px] font-semibold">
            Detected hardware devices
            {data && <span className="ml-2 font-normal text-[11.5px] tabular-nums text-sec">{allowedCount} allowed · {blockedCount} blocked</span>}
          </p>
          <button type="button" className="text-[11.5px] underline cursor-pointer text-sec" aria-expanded={showMinVersions} onClick={() => setShowMinVersions((v) => !v)}>
            {showMinVersions ? "Hide minimum firmware policy" : "Minimum firmware policy"}
          </button>
        </div>

        {showMinVersions && data && (
          <SubtlePanel className="text-[11.5px] grid gap-1.5 sm:grid-cols-2 text-sec">
            <div>Ledger Ethereum App: <code className="font-mono-cloak">≥ {data.minimumVersions.ledgerEthereumApp}</code></div>
            <div>Ledger Nano S: <strong className="text-err">Blocked (EOL)</strong></div>
            <div>Ledger Nano S Plus: <code className="font-mono-cloak">≥ {data.minimumVersions.ledgerNanoSPlus}</code></div>
            <div>Ledger Nano X (USB only): <code className="font-mono-cloak">≥ {data.minimumVersions.ledgerNanoX}</code></div>
            <div>Ledger Stax / Flex: <code className="font-mono-cloak">≥ {data.minimumVersions.ledgerStax} / {data.minimumVersions.ledgerFlex}</code></div>
            <div>Trezor One / Model T: <code className="font-mono-cloak">≥ {data.minimumVersions.trezorOne} / {data.minimumVersions.trezorModelT}</code></div>
            <div className="sm:col-span-2">Trezor Safe 3 / Safe 5: <code className="font-mono-cloak">≥ {data.minimumVersions.trezorSafe3} / {data.minimumVersions.trezorSafe5}</code></div>
          </SubtlePanel>
        )}

        {!data || data.devices.length === 0 ? (
          <SubtlePanel className="p-3.5 text-[12.5px] text-sec">
            No USB Ledger or Trezor device detected. Connect your hardware wallet directly with a USB cable (Bluetooth/wireless bridges are refused) and click <strong>Scan USB</strong>.
          </SubtlePanel>
        ) : (
          <ul role={!hasWallet ? "radiogroup" : undefined} className="space-y-2" aria-label="Detected hardware wallet devices">
            {data.devices.map((dev) => {
              const isSelected = selectedDeviceId === dev.deviceId && dev.versionAllowed;
              return (
                <li key={dev.deviceId} className={`rounded-[8px] p-3 space-y-1.5 ${
                  !dev.versionAllowed ? "cloak-tone-err" : isSelected ? "bg-active border-[1.5px] border-strong" : "bg-subtle border border-hairline"
                }`}>
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2 min-w-0">
                      {!hasWallet && (
                        <input type="radio" name={`${idPrefix}-device`} id={`${idPrefix}-dev-${dev.deviceId}`} checked={isSelected}
                          disabled={!dev.versionAllowed} onChange={() => setSelectedDeviceId(dev.deviceId)}
                          aria-describedby={dev.blockReason ? `${idPrefix}-reason-${dev.deviceId}` : undefined} />
                      )}
                      <label htmlFor={!hasWallet ? `${idPrefix}-dev-${dev.deviceId}` : undefined}
                        className={`text-[13px] font-semibold ${!hasWallet && dev.versionAllowed ? "cursor-pointer" : ""}`}>
                        {formatHardwareModelName(dev.model)}
                      </label>
                      <StatusPill tone={dev.transport === "usb_hid" ? "neutral" : "red"}>{formatHardwareTransport(dev.transport)}</StatusPill>
                      {dev.firmwareVersion ? (
                        <span className="text-[11.5px] font-mono-cloak text-sec">
                          FW v{dev.firmwareVersion}{dev.appVersion ? ` · ETH v${dev.appVersion}` : ""}
                        </span>
                      ) : dev.versionAllowed && (
                        <span className="text-[11.5px] text-sec">Confirm firmware version on device screen below</span>
                      )}
                    </div>
                    <StatusPill tone={dev.versionAllowed ? "green" : "red"}
                      icon={dev.versionAllowed ? <CheckCircle2 aria-hidden="true" className="h-3 w-3" /> : <AlertTriangle aria-hidden="true" className="h-3 w-3" />}>
                      {dev.versionAllowed ? "Allowed" : "Blocked"}
                    </StatusPill>
                  </div>
                  {dev.blockReason && <p id={`${idPrefix}-reason-${dev.deviceId}`} className="text-[12px] text-err">{dev.blockReason}</p>}
                </li>
              );
            })}
          </ul>
        )}
      </div>

      {!hasWallet && data && (
        <form onSubmit={(e) => void handleDerive(e)} className="space-y-3.5 pt-2 border-t border-hairline" noValidate>
          <div className="grid gap-3 sm:grid-cols-2">
            <FormRow label="Account index" htmlFor={`${idPrefix}-account`}>
              <input id={`${idPrefix}-account`} type="number" min={0} max={99} value={accountIndex}
                onChange={(e) => { const n = Number.parseInt(e.target.value, 10); setAccountIndex(Number.isFinite(n) && n >= 0 ? Math.min(99, n) : 0); }}
                className="cloak-input w-full tabular-nums" />
            </FormRow>
            <div className="space-y-1">
              <span className="block text-[12px] font-medium text-sec">Derivation path</span>
              <div className="flex items-center justify-between gap-2 rounded-[7px] bg-subtle border border-hairline px-3 py-2 text-[12px]">
                <code className="font-mono-cloak">{data.derivationPath}</code>
                <button type="button" aria-label="Copy derivation path" className="text-[11.5px] underline cursor-pointer"
                  onClick={() => onCopyText(data.derivationPath, "Derivation path", false)}>Copy</button>
              </div>
            </div>
          </div>

          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[12px] font-medium">1. Sign this exact challenge on your USB device</span>
              <button type="button" className="cloak-btn-secondary inline-flex items-center gap-1 text-[11.5px]"
                onClick={() => onCopyText(data.challengeMessage, "Challenge message", false)}>
                <Copy aria-hidden="true" className="h-3 w-3" />
                <span>Copy challenge</span>
              </button>
            </div>
            <pre className="rounded-[7px] bg-subtle border border-hairline p-3 text-[11.5px] font-mono-cloak whitespace-pre-wrap break-words text-ink">
              {data.challengeMessage}
            </pre>
          </div>

          {(needsFirmwareConfirmation || needsLedgerAppConfirmation) && selectedDevice && (
            <SubtlePanel className="grid gap-3 sm:grid-cols-2">
              {needsFirmwareConfirmation && (
                <FormRow label={`Firmware version (shown on ${formatHardwareModelName(selectedDevice.model)})`} htmlFor={`${idPrefix}-fw-ver`}>
                  <input id={`${idPrefix}-fw-ver`} type="text" autoComplete="off" placeholder="e.g. 2.2.4"
                    value={manualFirmwareVersion} onChange={(e) => setManualFirmwareVersion(e.target.value)} className="cloak-input font-mono-cloak w-full" />
                </FormRow>
              )}
              {needsLedgerAppConfirmation && (
                <FormRow label={`Ledger Ethereum app version (≥ ${data.minimumVersions.ledgerEthereumApp})`} htmlFor={`${idPrefix}-app-ver`}>
                  <input id={`${idPrefix}-app-ver`} type="text" autoComplete="off" placeholder="e.g. 1.12.0"
                    value={manualAppVersion} onChange={(e) => setManualAppVersion(e.target.value)} className="cloak-input font-mono-cloak w-full" />
                </FormRow>
              )}
            </SubtlePanel>
          )}

          <div className="grid gap-3 sm:grid-cols-2">
            <FormRow label="2. Device Ethereum address (EIP-55 checksummed)" htmlFor={`${idPrefix}-address`}>
              <input id={`${idPrefix}-address`} type="text" autoComplete="off" placeholder="0x742d35Cc6634C0532925a3b844Bc454e4438f44e"
                value={deviceAddress} onChange={(e) => setDeviceAddress(e.target.value)} className="cloak-input font-mono-cloak w-full" />
            </FormRow>
            <FormRow label="3. 65-byte challenge signature (hex)" htmlFor={`${idPrefix}-sig`}>
              <input id={`${idPrefix}-sig`} type="password" autoComplete="off" placeholder="0x… (130 hex characters)"
                value={signatureHex} onChange={(e) => setSignatureHex(e.target.value)} className="cloak-input font-mono-cloak w-full" />
            </FormRow>
          </div>

          <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
            <input type="checkbox" className="mt-0.5" checked={disclosureAck} onChange={(e) => setDisclosureAck(e.target.checked)} />
            <span>
              I understand this uses <strong>hardware-derived software custody</strong> (not on-device <code className="font-mono-cloak">0zk</code> signing) and seals derived keys inside my local Windows DPAPI vault.
            </span>
          </label>

          <div className="flex justify-end">
            <button type="submit" className="cloak-btn-primary inline-flex items-center gap-1.5"
              disabled={!selectedDevice || !disclosureAck || !data.engineSupported || !sidecarVerified || submitting}>
              {submitting
                ? <><Loader2 aria-hidden="true" className="h-3.5 w-3.5 animate-spin" /><span>Deriving &amp; sealing…</span></>
                : <><Usb aria-hidden="true" className="h-3.5 w-3.5" /><span>Derive &amp; save to Windows vault</span></>}
            </button>
          </div>
        </form>
      )}
    </SectionCard>
  );
}
