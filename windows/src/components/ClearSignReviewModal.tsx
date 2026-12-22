import { useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, Copy, ShieldCheck, XCircle } from "lucide-react";
import { Disclosure, Modal } from "./Controls";
import { AlertBanner, ConfirmActionBar, SubtlePanel } from "./primitives";
import { useAsyncAction } from "../lib/hooks";
import { shieldedWalletIpc } from "../lib/shieldedWalletIpc";
import {
  HARDWARE_TX_SIGNING_DISCLOSURE,
  evaluateClearSignApprovalGate,
  isMainnetChainId,
  shortShieldedAddress,
} from "../lib/shieldedWallet";
import type { ClearSignPreviewResponseDto, HardwareDeviceDto } from "../types/shieldedWallet";

export type ClearSignSignerMode = "local" | "usb_hardware";

export interface ClearSignReviewModalProps {
  open: boolean;
  chainId: number;
  nonce: number;
  preview: ClearSignPreviewResponseDto;
  isOffline: boolean;
  isSafeMode?: boolean;
  policyNotice?: string | null;
  mutated?: boolean;
  onCopy: (text: string, label: string) => void;
  onClose: () => void;
  onConfirm: (opts: {
    allowMainnet: boolean;
    riskAcknowledged: boolean;
    signerMode: ClearSignSignerMode;
    usbDevice: HardwareDeviceDto | null;
  }) => Promise<void>;
}

function AckCheckbox({
  checked,
  disabled,
  label,
  onChange,
}: {
  checked: boolean;
  disabled: boolean;
  label: string;
  onChange: (checked: boolean) => void;
}) {
  return (
    <label className="flex items-start gap-2.5 text-[12.5px] cursor-pointer">
      <input
        type="checkbox"
        className="mt-0.5"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span>{label}</span>
    </label>
  );
}

