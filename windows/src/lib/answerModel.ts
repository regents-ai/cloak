import { cloakIpc } from "./ipc";

let starting: Promise<unknown> | null = null;

/**
 * Before a question goes to Local AI from outside Chat, as the Mac's quick answer
 * (`RegentsCloakApp.swift:344`) and `summarizeNote`: with no server chosen and the built-in
 * model not running, the chosen answer model starts first, or else the first downloaded
 * one, as Start in Local Models does. A server the person chose answers as it is and is
 * never replaced. Questions asked while the model starts share that one start.
 */
export async function startAnswerModel(): Promise<void> {
  const [managed, catalog, state] = await Promise.all([
    cloakIpc.getManagedLlamaStatus(),
    cloakIpc.listGgufCatalog(),
    cloakIpc.getAppState(),
  ]);
  if (state.localServerUrl !== null || managed.running) return;
  const installed = catalog.models.filter((m) => m.installed);
  const model = installed.find((m) => m.name === state.defaultModel) ?? installed[0];
  if (model === undefined) return;
  starting ??= cloakIpc.startManagedLlama(model.id).finally(() => {
    starting = null;
  });
  await starting;
}
