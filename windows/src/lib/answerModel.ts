import { cloakIpc } from "./ipc";

let starting: Promise<unknown> | null = null;

export async function startAnswerModel(): Promise<void> {
  const [managed, catalog, state] = await Promise.all([cloakIpc.getManagedLlamaStatus(), cloakIpc.listGgufCatalog(), cloakIpc.getAppState()]);
  if (state.localServerUrl !== null || managed.running) return;
  const installed = catalog.models.filter((m) => m.installed);
  const model = installed.find((m) => m.name === state.defaultModel) ?? installed[0];
  if (!model) return;
  starting ??= cloakIpc.startManagedLlama(model.id).finally(() => { starting = null; });
  await starting;
}
