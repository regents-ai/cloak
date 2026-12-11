// Runs the add-on's generate() against a stand-in for Cloak's gateway on a random loopback port and a
// stand-in for LM Studio's controller that records every call made to it.
import assert from "node:assert/strict";
import { createServer, type IncomingHttpHeaders, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { after, before, beforeEach, test } from "node:test";
import { Chat, type ChatMessageData, type GeneratorController, type LLMTool } from "@lmstudio/sdk";
import { problems } from "../src/cloak.ts";
import { generate } from "../src/generator.ts";

const key = `cloak-${"0f".repeat(32)}`;
let seen: { url?: string; headers: IncomingHttpHeaders; body: string }[] = [];
let models: string[] = [];
let reply: (res: ServerResponse) => void = () => {};

const cloak = createServer(async (req, res) => {
  let body = "";
  for await (const chunk of req) body += chunk;
  seen.push({ url: req.url, headers: req.headers, body });
  if (req.url === "/v1/models") {
    res.writeHead(200, { "content-type": "application/json", connection: "close" });
    res.end(JSON.stringify({ object: "list", data: models.map((id) => ({ id, object: "model" })) }));
  } else {
    reply(res);
  }
});
let address = "";

before(async () => {
  await new Promise<void>((resolve) => cloak.listen(0, "127.0.0.1", resolve));
  address = `http://127.0.0.1:${(cloak.address() as AddressInfo).port}/v1`;
});
after(() => {
  cloak.closeAllConnections();
  cloak.close();
});
beforeEach(() => {
  seen = [];
  models = ["anthropic/claude-sonnet-4-6", "qwen/qwen3-8b"];
});

// Cloak's buffered answer: one chat.completion.chunk holding the whole message, then [DONE].
function event(delta: object) {
  return `data: ${JSON.stringify({ id: "chatcmpl-1", object: "chat.completion.chunk", choices: [{ index: 0, delta, finish_reason: "stop" }] })}\n\n`;
}
function answer(delta: object) {
  return (res: ServerResponse) => {
    res.writeHead(200, { "content-type": "text/event-stream", connection: "close" });
    res.end(`${event(delta)}data: [DONE]\n\n`);
  };
}
function refuse(status: number, code: string, message: string) {
  return (res: ServerResponse) => {
    res.writeHead(status, { "content-type": "application/json", connection: "close" });
    res.end(JSON.stringify({ error: { message, type: code, code, param: null } }));
  };
}

function run(settings: Record<string, string> = {}, chat = Chat.from([{ role: "user", content: "Hello" }]), tools: LLMTool[] = []) {
  const values: Record<string, string> = { address, key, model: "", route: "rules", ...settings };
  const config = { get: (field: string) => values[field] };
  const calls: unknown[][] = [];
  const record = (name: string) => (...args: unknown[]) => void calls.push([name, ...args]);
  const abort = new AbortController();
  const ctl = {
    abortSignal: abort.signal,
    getPluginConfig: () => config,
    getGlobalPluginConfig: () => config,
    getToolDefinitions: () => tools,
    fragmentGenerated: record("text"),
    toolCallGenerationStarted: record("started"),
    toolCallGenerationNameReceived: record("name"),
    toolCallGenerationArgumentFragmentGenerated: record("arguments"),
    toolCallGenerationEnded: record("ended"),
    toolCallGenerationFailed: record("failed"),
  } as unknown as GeneratorController;
  return { done: generate(ctl, chat), calls, abort };
}

test("delivers Cloak's text answer, sending the chat with the key and no browser headers", async () => {
  reply = answer({ role: "assistant", content: "Hi from Cloak." });
  const chat = Chat.from([
    { role: "system", content: "Be brief." },
    { role: "user", content: "Hello" },
    { role: "assistant", content: "Hi." },
    { role: "user", content: "Again" },
  ]);
  const { done, calls } = run({ model: "qwen/qwen3-8b" }, chat);
  await done;
  assert.deepEqual(calls, [["text", "Hi from Cloak."]]);
  assert.equal(seen.length, 1);
  const [request] = seen;
  assert.equal(request.url, "/v1/chat/completions");
  assert.equal(request.headers.authorization, `Bearer ${key}`);
  assert.equal(request.headers["content-type"], "application/json");
  assert.equal(request.headers.origin, undefined);
  assert.equal(request.headers["sec-fetch-site"], undefined);
  assert.equal(request.headers["x-cloak-route"], undefined);
  assert.deepEqual(JSON.parse(request.body), {
    model: "qwen/qwen3-8b",
    stream: true,
    messages: [
      { role: "system", content: "Be brief." },
      { role: "user", content: "Hello" },
      { role: "assistant", content: "Hi." },
      { role: "user", content: "Again" },
    ],
  });
});

test("reads an event split across network reads, skipping comment lines", async () => {
  const whole = Buffer.from(`: waiting\r\n\r\n${event({ content: "Grüße, €5" })}data: [DONE]\n\n`);
  const cut = whole.indexOf("€") + 1; // inside the euro sign's bytes, and inside the event
  reply = (res) => {
    res.writeHead(200, { "content-type": "text/event-stream", connection: "close" });
    res.write(whole.subarray(0, cut));
    setTimeout(() => res.end(whole.subarray(cut)), 50);
  };
  const { done, calls } = run();
  await done;
  assert.deepEqual(calls, [["text", "Grüße, €5"]]);
});

test("reports two tool calls to LM Studio in order, and sends tools and earlier tool rounds", async () => {
  reply = answer({
    role: "assistant",
    content: null,
    tool_calls: [
      { index: 0, id: "call_a", type: "function", function: { name: "weather", arguments: '{"city":"Oslo"}' } },
      { index: 1, id: "call_b", type: "function", function: { name: "time", arguments: '{"zone":"UTC"}' } },
    ],
  });
  const tools: LLMTool[] = [
    { type: "function", function: { name: "weather", description: "Weather now", parameters: { type: "object", properties: { city: { type: "string" } } } } },
    { type: "function", function: { name: "time", parameters: { type: "object", properties: { zone: { type: "string" } } } } },
  ];
  const messages: ChatMessageData[] = [
    { role: "user", content: [{ type: "text", text: "Weather in Bergen?" }] },
    { role: "assistant", content: [{ type: "toolCallRequest", toolCallRequest: { id: "call_0", type: "function", name: "weather", arguments: { city: "Bergen" } } }] },
    { role: "tool", content: [{ type: "toolCallResult", toolCallId: "call_0", content: "Rain" }] },
    { role: "user", content: [{ type: "text", text: "And Oslo, and the time?" }] },
  ];
  const { done, calls } = run({}, Chat.from({ messages }), tools);
  await done;
  assert.deepEqual(calls, [
    ["started", { toolCallId: "call_a" }],
    ["name", "weather"],
    ["arguments", '{"city":"Oslo"}'],
    ["ended", { type: "function", id: "call_a", name: "weather", arguments: { city: "Oslo" } }],
    ["started", { toolCallId: "call_b" }],
    ["name", "time"],
    ["arguments", '{"zone":"UTC"}'],
    ["ended", { type: "function", id: "call_b", name: "time", arguments: { zone: "UTC" } }],
  ]);
  const sent = JSON.parse(seen[1].body);
  assert.deepEqual(sent.tools, tools);
  assert.deepEqual(sent.messages, [
    { role: "user", content: "Weather in Bergen?" },
    { role: "assistant", content: "", tool_calls: [{ id: "call_0", type: "function", function: { name: "weather", arguments: '{"city":"Bergen"}' } }] },
    { role: "tool", tool_call_id: "call_0", content: "Rain" },
    { role: "user", content: "And Oslo, and the time?" },
  ]);
});

test("reports a tool call whose arguments do not read as failed", async () => {
  reply = answer({ tool_calls: [{ index: 0, id: "call_a", type: "function", function: { name: "weather", arguments: '{"city":' } }] });
  const { done, calls } = run({ model: "qwen/qwen3-8b" });
  await done;
  assert.deepEqual(calls.map(([name]) => name), ["started", "name", "arguments", "failed"]);
  assert.ok(calls[3][1] instanceof SyntaxError);
});

test("stopping the chat in LM Studio ends the request to Cloak", { timeout: 5000 }, async () => {
  let arrived!: () => void;
  let closed!: () => void;
  const arrival = new Promise<void>((resolve) => (arrived = resolve));
  const closing = new Promise<void>((resolve) => (closed = resolve));
  reply = (res) => {
    res.on("close", closed);
    arrived();
  };
  const { done, calls, abort } = run({ model: "qwen/qwen3-8b" });
  await arrival;
  abort.abort();
  await assert.rejects(done, { name: "AbortError" });
  await closing;
  assert.deepEqual(calls, []);
});

test("sends the route header only when a route is chosen, and names a model when none is set", async () => {
  reply = answer({ content: "ok" });
  const cases: { settings: Record<string, string>; path: string[]; header?: string; model: string }[] = [
    { settings: {}, path: ["/v1/models", "/v1/chat/completions"], header: undefined, model: "anthropic/claude-sonnet-4-6" },
    { settings: { route: "local" }, path: ["/v1/chat/completions"], header: "local", model: "cloak-local-only" },
    { settings: { route: "economy" }, path: ["/v1/chat/completions"], header: "economy", model: "cloak-auto-economy" },
    { settings: { route: "local", model: "qwen/qwen3-8b" }, path: ["/v1/chat/completions"], header: "local", model: "qwen/qwen3-8b" },
  ];
  for (const { settings, path, header, model } of cases) {
    seen = [];
    await run(settings).done;
    assert.deepEqual(seen.map((request) => request.url), path);
    const chat = seen.at(-1)!;
    assert.equal(chat.headers["x-cloak-route"], header);
    assert.equal(JSON.parse(chat.body).model, model);
  }
});

test("refuses an address off this computer before sending anything", async () => {
  for (const off of ["http://192.168.1.20:8742/v1", "http://127.0.0.1.example.com/v1", "https://api.example.com/v1", "not an address"]) {
    await assert.rejects(run({ address: off }).done, { message: problems.address });
  }
  assert.equal(seen.length, 0);
});

test("gives each problem its own plain message and never shows the key", async () => {
  const unused = createServer();
  await new Promise<void>((resolve) => unused.listen(0, "127.0.0.1", resolve));
  const port = (unused.address() as AddressInfo).port;
  await new Promise((resolve) => unused.close(resolve));
  const funds = "The wallet has no funds for this request. Add USDC.e on Tempo in Chat, under Wallet.";
  const cases: { settings?: Record<string, string>; respond?: (res: ServerResponse) => void; list?: string[]; message: string }[] = [
    { settings: { key: "" }, message: problems.key },
    { settings: { key: `${key}\nmore` }, message: problems.key },
    { settings: { address: `http://127.0.0.1:${port}/v1` }, message: problems.notRunning },
    { settings: { address: `http://localhost:${port}/v1` }, message: problems.notRunning },
    { respond: refuse(401, "invalid_api_key", "Use the pass Cloak showed when this app was added."), message: problems.keyRefused },
    { respond: refuse(503, "connected_apps_paused", "Connected apps are paused in Cloak."), message: problems.appsPaused },
    { respond: refuse(503, "app_paused", "This app is paused in Cloak."), message: problems.appPaused },
    { respond: refuse(503, "local_unavailable", "No local model is ready on this Mac."), message: problems.noLocalModel },
    { list: [], message: problems.noModels },
    { respond: refuse(402, "insufficient_funds", funds), message: `Cloak: ${funds}` },
  ];
  const messages = new Set<string>();
  for (const { settings = {}, respond = answer({ content: "unused" }), list, message } of cases) {
    reply = respond;
    models = list ?? ["qwen/qwen3-8b"];
    const error = await run(settings).done.then(() => assert.fail("expected a problem"), (error: Error) => error);
    assert.equal(error.message, message);
    assert.ok(!error.message.includes(key.slice(6)));
    messages.add(error.message);
  }
  assert.equal(messages.size, cases.length - 2); // the two key cases share one message, as do the two "not running" cases
});
