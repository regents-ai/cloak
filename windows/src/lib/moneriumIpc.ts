import { cloakIpc } from "./ipc";
import type {
  MoneriumAccountKind,
  MoneriumChain,
  MoneriumDailySpendSummaryDto,
  MoneriumEnvironment,
  MoneriumJournalDto,
  MoneriumOAuthStartDto,
  MoneriumOrderDraftDto,
  MoneriumOrderIntentDto,
  MoneriumPreparedOrderDto,
  MoneriumRecipientKind,
  MoneriumSessionStatusDto,
  MoneriumSiweChallengeDto,
  MoneriumStatusDto,
} from "./monerium";

export const moneriumIpc = {
  status: (env: MoneriumEnvironment, viaTor: boolean) =>
    cloakIpc.moneriumAction<MoneriumStatusDto>("status", {
      environment: env,
      viaTor,
    }),
  saveClientId: (environment: MoneriumEnvironment, clientId?: string) =>
    cloakIpc.moneriumAction<{ clientId?: string | null }>("save_client_id", {
      environment,
      clientId,
    }),
  setUseTor: (useTor: boolean) =>
    cloakIpc.moneriumAction<{ useTor: boolean }>("set_use_tor", { useTor }),
  unlockProduction: () =>
    cloakIpc.moneriumAction<{ productionUnlocked: boolean; policyEpoch: number }>(
      "unlock_production",
      { environment: "production" },
    ),
  lockProduction: () =>
    cloakIpc.moneriumAction<{ productionUnlocked: boolean }>("lock_production", {}),
  reconcileStartup: (env: MoneriumEnvironment) =>
    cloakIpc.moneriumAction<{ reconciledCount: number }>("reconcile_startup", {
      environment: env,
    }),
  startOAuth: (params: {
    environment: MoneriumEnvironment;
    viaTor?: boolean;
    clientId?: string;
    email?: string;
    skipKycSandbox?: boolean;
  }) => cloakIpc.moneriumAction<MoneriumOAuthStartDto>("start_oauth", params),
  completeOAuth: (params: {
    environment: MoneriumEnvironment;
    viaTor?: boolean;
    state: string;
    code: string;
  }) =>
    cloakIpc.moneriumAction<MoneriumSessionStatusDto>("complete_oauth", params),
  disconnect: (environment: MoneriumEnvironment) =>
    cloakIpc.moneriumAction<MoneriumSessionStatusDto>("disconnect", {
      environment,
    }),
  buildSiweLink: (params: {
    environment: MoneriumEnvironment;
    chain: MoneriumChain;
    address: string;
  }) =>
    cloakIpc.moneriumAction<MoneriumSiweChallengeDto>("build_siwe_link", params),
  linkAddress: (params: {
    environment: MoneriumEnvironment;
    viaTor?: boolean;
    profileId: string;
    chain: MoneriumChain;
    address: string;
    signature: string;
  }) => cloakIpc.moneriumAction<Record<string, unknown>>("link_address", params),
  signAndLinkAddress: (params: {
    environment: MoneriumEnvironment;
    profileId: string;
    chain: MoneriumChain;
    address: string;
  }) => cloakIpc.moneriumAction<Record<string, unknown>>("sign_and_link_address", params),
  provisionIban: (params: {
    environment: MoneriumEnvironment;
    viaTor?: boolean;
    chain: MoneriumChain;
    address: string;
  }) => cloakIpc.moneriumAction<Record<string, unknown>>("provision_iban", params),
  moveIban: (params: {
    environment: MoneriumEnvironment;
    iban: string;
    chain: MoneriumChain;
    address: string;
  }) => cloakIpc.moneriumAction<Record<string, unknown>>("move_iban", params),
  sync: (params: {
    environment: MoneriumEnvironment;
    viaTor?: boolean;
    fallbackAddress?: string;
  }) =>
    cloakIpc.moneriumAction<{
      snapshot: Record<string, unknown>;
      journal: MoneriumJournalDto;
    }>("sync", params),
  prepareOrder: (params: {
    environment: MoneriumEnvironment;
    viaTor?: boolean;
    chain: MoneriumChain;
    accountKind: MoneriumAccountKind;
    sourceAddress: string;
    recipientName: string;
    recipientKind?: MoneriumRecipientKind;
    recipientCountry?: string;
    recipientIban: string;
    amountEur: string;
    memo?: string;
    sourceDraftId?: string;
  }) =>
    cloakIpc.moneriumAction<MoneriumPreparedOrderDto>("prepare_order", params),
  executeOrder: (params: {
    environment: MoneriumEnvironment;
    viaTor?: boolean;
    intentId: string;
    signature: string;
    riskAcknowledged: boolean;
    submitRemote?: boolean;
  }) =>
    cloakIpc.moneriumAction<{
      intent: MoneriumOrderIntentDto;
      submittedRemote: boolean;
    }>("execute_order", params),
  signAndExecuteOrder: (params: {
    environment: MoneriumEnvironment;
    intentId: string;
    riskAcknowledged: boolean;
    submitRemote?: boolean;
  }) =>
    cloakIpc.moneriumAction<{
      intent: MoneriumOrderIntentDto;
      submittedRemote: boolean;
    }>("sign_and_execute_order", params),
  dismissDraft: (environment: MoneriumEnvironment, draftId: string) =>
    cloakIpc.moneriumAction<MoneriumOrderDraftDto>("dismiss_draft", {
      environment,
      draftId,
    }),
  clearHistory: (environment: MoneriumEnvironment) =>
    cloakIpc.moneriumAction<MoneriumJournalDto>("clear_history", { environment }),
  updateDailyLimit: (environment: MoneriumEnvironment, limitEur: string) =>
    cloakIpc.moneriumAction<MoneriumDailySpendSummaryDto>("update_daily_limit", {
      environment,
      limitEur,
    }),
};
