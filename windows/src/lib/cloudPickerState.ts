import {
  DOOR_ROUTE_META, type AppStateSnapshot, type ChainBalanceSummaryDto, type DoorRoute,
  type OrbioSuiteStatusDto, type Phase3RuntimeStatusDto, type ProviderCredentialsStatusDto, type VeniceCreditBalanceDto,
} from "../types/cloak.ts";
import type { CloudProviderTab } from "./navigation.ts";

const USD_FMT = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" });

export type CloudRouteId = Exclude<DoorRoute, "local">;

export interface OgStatusLite {
  authKind: "none" | "developerApiKey" | "chatSession" | "refreshUncertain";
  walletAddress: string | null;
  paymentUncertainPending?: boolean;
}
export interface OgOpgLite {
  opgBalanceDisplay: string;
  opgBalanceWei?: string;
  hasMinimumGas: boolean;
}

export interface CloudProviderItemState {
  isReady: boolean;
  actionLabel: string;
  creditsText: string;
  detail: string;
}

export interface CloudProviderMeta {
  route: CloudRouteId;
  title: string;
  subtitle: (state: AppStateSnapshot) => string;
  tab: Exclude<CloudProviderTab, "wallets">;
  group: "private" | "other";
}

export const CLOUD_PROVIDERS: readonly CloudProviderMeta[] = [
  { route: "zkapi", title: "Anon Inference", subtitle: () => "Unlinkable zkAPI · ETH deposit", tab: "zkapi", group: "private" },
  { route: "near", title: "NEAR TEE", subtitle: () => "Sealed hardware · NEAR key", tab: "near", group: "private" },
  { route: "phala", title: "Phala", subtitle: () => "Verified TEE · Phala key", tab: "phala", group: "private" },
  { route: "tempo", title: "Boundless", subtitle: () => "Tempo USDC.e · Local rewrite", tab: "boundless", group: "private" },
  { route: "venice", title: "Venice", subtitle: (s) => `Zero-retention · ${s.venicePays === "key" ? "DIEM / key" : "Base USDC"}`, tab: "venice", group: "private" },
  { route: "surplus", title: "Surplus", subtitle: () => "Order-book · ZDR / Base USDC", tab: "surplus", group: "private" },
  { route: "chutes", title: "Chutes", subtitle: () => "SN64 · Standard HTTPS / E2EE", tab: "chutes", group: "private" },
  { route: "orbio_incognito", title: "Orbio Incognito", subtitle: () => "Attested TEE · Orbio OAuth", tab: "orbio", group: "private" },
  { route: "orbio_gateway", title: "Orbio Gateway", subtitle: () => "Model gateway · Orbio OAuth", tab: "orbio", group: "private" },
  { route: "opengradient_private", title: "OpenGradient Private", subtitle: () => "Confidential OHTTP · No wallet", tab: "opengradient", group: "private" },
  { route: "opengradient_verified", title: "OpenGradient Verified", subtitle: () => "Base $OPG x402 · Pinned TEE TLS", tab: "opengradient", group: "private" },
  { route: "prime_inference", title: "Prime", subtitle: () => "Prime Inference · API key", tab: "prime_inference", group: "other" },
  { route: "openrouter", title: "OpenRouter", subtitle: () => "Hard provider allowlist · API key", tab: "openrouter", group: "other" },
  { route: "engy", title: "Engy", subtitle: () => "SN53 · ZDR / Region / TOPLOC", tab: "engy", group: "other" },
  { route: "deepinfra", title: "DeepInfra", subtitle: () => "Direct serving host · API key", tab: "deepinfra", group: "other" },
  { route: "akashml", title: "AkashML", subtitle: () => "Direct host · API key", tab: "akashml", group: "other" },
];

export const cloudTabForRoute = (route: CloudRouteId): Exclude<CloudProviderTab, "wallets"> =>
  CLOUD_PROVIDERS.find((p) => p.route === route)?.tab ?? "near";

