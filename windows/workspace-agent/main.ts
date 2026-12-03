// The Rust Nanocode agent runs inside WebAssembly. Its only model transport is this parent pipe.
import { instantiate } from "./upstream/AgentRuntime.ts";
import engineBytes from "./upstream/nanocode.wasm" with { type: "bytes" };
import initSql from "./upstream/sql.cjs";
import sqlBytes from "./upstream/sql.wasm" with { type: "bytes" };

const encoder = new TextEncoder();
const reader = Deno.stdin.readable.pipeThrough(new TextDecoderStream()).getReader();
let pending = "";
async function receive() {
  for (;;) {
    const end = pending.indexOf("\n");
    if (end !== -1) {
      const frame = pending.slice(0, end);
      pending = pending.slice(end + 1);
      return JSON.parse(frame);
    }
    const next = await reader.read();
    if (next.done) throw new Error("The workspace parent disconnected.");
    pending += next.value;
    if (pending.length > 128 * 1024) throw new Error("The workspace message is too large.");
  }
}
async function send(value: unknown) {
  const bytes = encoder.encode(JSON.stringify(value) + "\n");
  let offset = 0;
  while (offset < bytes.length) offset += await Deno.stdout.write(bytes.subarray(offset));
}
async function run() {
  // sql.js has an in-memory WebAssembly filesystem. The engine never opens a host database.
  const sql = await initSql({ wasmBinary: sqlBytes });
  const db = new sql.Database();
  const storage = {
    sole_writer: true,
    transaction(_kind: string, _operation: string, statements: [string, ...unknown[]][]) {
      db.run("BEGIN");
      try {
        const result = statements.map(([query, ...values]) => {
          const statement = db.prepare(query);
          try {
            statement.bind(values.map(v => v instanceof ArrayBuffer ? new Uint8Array(v) : v));
            const rows = [];
            while (statement.step()) rows.push(statement.get().map((v: unknown) =>
              v instanceof Uint8Array ? v.slice().buffer : v));
            return rows;
          } finally { statement.free(); }
        });
        db.run("COMMIT");
        return result;
      } catch (error) {
        db.run("ROLLBACK");
        throw error;
      }
    },
  };
  const input = await receive();
  await send({ op: "passages" });
  const { passages } = await receive();
  if (!Array.isArray(passages) || passages.length !== input.count) throw new Error("Sources changed.");
  const prompt = JSON.stringify({ question: input.question, passages });
  const scope = crypto.randomUUID(), requestID = crypto.randomUUID();
  let calls = 0;
  const runtime = await instantiate(await WebAssembly.compile(engineBytes), storage, {});
  try {
    await runtime.open({
      scope, session_id: scope, provider: "claude", model: input.model, subscription: false,
      endpoint: "https://cloak.invalid/v1/messages", thinking: "none", max_tokens: 160,
      instructions: "Select source passages that answer the question. Return a JSON array of their 1-based numbers.",
      tools: [], workspace_tools: "none", subagents: false, hands: false, web_search: false,
      remote: false, code_mode: false, claude_orchestration: "direct", headless: true,
      codesign: false, skip_finish_check: true, stream_tool_input: false,
    }, {
      fetch: async () => { throw new Error("External access is unavailable."); },
      async dispatch(request) {
        if (++calls !== 1 || request.method !== "POST" || request.provider !== "claude" ||
            request.endpoint !== "https://cloak.invalid/v1/messages") throw new Error("Unsupported model operation.");
        const body = JSON.parse(await new Response(request.body).text());
        const blocks = body.messages.flatMap((m: {role: string; content: unknown}) =>
          m.role === "user" ? Array.isArray(m.content) ? m.content.map(c => c.text) : [m.content] : []);
        if (!blocks.some((s: unknown) => typeof s === "string" && s.includes(prompt)))
          throw new Error("The model request was outside the selected sources.");
        await send({ op: "model" });
        const { text, inputTokens, outputTokens } = await receive();
        const message = { id: requestID, type: "message", role: "assistant", model: input.model,
          content: [], stop_reason: null, stop_sequence: null, usage: {input_tokens: inputTokens, output_tokens: 0} };
        const events = [
          {type: "message_start", message},
          {type: "content_block_start", index: 0, content_block: {type: "text", text: ""}},
          {type: "content_block_delta", index: 0, delta: {type: "text_delta", text}},
          {type: "content_block_stop", index: 0},
          {type: "message_delta", delta: {stop_reason: "end_turn", stop_sequence: null}, usage: {output_tokens: outputTokens}},
          {type: "message_stop"},
        ];
        return new Response(events.map(e => `event: ${e.type}\ndata: ${JSON.stringify(e)}\n\n`).join(""),
          {headers: {"content-type": "text/event-stream"}});
      },
    });
    const submitted = await runtime.submit(scope, {request_id: requestID, prompt, metadata: {}});
    if (submitted.submitted !== "accepted") throw new Error("Nanocode declined the local turn.");
    const driven = await runtime.drive(requestID);
    const report = driven.finished?.report;
    if (driven.retry || driven.waiting || report?.status !== "completed" || calls !== 1)
      throw new Error("Nanocode did not complete the selected local turn.");
    const ids = JSON.parse(report.ok.message);
    if (!Array.isArray(ids) || ids.length > input.count || new Set(ids).size !== ids.length ||
        ids.some(id => !Number.isInteger(id) || id < 1 || id > input.count))
      throw new Error("Invalid source numbers.");
    await send({op: "selected", ids});
  } finally {
    await runtime.dispose();
    db.close();
  }
}
try { await run(); } catch {
  await send({op: "failed"});
  Deno.exit(1);
}
