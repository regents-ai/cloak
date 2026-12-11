// One chat request to Cloak's own gateway on this computer. Nothing here depends on LM Studio, so
// it can be checked against a stand-in for Cloak. Uses node:http rather than fetch: Cloak answers
// only once the whole reply is ready, which can take longer than fetch waits for an answer.
import { request, type IncomingMessage } from "node:http";

export type Question = {
  address: string;
  key: string;
  model: string;
  route: string;
  messages: object[];
  tools: object[];
  signal: AbortSignal;
};

export type ToolCall = { id?: string; name: string; arguments: string };

export const problems = {
  address: "Cloak's address must be on this computer, such as http://127.0.0.1:8742/v1.",
  key: "Paste your Cloak key in this add-on's settings. Make one in Cloak under Settings, Connected Apps.",
  notRunning: "Cloak isn't running. Open Cloak, then try again.",
  keyRefused: "Cloak didn't accept this key. Make a new one in Cloak under Settings, Connected Apps.",
  appsPaused: "Connected Apps are paused in Cloak. Resume them, then try again.",
  appPaused: "This add-on is paused in Cloak. Resume it in Connected Apps, then try again.",
  noLocalModel: "Cloak has no local model ready. Set one up in Cloak, then try again.",
  noModels: "Cloak lists no models right now. Name a model in this chat's settings.",
};

const byCode: Record<string, string> = {
  invalid_api_key: problems.keyRefused,
  connected_apps_paused: problems.appsPaused,
  app_paused: problems.appPaused,
  local_unavailable: problems.noLocalModel,
};

// "This computer only" and "Cheapest" send Cloak's route header and, with no model named, ask for
// Cloak's own model name for that route. Under Cloak's rules no header is sent and, with no model
// named, the first model Cloak lists is asked for, since Cloak refuses a request with no model.
const routes: Partial<Record<string, { header: string; model: string }>> = {
  local: { header: "local", model: "cloak-local-only" },
  economy: { header: "economy", model: "cloak-auto-economy" },
};

type Delta = {
  content?: string | null;
  tool_calls?: { index: number; id?: string; function: { name?: string; arguments?: string } }[];
};

/** Sends the chat to Cloak, hands each piece of text to `onText`, and returns the tool calls. */
export async function ask(question: Question, onText: (text: string) => void): Promise<ToolCall[]> {
  const host = URL.parse(question.address)?.hostname ?? "";
  if (host !== "localhost" && host !== "[::1]" && !/^127(\.\d{1,3}){3}$/.test(host)) throw new Error(problems.address);
  const key = question.key.trim();
  if (!/^cloak-[0-9a-f]{64}$/.test(key)) throw new Error(problems.key);
  const base = question.address.replace(/\/+$/, "");
  const route = routes[question.route];
  const model = question.model || route?.model || (await firstModel(base, key, question.signal));
  const tools = question.tools.length > 0 ? { tools: question.tools } : {};
  const body = JSON.stringify({ model, messages: question.messages, stream: true, ...tools });
  const headers = { "content-type": "application/json", ...(route && { "x-cloak-route": route.header }) };
  const calls: ToolCall[] = [];
  for await (const data of events(await send(`${base}/chat/completions`, key, question.signal, headers, body))) {
    if (data === "[DONE]") break;
    for (const { delta } of (JSON.parse(data) as { choices: { delta: Delta }[] }).choices) {
      if (delta.content) onText(delta.content);
      for (const part of delta.tool_calls ?? []) {
        const call = (calls[part.index] ??= { id: part.id, name: "", arguments: "" });
        call.name += part.function.name ?? "";
        call.arguments += part.function.arguments ?? "";
      }
    }
  }
  return calls;
}

async function firstModel(base: string, key: string, signal: AbortSignal): Promise<string> {
  const list = JSON.parse(await text(await send(`${base}/models`, key, signal))) as { data: { id: string }[] };
  if (list.data.length === 0) throw new Error(problems.noModels);
  return list.data[0].id;
}

async function send(url: string, key: string, signal: AbortSignal, headers = {}, body?: string): Promise<IncomingMessage> {
  const response = await new Promise<IncomingMessage>((resolve, reject) => {
    const method = body === undefined ? "GET" : "POST";
    const sent = request(url, { method, headers: { ...headers, authorization: `Bearer ${key}` }, signal }, resolve);
    sent.on("error", (error: NodeJS.ErrnoException) => reject(error.code === "ECONNREFUSED" ? new Error(problems.notRunning) : error));
    sent.end(body);
  });
  response.setEncoding("utf8");
  if (response.statusCode === 200) return response;
  const { error } = JSON.parse(await text(response)) as { error: { code: string; message: string } };
  throw new Error(byCode[error.code] ?? `Cloak: ${error.message}`);
}

async function text(response: IncomingMessage): Promise<string> {
  let all = "";
  for await (const chunk of response) all += chunk;
  return all;
}

/** Yields the data of each server-sent event, however the network splits the stream. */
async function* events(response: IncomingMessage): AsyncGenerator<string> {
  const data: string[] = [];
  let rest = "";
  for await (const chunk of response) {
    const lines = (rest + chunk).split("\n");
    rest = lines.pop() ?? "";
    for (const raw of lines) {
      const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
      if (line === "" && data.length > 0) yield data.splice(0).join("\n");
      else if (line.startsWith("data:")) data.push(line.slice(line.startsWith("data: ") ? 6 : 5));
    }
  }
}