export function evaluateCloudProviderState(
  route: CloudRouteId,
  ctx: {
    state: Pick<AppStateSnapshot, "platform" | "venicePays">;
    credentialsStatus: ProviderCredentialsStatusDto | null;
    phase3Status: Phase3RuntimeStatusDto | null;
    balances: ChainBalanceSummaryDto | null;
    veniceCredit: VeniceCreditBalanceDto | null;
    orbio: OrbioSuiteStatusDto | null;
    og: OgStatusLite | null;
    ogOpg: OgOpgLite | null;
  },
): CloudProviderItemState {
  const { state, credentialsStatus: creds, phase3Status: p3, balances, veniceCredit, orbio, og, ogOpg } = ctx;
  const findChain = (pred: (id: string, name: string) => boolean) =>
    balances?.chains.find((c) => pred(c.id.toLowerCase(), c.name.toLowerCase()));

  switch (route) {
    case "zkapi": {
      if (state.platform === "linux" || p3?.zkapiSupported === false) {
        return { isReady: false, actionLabel: "Configure", creditsText: "Unavailable", detail: "Sealed VM / zkAPI is not available on this platform yet" };
      }
      const ethChain = findChain((id, name) => id.includes("zkapi") || id.includes("eth") || name.includes("zkapi"));
      if (ethChain?.unavailable) {
        return { isReady: false, actionLabel: "Configure", creditsText: "Check failed", detail: ethChain.error ?? "Could not check zkAPI deposit" };
      }
      if (ethChain?.hasBalance) {
        return { isReady: true, actionLabel: "Configure", creditsText: ethChain.amountText, detail: `Ready · ${ethChain.amountText}` };
      }
      const text = balances?.totalEthText ?? ethChain?.amountText ?? "0 ETH";
      return { isReady: false, actionLabel: "Deposit", creditsText: text, detail: "Deposit ETH in Cloud AI to use Anon Inference" };
    }
    case "near": {
      if (creds?.hasNearKey) {
        return { isReady: true, actionLabel: "Configure", creditsText: "API key", detail: "NEAR AI API key saved" };
      }
      return { isReady: false, actionLabel: "Add key", creditsText: "No key", detail: "Add a NEAR AI API key in Cloud AI" };
    }
    case "tempo": {
      const chain = findChain((id, name) => id.includes("tempo") || id.includes("boundless") || name.includes("tempo") || name.includes("boundless"));
      if (chain?.unavailable) {
        return { isReady: false, actionLabel: "Configure", creditsText: "Check failed", detail: chain.error ?? "Could not read Boundless balance" };
      }
      if (chain?.hasBalance) {
        return { isReady: true, actionLabel: "Configure", creditsText: chain.amountText, detail: `Ready · ${chain.amountText}` };
      }
      if (chain && !chain.address) {
        return { isReady: false, actionLabel: "Add wallet", creditsText: "No wallet", detail: "Create a Tempo wallet in Cloud AI" };
      }
      return { isReady: false, actionLabel: "Fund", creditsText: chain?.amountText ?? "$0.00", detail: "Add Tempo USDC.e to use Boundless" };
    }
    case "venice": {
      if (state.venicePays === "key") {
        if (!creds?.hasVeniceKey) {
          return { isReady: false, actionLabel: "Add key", creditsText: "No key", detail: "Add a Venice API key in Cloud AI" };
        }
        if (veniceCredit?.apiKeyStop) {
          return { isReady: false, actionLabel: "Fix key", creditsText: "Key error", detail: veniceCredit.apiKeyStop };
        }
        if (veniceCredit && veniceCredit.apiKeyCanSpend === false) {
          return { isReady: false, actionLabel: "Fix key", creditsText: "Denied", detail: "Venice API key cannot spend" };
        }
        const diem = veniceCredit?.apiKeyDiem ?? 0;
        const usd = veniceCredit?.apiKeyUsd ?? 0;
        const bundled = veniceCredit?.apiKeyBundledCredits ?? 0;
        if (veniceCredit && veniceCredit.apiKeyDiem !== null && veniceCredit.apiKeyUsd !== null && diem <= 0 && usd <= 0 && bundled <= 0) {
          return { isReady: false, actionLabel: "Top up", creditsText: "$0.00", detail: "Venice account has 0 credits" };
        }
        const parts: string[] = [];
        if (diem > 0) parts.push(`${diem.toFixed(2)} DIEM`);
        if (usd > 0) parts.push(USD_FMT.format(usd));
        else if (bundled > 0 && parts.length === 0) parts.push(USD_FMT.format(bundled));
        const creditsText = parts.length > 0 ? parts.join(" · ") : "API key";
        return { isReady: true, actionLabel: "Configure", creditsText, detail: `Ready · ${creditsText}` };
      }
      const walletUsd = veniceCredit?.walletCreditUsd ?? 0;
      const baseMicro = veniceCredit?.walletBaseUsdcMicro ?? 0;
      const chain = findChain((id, name) => id.includes("venice") || name.includes("venice"));
      if (walletUsd > 0) {
        const text = USD_FMT.format(walletUsd);
        return { isReady: true, actionLabel: "Configure", creditsText: text, detail: `Ready · ${text} Venice credit` };
      }
      if (baseMicro > 0) {
        const text = `${USD_FMT.format(baseMicro / 1_000_000)} Base`;
        return { isReady: true, actionLabel: "Top up", creditsText: text, detail: `${text} ready to top up Venice` };
      }
      if (chain?.hasBalance) {
        return { isReady: true, actionLabel: "Configure", creditsText: chain.amountText, detail: `Ready · ${chain.amountText}` };
      }
      if (chain && !chain.address) {
        return { isReady: false, actionLabel: "Add wallet", creditsText: "No wallet", detail: "Create a Venice Base wallet in Cloud AI" };
      }
      return { isReady: false, actionLabel: "Fund", creditsText: chain?.amountText ?? "$0.00", detail: "Add Venice credit or Base USDC" };
    }
    case "surplus": {
      if (creds?.hasSurplusKey) {
        return { isReady: true, actionLabel: "Configure", creditsText: "API key", detail: "Surplus API key saved" };
      }
      const chain = findChain((id, name) => id.includes("surplus") || name.includes("surplus"));
      if (chain?.hasBalance) {
        return { isReady: true, actionLabel: "Configure", creditsText: chain.amountText, detail: `Ready · ${chain.amountText}` };
      }
      return { isReady: false, actionLabel: "Add key", creditsText: chain?.amountText ?? "No key", detail: "Add a Surplus API key or fund Base USDC in Cloud AI" };
    }
    case "orbio_incognito":
    case "orbio_gateway": {
      const conn = orbio?.connection;
      if (conn?.state === "connected") {
        const bal = conn.keyInfo?.balanceUsd;
        const creditsText = typeof bal === "number" && Number.isFinite(bal) ? USD_FMT.format(bal) : "Connected";
        const funded = bal == null || (Number.isFinite(bal) && bal > 0);
        const workerReady = route === "orbio_gateway" || orbio?.incognitoWorkerReady !== false;
        if (!funded) return { isReady: false, actionLabel: "Fund", creditsText, detail: "Orbio account balance is $0.00" };
        if (!workerReady) return { isReady: false, actionLabel: "Configure", creditsText, detail: orbio?.incognitoWorkerDetail ?? "Orbio Incognito worker not ready" };
        return { isReady: true, actionLabel: "Configure", creditsText, detail: `Ready · ${creditsText}` };
      }
      if (conn?.state === "refreshUncertain") {
        return { isReady: false, actionLabel: "Reconnect", creditsText: "Reconnect", detail: "Orbio session needs reconnection" };
      }
      const configured = creds?.configuredProviders?.includes(route);
      if (configured) {
        return { isReady: true, actionLabel: "Configure", creditsText: "Connected", detail: "Orbio account connected" };
      }
      return { isReady: false, actionLabel: "Sign in", creditsText: "Not signed in", detail: "Sign in to Orbio in Cloud AI" };
    }
    case "opengradient_private": {
      const configured = og ? (og.authKind === "developerApiKey" || og.authKind === "chatSession") : Boolean(creds?.configuredProviders?.includes(route));
      if (configured) {
        const text = og?.authKind === "chatSession" ? "Signed in" : "API key";
        return { isReady: true, actionLabel: "Configure", creditsText: text, detail: `OpenGradient Private ready (${text})` };
      }
      return { isReady: false, actionLabel: "Sign in", creditsText: "Not signed in", detail: "Sign in or add an OpenGradient key in Cloud AI" };
    }
    case "opengradient_verified": {
      const hasWallet = Boolean(og?.walletAddress) || Boolean(creds?.configuredProviders?.includes(route));
      if (!hasWallet) {
        return { isReady: false, actionLabel: "Add wallet", creditsText: "No wallet", detail: "Create an OpenGradient Base $OPG wallet in Cloud AI" };
      }
      if (og?.paymentUncertainPending) {
        return { isReady: false, actionLabel: "Configure", creditsText: ogOpg?.opgBalanceDisplay ?? "Pending", detail: "Pending $OPG payment guard needs review" };
      }
      if (ogOpg) {
        const numeric = Number.parseFloat(ogOpg.opgBalanceDisplay.replaceAll(",", ""));
        const funded = Number.isFinite(numeric) ? numeric > 0 : Boolean(ogOpg.opgBalanceWei && ogOpg.opgBalanceWei !== "0");
        const disp = ogOpg.opgBalanceDisplay || "0 OPG";
        if (funded && ogOpg.hasMinimumGas) {
          return { isReady: true, actionLabel: "Configure", creditsText: disp, detail: `Ready · ${disp}` };
        }
        return { isReady: false, actionLabel: "Fund", creditsText: disp, detail: funded ? "Needs Base ETH for Permit2 gas" : "Fund Base $OPG wallet in Cloud AI" };
      }
      return { isReady: false, actionLabel: "Configure", creditsText: "Wallet ready", detail: "Check Base $OPG balance in Cloud AI" };
    }
    default: {
      const hasKey = Boolean(creds?.configuredProviders?.includes(route));
      const title = DOOR_ROUTE_META[route].shortLabel;
      return hasKey
        ? { isReady: true, actionLabel: "Configure", creditsText: "API key", detail: `${title} API key saved` }
        : { isReady: false, actionLabel: "Add key", creditsText: "No key", detail: `Add a ${title} API key in Cloud AI` };
    }
  }
}
