import { useState } from "react";
import {
  Cloud,
  Lock,
  ShieldCheck,
  Slash,
} from "lucide-react";
import type { AppStateSnapshot, FirewallRulePatch } from "../types/cloak";
import { Disclosure, StatusPill, Switch } from "../components/Controls";

interface PrivateCloudViewProps {
  state: AppStateSnapshot;
  onUpdateRule: (patch: FirewallRulePatch) => Promise<void>;
  onOpenGeneral: () => void;
}

export function PrivateCloudView({
  state,
  onUpdateRule,
  onOpenGeneral,
}: PrivateCloudViewProps) {
  const [openAdvanced, setOpenAdvanced] = useState<Record<string, boolean>>({});
  const fw = state.firewallSnapshot;
  const profile = state.securityProfile;

  const toggleAdv = (id: string) =>
    setOpenAdvanced((prev) => ({ ...prev, [id]: !prev[id] }));

  return (
    <div className="mx-auto max-w-[860px] space-y-5 pb-8">
      <header className="space-y-1">
        <h1 className="text-[22px] font-semibold tracking-tight">Private Cloud</h1>
        <p className="text-[13px]" style={{ color: "var(--text-secondary)" }}>
          Four equal private inference rails — each keeps its own attestation, transport, and payment guarantees.
        </p>
      </header>

      {profile === "localOnly" && (
        <section
          role="status"
          className="cloak-card p-4 flex flex-wrap items-center justify-between gap-3"
          style={{
            background: "var(--status-amber-bg)",
            border: "1px solid var(--status-amber-border)",
          }}
        >
          <div className="flex items-start gap-2.5 min-w-0">
            <Slash
              aria-hidden="true"
              className="mt-0.5 h-4 w-4 shrink-0"
              style={{ color: "var(--status-amber)" }}
            />
            <div>
              <p className="text-[13px] font-semibold">
                Private Cloud is disabled with the &lsquo;Local PC only&rsquo; security profile
              </p>
              <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                Zero cloud inference requests, wallet RPC reads, or cloud keys can leave this PC until you change Where AI can run in General.
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onOpenGeneral}
            className="cloak-btn-primary shrink-0"
          >
            Open General…
          </button>
        </section>
      )}

      {/* NEAR AI (TEE) */}
      <ProviderCard
        title="NEAR AI · Confidential TEE"
        rail="Intel TDX + NVIDIA GPU enclave · E2EE v3 · Ed25519 signatures"
        summary="Per-field AEAD encryption (`X-Encryption-Version: 3`) verified against preflight Intel/GPU attestation keys before prompts leave this PC."
        status={
          profile === "privateCloud" ? (
            <StatusPill tone="green" icon={<ShieldCheck aria-hidden="true" className="h-3 w-3" />}>
              Allowed · E2EE v3
            </StatusPill>
          ) : (
            <StatusPill tone="neutral" icon={<Slash aria-hidden="true" className="h-3 w-3" />}>
              Blocked by profile
            </StatusPill>
          )
        }
        advancedOpen={Boolean(openAdvanced.near)}
        onToggleAdvanced={() => toggleAdv("near")}
      >
        <div className="space-y-3">
          <div className="flex items-center justify-between gap-3">
            <div>
              <p className="text-[12.5px] font-medium">Route NEAR AI through Tor</p>
              <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Hides your IP from NEAR and Intel attestation endpoints.
              </p>
            </div>
            <Switch
              label="Route NEAR AI through Tor"
              disabled={profile !== "privateCloud"}
              checked={fw.nearTor}
              onChange={(nearTor) => void onUpdateRule({ nearTor })}
            />
          </div>
          <div className="flex items-center justify-between gap-3">
            <div>
              <p className="text-[12.5px] font-medium">Require Ed25519 response signature</p>
              <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                Fail closed if NEAR omits a signed response receipt (tampered signatures always fail closed).
              </p>
            </div>
            <Switch
              label="Require NEAR response signature"
              disabled={profile !== "privateCloud"}
              checked={fw.nearRequireSignature}
              onChange={(nearRequireSignature) =>
                void onUpdateRule({ nearRequireSignature })
              }
            />
          </div>
        </div>
      </ProviderCard>

      {/* Direct Venice */}
      <ProviderCard
        title="Direct Venice"
        rail="Base USDC (x402 gasless EIP-3009) or API key · Zero-retention"
        summary="Private zero-retention inference backed by `cloak-sender` and deterministic SpendGuard daily/monthly caps."
        status={
          profile === "privateCloud" ? (
            <StatusPill tone="green" icon={<Cloud aria-hidden="true" className="h-3 w-3" />}>
              Allowed · {fw.tokenTor ? "Tor ON" : "Direct HTTPS"}
            </StatusPill>
          ) : (
            <StatusPill tone="neutral" icon={<Slash aria-hidden="true" className="h-3 w-3" />}>
              Blocked by profile
            </StatusPill>
          )
        }
        advancedOpen={Boolean(openAdvanced.venice)}
        onToggleAdvanced={() => toggleAdv("venice")}
      >
        <div className="flex items-center justify-between gap-3">
          <div>
            <p className="text-[12.5px] font-medium">Route Venice &amp; Boundless through Tor</p>
            <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              Routes token-funded cloud requests over bundled `tor.exe` to decouple your IP address.
            </p>
          </div>
          <Switch
            label="Route Venice and Boundless through Tor"
            disabled={profile !== "privateCloud"}
            checked={fw.tokenTor}
            onChange={(tokenTor) => void onUpdateRule({ tokenTor })}
          />
        </div>
      </ProviderCard>

      {/* Boundless Tempo */}
      <ProviderCard
        title="Boundless · Tempo Rail"
        rail="Tempo USDC.e · MPP pay-per-prompt · Cross-rail Relay.link bridge (Phase 2)"
        summary="Locally ABI-encoded TIP-20 payments paying gas in USDC.e with zero arbitrary calldata signing and portable `.cloakvault` backup parity."
        status={
          profile === "privateCloud" ? (
            <StatusPill tone="neutral">Phase 2 Wallet Bridge</StatusPill>
          ) : (
            <StatusPill tone="neutral" icon={<Slash aria-hidden="true" className="h-3 w-3" />}>
              Blocked by profile
            </StatusPill>
          )
        }
        advancedOpen={Boolean(openAdvanced.boundless)}
        onToggleAdvanced={() => toggleAdv("boundless")}
      >
        <div className="flex items-center justify-between gap-3">
          <div>
            <p className="text-[12.5px] font-medium">
              Opt-in Boundless attribution (<code className="font-mono-cloak">User-Agent: Cloak</code>)
            </p>
            <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              Strictly off by default and hard-blocked under Local PC only and zkAPI only.
            </p>
          </div>
          <Switch
            label="Send User-Agent Cloak to Boundless"
            disabled={profile !== "privateCloud"}
            checked={fw.boundlessAttribution}
            onChange={(boundlessAttribution) =>
              void onUpdateRule({ boundlessAttribution })
            }
          />
        </div>
      </ProviderCard>

      {/* zkAPI (Phase 3 Hyper-V Sealed MicroVM) */}
      <ProviderCard
        title="zkAPI · Anonymous Inference"
        rail="Ethereum ETH deposit · Fresh 1-time ZK keys over Tor · Cover traffic locked ON"
        summary="Runs inside a sealed NIC-less Linux guest VM booted over Windows HCS / Hyper-V (`AF_HYPERV`) with LUKS2 payment disk isolation (Phase 3)."
        status={
          <StatusPill tone="amber" icon={<Lock aria-hidden="true" className="h-3 w-3" />}>
            Phase 3 · Hyper-V MicroVM
          </StatusPill>
        }
        advancedOpen={Boolean(openAdvanced.zkapi)}
        onToggleAdvanced={() => toggleAdv("zkapi")}
      >
        <div className="flex items-center justify-between gap-3">
          <div>
            <p className="text-[12.5px] font-medium">Cover traffic over Tor</p>
            <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              Locked ON whenever Where AI can run is set to zkAPI only.
            </p>
          </div>
          <Switch
            label="Cover traffic over Tor"
            disabled={profile !== "privateCloud"}
            checked={fw.cover}
            onChange={(cover) => void onUpdateRule({ cover })}
          />
        </div>
      </ProviderCard>
    </div>
  );
}

function ProviderCard({
  title,
  rail,
  summary,
  status,
  advancedOpen,
  onToggleAdvanced,
  children,
}: {
  title: string;
  rail: string;
  summary: string;
  status: React.ReactNode;
  advancedOpen: boolean;
  onToggleAdvanced: () => void;
  children: React.ReactNode;
}) {
  return (
    <section className="cloak-card p-5 space-y-3">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div>
          <h2 className="text-[15px] font-semibold tracking-tight">{title}</h2>
          <p className="text-[12px]" style={{ color: "var(--text-muted)" }}>
            {rail}
          </p>
        </div>
        {status}
      </div>
      <p className="text-[12.5px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
        {summary}
      </p>
      <Disclosure
        title="Advanced transport & verification"
        open={advancedOpen}
        onToggle={onToggleAdvanced}
      >
        {children}
      </Disclosure>
    </section>
  );
}