export function ClearSignReviewModal({
  open,
  chainId,
  nonce,
  preview,
  isOffline,
  isSafeMode = false,
  policyNotice = null,
  mutated = false,
  onCopy,
  onClose,
  onConfirm,
}: ClearSignReviewModalProps) {
  const [allowMainnet, setAllowMainnet] = useState(false);
  const [riskAck, setRiskAck] = useState(false);
  const [showDetails, setShowDetails] = useState(false);
  const [signerMode, setSignerMode] = useState<ClearSignSignerMode>("local");
  const [usbDevices, setUsbDevices] = useState<HardwareDeviceDto[]>([]);
  const [scanningUsb, setScanningUsb] = useState(false);
  const usbScanGenRef = useRef(0);

  const allowedUsbDevice = usbDevices.find((d) => d.versionAllowed) ?? null;

  const scanUsbDevices = async () => {
    const gen = ++usbScanGenRef.current;
    setScanningUsb(true);
    try {
      const resp = await shieldedWalletIpc.hardwareDevices(0);
      if (usbScanGenRef.current === gen) {
        setUsbDevices(resp.devices ?? []);
      }
    } catch {
      if (usbScanGenRef.current === gen) {
        setUsbDevices([]);
      }
    } finally {
      if (usbScanGenRef.current === gen) {
        setScanningUsb(false);
      }
    }
  };

  const submitAct = useAsyncAction(async () => {
    await onConfirm({
      allowMainnet,
      riskAcknowledged: riskAck,
      signerMode,
      usbDevice: signerMode === "usb_hardware" ? allowedUsbDevice : null,
    });
    onClose();
  });

  const baseDisabledReason = evaluateClearSignApprovalGate({
    chainId,
    preview,
    mutated,
    isOffline,
    allowMainnet,
    riskAcknowledged: riskAck,
  });
  const disabledReason =
    baseDisabledReason ??
    (signerMode === "usb_hardware"
      ? !allowedUsbDevice
        ? "Connect an allowed USB Ledger or Trezor device and click Rescan USB first."
        : !allowedUsbDevice.deviceAddress
          ? "Unlock your USB device and open the Ethereum app so Cloak can verify its hardware signer address."
          : null
      : null);

  const destination = preview.decoded.spenderOrRecipient ?? preview.decoded.target;
  const isMainnet = isMainnetChainId(chainId);
  const needsRiskAck = preview.requiresExplicitRiskAck || preview.binding.requiresExplicitRiskAck === true;
  const sim = preview.simulation;

  return (
    <Modal
      open={open}
      onClose={() => !submitAct.busy && onClose()}
      title={preview.decoded.action}
      subtitle={`${preview.decoded.protocol} · Clear-Signing review`}
      maxWidth="max-w-lg"
    >
      <div className="space-y-3.5 text-[13px]">
        {mutated && (
          <AlertBanner tone="err" role="alert" title="Changed after review">
            The transaction changed after preview generation. Close and re-verify before signing.
          </AlertBanner>
        )}

        {isMainnet && (
          <div className="space-y-2">
            <AlertBanner tone="warn" title="Mainnet opt-in required">
              Local test chain and Sepolia broadcast by default. Mainnet (Chain {chainId}) spends real funds and requires explicit opt-in.
            </AlertBanner>
            <AckCheckbox
              checked={allowMainnet}
              disabled={submitAct.busy || mutated}
              label={`Enable live mainnet broadcast on Chain ${chainId}`}
              onChange={setAllowMainnet}
            />
          </div>
        )}

        <SubtlePanel className="space-y-2">
          <div className="flex items-start gap-2">
            {preview.decoded.blindCalldataWarning ? (
              <AlertTriangle aria-hidden="true" className="h-4 w-4 text-err shrink-0 mt-0.5" />
            ) : (
              <ShieldCheck aria-hidden="true" className="h-4 w-4 text-ok shrink-0 mt-0.5" />
            )}
            <p className="min-w-0 break-words font-medium text-ink">{preview.decoded.summary}</p>
          </div>
          {preview.decoded.amountFormatted && (
            <div className="flex items-center justify-between text-[12px]">
              <span className="text-sec">Amount</span>
              <span className="font-semibold tabular-nums">{preview.decoded.amountFormatted}</span>
            </div>
          )}
          <div className="flex items-center justify-between gap-2 text-[12px]">
            <span className="text-sec">Target / Spender</span>
            <span className="inline-flex items-center gap-1.5 font-mono-cloak">
              <span title={destination}>{shortShieldedAddress(destination)}</span>
              <button
                type="button"
                aria-label="Copy target address"
                className="cloak-btn-secondary px-1.5 py-0.5 text-[11px]"
                onClick={() => onCopy(destination, "Target address")}
              >
                <Copy aria-hidden="true" className="h-3 w-3" />
              </button>
            </span>
          </div>
          {sim && (
            <div className="flex items-center justify-between gap-2 text-[12px]">
              <span className="text-sec">Simulation</span>
              <span className={`inline-flex items-center gap-1 ${sim.status === "ok" ? "text-ok" : "text-err"}`}>
                {sim.status === "ok" ? (
                  <CheckCircle2 aria-hidden="true" className="h-3.5 w-3.5" />
                ) : (
                  <XCircle aria-hidden="true" className="h-3.5 w-3.5" />
                )}
                <span className="min-w-0 break-words text-right">
                  {sim.status === "ok"
                    ? sim.routedViaTor ? "Checked over Tor" : "Simulated on local test chain"
                    : sim.revertReason ?? "Simulation reverted"}
                </span>
              </span>
            </div>
          )}
        </SubtlePanel>

        {(preview.risks.length > 0 || Boolean(policyNotice) || needsRiskAck) && (
          <div className="space-y-2">
            {policyNotice && (
              <AlertBanner tone="warn" title="Safe policy escalation">{policyNotice}</AlertBanner>
            )}
            {preview.risks.map((flag) => (
              <AlertBanner
                key={`${flag.code}:${flag.title}`}
                tone={flag.severity === "critical" ? "err" : "warn"}
                title={flag.title}
              >
                {flag.detail}
              </AlertBanner>
            ))}
            {preview.risks.length === 0 && !policyNotice && needsRiskAck && (
              <AlertBanner tone="warn" title="Additional confirmation required">
                This transaction requires explicit confirmation before signing or broadcasting.
              </AlertBanner>
            )}
            {needsRiskAck && (
              <AckCheckbox
                checked={riskAck}
                disabled={submitAct.busy || mutated}
                label="I understand this safety warning and still want to continue."
                onChange={setRiskAck}
              />
            )}
          </div>
        )}

        <Disclosure
          title="Signing method, technical details & review lock"
          open={showDetails}
          onToggle={() => setShowDetails((v) => !v)}
        >
          <div className="space-y-2 text-[11.5px] text-sec">
            <div className="flex flex-wrap items-center gap-2">
              <label className="text-[12px] text-ink" htmlFor="clear-sign-signer-mode">
                Signer
              </label>
              <select
                id="clear-sign-signer-mode"
                className="cloak-input text-[12px]"
                disabled={submitAct.busy}
                value={signerMode}
                onChange={(e) => {
                  const next = e.target.value as ClearSignSignerMode;
                  setSignerMode(next);
                  if (next === "usb_hardware" && usbDevices.length === 0) {
                    void scanUsbDevices();
                  }
                }}
              >
                <option value="local">Local Cloak Wallet</option>
                <option value="usb_hardware">USB Hardware (Ledger / Trezor)</option>
              </select>
              {signerMode === "usb_hardware" && (
                <button
                  type="button"
                  className="cloak-btn-secondary text-[11.5px]"
                  disabled={scanningUsb || submitAct.busy}
                  onClick={() => void scanUsbDevices()}
                >
                  {scanningUsb ? "Scanning…" : "Rescan USB"}
                </button>
              )}
            </div>
            {signerMode === "usb_hardware" && (
              <div className="space-y-1 text-[11.5px]">
                <p>
                  {allowedUsbDevice
                    ? `${allowedUsbDevice.vendor} ${allowedUsbDevice.model} ready (fw ${allowedUsbDevice.firmwareVersion ?? "verified"})`
                    : usbDevices[0]?.blockReason ?? "No allowed USB Ledger or Trezor detected yet."}
                </p>
                {allowedUsbDevice?.deviceAddress && (
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-sec">Hardware signer</span>
                    <span className="inline-flex items-center gap-1.5 font-mono-cloak">
                      <span title={allowedUsbDevice.deviceAddress}>
                        {shortShieldedAddress(allowedUsbDevice.deviceAddress)}
                      </span>
                      <button
                        type="button"
                        className="cloak-btn-secondary px-1.5 py-0.5 text-[11px]"
                        onClick={() => onCopy(allowedUsbDevice.deviceAddress ?? "", "Hardware signer address")}
                      >
                        Copy
                      </button>
                    </span>
                  </div>
                )}
              </div>
            )}
            <p className="font-mono-cloak">
              Chain {chainId} · Nonce {nonce} · Selector {preview.decoded.selectorHex}
            </p>
            <div className="flex items-center justify-between gap-2">
              <code className="min-w-0 flex-1 font-mono-cloak truncate">{preview.binding.localClearSigningDigestHex}</code>
              <button
                type="button"
                className="cloak-btn-secondary px-1.5 py-0.5 text-[11px] shrink-0"
                onClick={() => onCopy(preview.binding.localClearSigningDigestHex, "Review lock digest")}
              >
                Copy
              </button>
            </div>
            {preview.decoded.subcalls?.map((sub, i) => (
              <p key={i}>{i + 1}. {sub.summary}</p>
            ))}
            <p className="pt-1 text-[11px]">{HARDWARE_TX_SIGNING_DISCLOSURE}</p>
          </div>
        </Disclosure>

        {submitAct.error && <AlertBanner tone="err" role="alert">{submitAct.error}</AlertBanner>}

        <ConfirmActionBar
          confirmLabel={
            signerMode === "usb_hardware"
              ? "Sign on USB Device"
              : isSafeMode
                ? "Execute Safe Tx"
                : "Sign & Broadcast"
          }
          busyLabel={signerMode === "usb_hardware" ? "Confirm on USB device…" : "Broadcasting…"}
          busy={submitAct.busy}
          disabled={disabledReason !== null}
          onCancel={onClose}
          onConfirm={() => { if (!disabledReason && !submitAct.busy) void submitAct.run(); }}
        />
        {disabledReason && !submitAct.busy && <p className="text-[11.5px] text-sec text-right">{disabledReason}</p>}
      </div>
    </Modal>
  );
}
