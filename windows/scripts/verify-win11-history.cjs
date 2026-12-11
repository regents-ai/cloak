const assert = require("node:assert/strict");
const { execFile } = require("node:child_process");
const { createHash, randomUUID } = require("node:crypto");
const fs = require("node:fs/promises");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");
const { setTimeout: pause } = require("node:timers/promises");
const runProcess = require("node:util").promisify(execFile);

const listen = () => new Promise((resolve, reject) => {
  const server = net.createServer();
  server.once("error", reject);
  server.listen(0, "127.0.0.1", () => resolve(server));
});
const close = server => new Promise(resolve => server.close(resolve));
// A port on this PC that nothing listens on.
const freePort = async () => {
  const server = await listen();
  const { port } = server.address();
  await close(server);
  return port;
};

// Drives Chat in the installed app. It starts and ends with the local model serving.
async function verifyHistory({ getPage, restart, proofDir, ensureLocalModel }) {
  const directory = path.join(process.env.LOCALAPPDATA, "Regents", "Cloak");
  const filename = "chat-history.sqlite3";
  const proof = { checks: [] };
  const button = name => getPage().getByRole("button", { name, exact: true });
  // Chat's provider menu: the button showing the current provider opens it; each row's name starts with the provider.
  const chooseProvider = async title => {
    const menu = getPage().getByRole("dialog", { name: "Choose chat provider", exact: true });
    await getPage().getByRole("group", { name: "Chat execution route", exact: true }).getByRole("button").first().click();
    await menu.getByRole("button", { name: new RegExp("^" + title) }).click();
    await menu.waitFor({ state: "detached" });
  };
  // The Settings page can show its own "Settings" link, so the rail button is found by its place.
  const openSettings = () => getPage().locator("aside[aria-label='Primary navigation']").getByRole("button", { name: "Settings", exact: true }).click();
  const user = () => getPage().getByRole("article", { name: "Your message" });
  const replies = () => getPage().getByRole("article", { name: "Assistant reply" });
  const failed = () => getPage().getByRole("article", { name: "Failed request" });
  const chatList = () => getPage().getByRole("navigation", { name: "Chats" });
  const chatRow = title => chatList().getByRole("listitem").filter({ hasText: title });
  const confirmation = () => getPage().getByRole("dialog");
  const newChat = () => chatList().getByRole("button", { name: /^New Chat/ });
  const composer = () => getPage().getByRole("textbox", { name: "Message prompt" });
  const sentRecord = () => getPage().getByRole("button", { name: "What Cloak sent", exact: true });
  const makePrompt = () => "Reference " + randomUUID() + ". Name one color in a single word.";

  async function checkSwitch(checked) {
    await openSettings();
    await getPage().getByRole("switch", { name: "Save chat history", checked })
      .and(getPage().locator(":enabled")).waitFor();
  }

  async function toggle(checked) {
    await checkSwitch(!checked);
    await getPage().getByRole("switch", { name: "Save chat history" }).click();
    await checkSwitch(checked);
  }

  async function newLocalChat() {
    await button("Chat").click();
    await newChat().click();
    await chooseProvider("Local AI");
    assert.equal(await getPage().getByRole("article").count(), 0, "New Chat did not open an empty chat.");
  }

  // The turn is over: Send is back in place of Stop, or of Sending… where a turn cannot be stopped.
  async function idle() {
    await button("Stop").waitFor({ state: "hidden" });
    await button("Sending…").waitFor({ state: "hidden" });
  }

  async function answered(reply) {
    await reply.getByText(/Built-in model \(/).waitFor({ timeout: 180000 });
    await idle();
    const answer = await reply.locator(".answer-text").first().innerText();
    assert.ok(answer.trim(), "The bundled model returned an empty answer.");
    return answer;
  }

  // Sends in the open chat and returns the model's answer.
  async function send(prompt) {
    const reply = replies().nth(await replies().count());
    await composer().fill(prompt);
    await button("Send").click();
    return answered(reply);
  }

  // Waits until this many replies have started playing and the last one has finished.
  async function played(count) {
    await getPage().waitForFunction(expected => window.__voicesPlayed === expected, count, { timeout: 60000 });
    await button("Stop reading").waitFor({ state: "hidden", timeout: 60000 });
    await button("Read aloud").first().waitFor();
  }

  function stored() {
    const db = new DatabaseSync(path.join(directory, filename), { readOnly: true });
    try {
      // The app may be in the middle of a write; wait for it instead of failing.
      db.exec("PRAGMA busy_timeout = 10000");
      return {
        saving: db.prepare("SELECT COUNT(*) AS rows FROM chat_saving").get().rows === 1,
        chats: db.prepare("SELECT id FROM chats ORDER BY created, rowid").all().map(row => row.id),
        blobs: db.prepare("SELECT sealed FROM chat_messages ORDER BY rowid").all()
          .map(row => Buffer.from(row.sealed))
      };
    } finally { db.close(); }
  }

  try {
    await checkSwitch(false);
    const ephemeral = makePrompt();
    await newLocalChat();
    await send(ephemeral);
    assert.deepEqual(stored(), { saving: false, chats: [], blobs: [] });
    assert.equal(await sentRecord().count(), 0, "A local turn offered a record of something sent.");
    await chatRow(ephemeral).getByText("Not saved", { exact: true }).waitFor();
    proof.checks.push("Saving starts off. A local turn is marked Not saved and writes nothing to this PC.");

    proof.voice = await getPage().evaluate(async text => {
      const wav = await window.__TAURI_INTERNALS__.invoke("synthesize_speech", { text });
      const bytes = new Uint8Array(wav.slice(0));
      const tag = from => String.fromCharCode(...bytes.subarray(from, from + 4));
      const context = new AudioContext();
      try {
        const audio = await context.decodeAudioData(wav);
        let peak = 0;
        for (const sample of audio.getChannelData(0)) peak = Math.max(peak, Math.abs(sample));
        return { bytes: bytes.length, container: tag(0) + tag(8), seconds: audio.duration, peak };
      } finally { await context.close(); }
    }, "Regents Cloak reads this reply aloud on this PC.");
    assert.equal(proof.voice.container, "RIFFWAVE", "Windows' voice did not return a WAV file.");
    assert.ok(proof.voice.seconds > 1, "Windows' voice returned under a second of audio.");
    assert.ok(proof.voice.peak > 0.05, "Windows' voice returned silence.");

    await getPage().evaluate(() => {
      window.__voicesPlayed = 0;
      const start = AudioBufferSourceNode.prototype.start;
      AudioBufferSourceNode.prototype.start = function (...args) {
        window.__voicesPlayed += 1;
        return start.apply(this, args);
      };
    });
    await button("Read aloud").click();
    await played(1);
    const autoRead = checked => getPage().getByRole("switch", { name: "Read replies aloud automatically", checked });
    await openSettings();
    await autoRead(false).click();
    await autoRead(true).waitFor();
    await newLocalChat();
    await send(makePrompt());
    await played(2);
    await openSettings();
    await autoRead(true).click();
    await autoRead(false).waitFor();
    proof.checks.push("Windows' own voice returned audible speech as a WAV file. Read aloud played a reply and finished, and with automatic reading on a new reply was played without a press.");

    // A long answer shows while it is written, and Stop ends it without leaving an answer.
    await newLocalChat();
    await composer().fill("Write a long story about a lighthouse keeper. Use at least five hundred words.");
    await button("Send").click();
    const writing = getPage().locator('article[aria-busy="true"] .answer-text');
    await writing.waitFor({ timeout: 180000 });
    const written = () => getPage().evaluate(() =>
      document.querySelector('article[aria-busy="true"] .answer-text')?.innerText.length ?? -1);
    const early = await written();
    assert.ok(early > 0, "The reply finished before any of it could be seen being written.");
    let later = early;
    for (let attempt = 0; attempt < 240 && later === early; attempt++) {
      await pause(250);
      later = await written();
    }
    assert.ok(later > early, "The reply did not grow while it was being written.");
    await button("Stop").click();
    const stoppedTurn = getPage().getByRole("article", { name: "Stopped request" });
    await stoppedTurn.getByText("Stopped", { exact: true }).waitFor({ timeout: 30000 });
    await idle();
    assert.equal(await replies().count(), 0, "A stopped reply stayed on screen as an answer.");
    assert.deepEqual(stored(), { saving: false, chats: [], blobs: [] });
    proof.streamed = { early, later };
    proof.checks.push("A long local reply was on screen and growing while it was written. Stop ended it: the turn shows Stopped, no answer stays, and nothing was written to this PC.");

    await toggle(true);
    const first = makePrompt();
    await newLocalChat();
    const answer = await send(first);
    const followUp = makePrompt();
    await send(followUp);
    const second = makePrompt();
    await newLocalChat();
    await send(second);
    const saved = stored();
    assert.equal(saved.saving, true);
    assert.equal(saved.chats.length, 2, "Only chats started after opting in should be stored.");
    assert.equal(saved.blobs.length, 6, "Three saved turns should store six messages.");
    const dpapiHeader = Buffer.from("01000000d08c9ddf0115d1118c7a00c04fc297eb", "hex");
    assert.ok(saved.blobs.every(blob => blob.subarray(0, dpapiHeader.length).equals(dpapiHeader)),
      "Expected every message to have Windows DPAPI's protected-data header.");
    const checkedFiles = (await fs.readdir(directory)).filter(name =>
      name === filename || name.startsWith(filename + "-"));
    const plaintext = [ephemeral, first, followUp, second, '"text":' + JSON.stringify(answer)];
    if (answer.length >= 8) plaintext.push(answer);
    for (const name of checkedFiles) {
      const bytes = await fs.readFile(path.join(directory, name));
      for (const encoding of ["utf8", "utf16le"]) {
        for (const text of plaintext) {
          assert.ok(!bytes.includes(Buffer.from(text, encoding)), "Readable chat in " + name);
        }
      }
    }
    proof.historyFilesExamined = checkedFiles;
    proof.dpapiProtectedMessages = saved.blobs.length;
    proof.checks.push("Two chats and three turns are saved, each message protected by Windows. No readable prompt or reply appears in the chat database or its side files.");

    await restart();
    await checkSwitch(true);
    await button("Chat").click();
    await chatRow(first).waitFor();
    await chatRow(second).waitFor();
    assert.equal(await chatRow(ephemeral).count(), 0, "The unsaved chat came back after a restart.");
    assert.equal(await getPage().getByRole("article").count(), 0, "The app should open on an empty chat.");
    await chatList().getByRole("button", { name: first, exact: true }).click();
    await user().getByText(followUp, { exact: true }).waitFor();
    assert.equal(await user().count(), 2);
    assert.equal(await replies().count(), 2);
    // On a slow PC the reply's frame is drawn before its words.
    const restored = replies().first().locator(".answer-text").first();
    for (let attempt = 0; attempt < 40 && await restored.innerText() !== answer; attempt++) await pause(250);
    assert.equal(await restored.innerText(), answer);
    proof.restoredReplySha256 = createHash("sha256").update(answer).digest("hex");
    await getPage().screenshot({ path: path.join(proofDir, "history-restored.png") });
    proof.checks.push("Both saved chats return after restarting, with both turns and the exact first reply. The unsaved chat stays gone.");

    const deleteRow = chatRow(first).getByRole("button", { name: "Delete chat", exact: true });
    await deleteRow.click();
    await confirmation().getByRole("button", { name: "Cancel", exact: true }).click();
    await confirmation().waitFor({ state: "hidden" });
    assert.equal(stored().blobs.length, 6);
    await deleteRow.click();
    await confirmation().getByRole("button", { name: "Delete", exact: true }).click();
    await chatRow(first).waitFor({ state: "hidden" });
    await chatRow(second).waitFor();
    // The row goes at once; the disk follows.
    for (let attempt = 0; attempt < 40 && stored().chats.length !== 1; attempt++) await pause(250);
    const afterDelete = stored();
    assert.deepEqual(afterDelete.chats, [saved.chats[1]]);
    assert.equal(afterDelete.blobs.length, 2);
    // A model turn that began in the deleted chat can still finish after deletion.
    await getPage().evaluate(({ chat, id }) => window.__TAURI_INTERNALS__.invoke("save_chat_message", {
      chat, message: { id, role: "assistant", text: "Late test response", route: "local", model: "fixture" }
    }), { chat: saved.chats[0], id: randomUUID() });
    assert.deepEqual(stored().chats, [saved.chats[1]]);
    assert.equal(stored().blobs.length, 2);
    proof.checks.push("Cancel keeps the chat. Confirming deletes that chat only, and a late write for the deleted chat is rejected.");

    // The local model ends with the app, so the restart above left it stopped. Sending starts it,
    // so the turn that fails goes to a chosen server on this PC that nothing listens on.
    const modelRunning = () => getPage().evaluate(
      () => window.__TAURI_INTERNALS__.invoke("get_managed_llama_status").then(status => status.running));
    const chooseServer = address => getPage().evaluate(
      baseUrl => window.__TAURI_INTERNALS__.invoke("set_local_server", { baseUrl, model: null }), address);
    // Local Models offers the built-in model again only while a server is chosen.
    const useBuiltIn = button("Use Built-in");
    assert.equal(await modelRunning(), false, "The local model was still running after the restart.");
    await chooseServer("http://127.0.0.1:" + await freePort());
    await button("Local").click();
    await getPage().getByRole("radio", { name: "Models", exact: true }).click();
    await useBuiltIn.waitFor();
    const retried = makePrompt();
    await newLocalChat();
    await composer().fill(retried);
    await button("Send").click();
    await failed().getByText("Not answered", { exact: true }).waitFor({ timeout: 60000 });
    await idle();
    assert.equal(await replies().count(), 0);
    assert.equal(stored().blobs.length, 3, "A failed turn should save its question and no reply.");
    await chooseServer(null);
    await button("Local").click();
    await getPage().getByRole("radio", { name: "Models", exact: true }).click();
    await useBuiltIn.waitFor({ state: "hidden" });
    assert.equal(await modelRunning(), false, "The local model started before anything was asked.");
    await button("Chat").click();
    await failed().getByRole("button", { name: "Ask Again", exact: true }).click();
    await answered(replies().first());
    assert.equal(await modelRunning(), true, "Asking again did not start the local model.");
    assert.equal(await failed().count(), 0, "The failure notice stayed after the answer arrived.");
    assert.equal(await user().count(), 1, "Asking again repeated the question.");
    assert.equal(stored().blobs.length, 4);
    await getPage().screenshot({ path: path.join(proofDir, "history-retried.png") });
    proof.checks.push("With a chosen local server that does not answer, a turn shows as not answered. With the built-in model chosen again and still stopped, asking again started it and answered in place, with the question shown once.");

    // A chat keeps the provider it started with, so the cloud turn needs an empty chat.
    await openSettings();
    const profiles = getPage().getByRole("radiogroup", { name: "Allowed connections" });
    const previousProfile = await profiles.getByRole("radio", { checked: true }).innerText();
    await profiles.getByRole("radio", { name: "Cloud allowed", exact: true }).click();
    await profiles.getByRole("radio", { name: "Cloud allowed", checked: true }).waitFor();
    await button("Chat").click();
    await newChat().click();
    await chooseProvider("NEAR TEE");
    const blocked = "Cloak QA placeholder: -----BEGIN TEST PRIVATE KEY-----";
    await composer().fill(blocked);
    await button("Test Block").click();
    await replies().last().getByText("Blocked before send", { exact: true }).waitFor();
    await idle();
    assert.equal(await sentRecord().count(), 0, "A blocked turn offered a record of something sent.");
    assert.equal(stored().chats.length, 2, "A refused turn created a saved chat.");
    assert.equal(stored().blobs.length, 4, "A refused turn was saved to chat history.");
    await openSettings();
    await profiles.getByRole("radio", { name: previousProfile, exact: true }).click();
    await profiles.getByRole("radio", { name: previousProfile, checked: true }).waitFor();
    proof.checks.push("With saving on, the firewall blocked a synthetic private-key header before dispatch and saved neither message.");

    // One connected app is paused on its own, asked through the real gateway, and resumed.
    const invoke = (command, args) => getPage().evaluate(
      ([name, input]) => window.__TAURI_INTERNALS__.invoke(name, input), [command, args]);
    const gateway = await invoke("get_app_state");
    assert.equal(gateway.door.state, "open", "The gateway for connected apps is not running.");
    assert.equal(gateway.doorPaused, false, "Connected apps are paused as a whole.");
    const connected = await invoke("create_connected_app", { name: "Cloak QA app" });
    const askGatewayWith = async request => {
      const answer = await fetch("http://127.0.0.1:" + gateway.doorPort + "/v1/chat/completions", {
        method: "POST",
        headers: { "content-type": "application/json", authorization: "Bearer " + connected.oneTimeApiKey },
        body: JSON.stringify(request),
      });
      return { status: answer.status, type: answer.headers.get("content-type") ?? "", body: await answer.text() };
    };
    const gatewayMessages = () => [{ role: "user", content: makePrompt() }];
    const askGateway = () => askGatewayWith({ model: "cloak-local", messages: gatewayMessages() });
    const rules = {
      localOnly: null, route: null, modelOverride: "", allowedAlternatives: [],
      dailyLimitMicroUsd: null, monthlyLimitMicroUsd: 2500000, perRequestLimitMicroUsd: 100000, paused: true,
    };
    await invoke("set_app_rules", { appId: connected.app.id, rules });
    const refused = await askGateway();
    assert.equal(refused.status, 503, "A paused app was not refused: " + refused.body);
    assert.ok(refused.body.includes("app_paused"), "A paused app got another answer: " + refused.body);
    await invoke("set_app_paused", { appId: connected.app.id, paused: false });
    const allowed = await askGateway();
    assert.equal(allowed.status, 200, "A resumed app was not answered: " + allowed.body);
    assert.ok(JSON.parse(allowed.body).choices[0].message.content.trim(), "A resumed app got an empty answer.");

    // The gateway refuses a request that names no model, and streams to a streaming app: pieces, an end piece, then the end mark.
    const unnamed = await askGatewayWith({ messages: gatewayMessages() });
    assert.equal(unnamed.status, 400, "A request without a model was not refused: " + unnamed.body);
    assert.ok(unnamed.body.includes("model is required."), "A request without a model got another answer: " + unnamed.body);
    const streamed = await askGatewayWith({ model: "cloak-local", messages: gatewayMessages(), stream: true });
    assert.equal(streamed.status, 200, "A streaming app was not answered: " + streamed.body);
    assert.ok(streamed.type.startsWith("text/event-stream"), "A streaming app was answered as " + streamed.type);
    const events = streamed.body.split("\n\n").filter(Boolean);
    assert.ok(events.length >= 3, "A streaming app did not get pieces, an end piece and an end: " + streamed.body);
    assert.equal(events.at(-1), "data: [DONE]", "A streamed answer did not end: " + streamed.body);
    const pieces = events.slice(0, -1).map((event) => JSON.parse(event.slice("data: ".length)));
    assert.ok(pieces.every((piece) => piece.object === "chat.completion.chunk"), "A streamed answer held something other than pieces: " + streamed.body);
    assert.ok(pieces.at(-1).choices[0].finish_reason, "A streamed answer had no end piece: " + streamed.body);
    assert.ok(pieces.slice(0, -1).map((piece) => piece.choices[0].delta.content ?? "").join("").trim(), "A streamed answer was empty.");
    proof.checks.push("The gateway refused a request without a model, and streamed an answer to a streaming app in pieces with an end.");

    // The gateway refuses a message carrying a link to an image, and one over the length limit, before any model is asked.
    const linked = await askGatewayWith({ model: "cloak-local", messages: [{ role: "user", content: [
      { type: "text", text: "Describe this." },
      { type: "image_url", image_url: { url: "https://example.com/picture.png" } },
    ] }] });
    assert.equal(linked.status, 400, "A message carrying an image link was not refused: " + linked.body);
    assert.ok(linked.body.includes("Cloak sends no links."), "A message carrying an image link got another answer: " + linked.body);
    const overlong = await askGatewayWith({ model: "cloak-local", messages: [{ role: "user", content: "a".repeat(10001) }] });
    assert.equal(overlong.status, 413, "A message of 10,001 characters was not refused: " + overlong.body);
    assert.ok(overlong.body.includes("input_too_long"), "A message of 10,001 characters got another answer: " + overlong.body);
    proof.checks.push("The gateway refused a message carrying an image link and a message of 10,001 characters.");

    // Attached files are read on this PC, answered by the local model, and refused on a cloud provider before sending.
    const attachDir = await fs.mkdtemp(path.join(os.tmpdir(), "cloak-qa-attach-"));
    const files = {
      long: path.join(attachDir, "notes.txt"),
      wide: path.join(attachDir, "wide.txt"),
      broken: path.join(attachDir, "broken.pdf"),
      binary: path.join(attachDir, "data.bin"),
    };
    const longText = "Résumé — 日本語\n" + "The lighthouse log. ".repeat(700);
    await fs.writeFile(files.long, "\uFEFF" + longText + "  \n");
    await fs.writeFile(files.wide, Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from("Grüße aus Köln", "utf16le")]));
    await fs.writeFile(files.broken, "%PDF-1.7\n");
    await fs.writeFile(files.binary, Buffer.from([0x4d, 0x5a, 0, 0, 1, 2, 3]));
    const attach = file => invoke("read_chat_attachment", { path: file });
    const attachOutcome = file => attach(file).then(() => "read", error => String(error));
    const plainText = { kind: "text", detail: null, imageDataBase64: null, imageMimeType: null };
    assert.deepEqual(await attach(files.long), { name: "notes.txt", text: longText.slice(0, 12000), truncated: true, ...plainText },
      "A long text file was not read as its first 12,000 characters.");
    const wide = await attach(files.wide);
    assert.deepEqual(wide, { name: "wide.txt", text: "Grüße aus Köln", truncated: false, ...plainText },
      "A UTF-16 text file was not read.");
    assert.notEqual(await attachOutcome(files.broken), "read", "An unreadable PDF was read as text.");
    assert.notEqual(await attachOutcome(files.binary), "read", "A binary file was read as text.");
    // The words in a photo and in a scanned PDF page are read by Windows' own text reader, where this PC has one.
    Object.assign(files, {
      photo: path.join(attachDir, "sign.png"),
      jpeg: path.join(attachDir, "sign.jpg"),
      blank: path.join(attachDir, "blank.png"),
      scanned: path.join(attachDir, "scanned.pdf"),
    });
    const draw = [
      "$ErrorActionPreference = 'Stop'",
      "Add-Type -AssemblyName System.Drawing",
      "function Save-Picture($words, $file, $format) {",
      "  $picture = New-Object System.Drawing.Bitmap 1200, 400",
      "  $canvas = [System.Drawing.Graphics]::FromImage($picture)",
      "  $canvas.Clear([System.Drawing.Color]::White)",
      "  if ($words) { $canvas.DrawString($words, (New-Object System.Drawing.Font 'Arial', 96), [System.Drawing.Brushes]::Black, 40, 110) }",
      "  $canvas.Dispose(); $picture.Save($file, $format); $picture.Dispose()",
      "}",
      "Save-Picture 'CLOAK 4271' $env:CLOAK_QA_PHOTO ([System.Drawing.Imaging.ImageFormat]::Png)",
      "Save-Picture 'CLOAK 4271' $env:CLOAK_QA_JPEG ([System.Drawing.Imaging.ImageFormat]::Jpeg)",
      "Save-Picture '' $env:CLOAK_QA_BLANK ([System.Drawing.Imaging.ImageFormat]::Png)",
      "$null = [Windows.Media.Ocr.OcrEngine, Windows.Media.Ocr, ContentType = WindowsRuntime]",
      "if ([Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()) { 'reader' } else { 'none' }",
    ].join("\n");
    const drawn = await runProcess("powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", draw], {
      env: { ...process.env, CLOAK_QA_PHOTO: files.photo, CLOAK_QA_JPEG: files.jpeg, CLOAK_QA_BLANK: files.blank },
    });
    const hasReader = drawn.stdout.trim() === "reader";
    assert.ok(hasReader || drawn.stdout.trim() === "none", "Windows did not say whether it has a text reader: " + drawn.stdout);
    // One page that is only a picture of the words, as a scanner makes one.
    const jpeg = await fs.readFile(files.jpeg);
    const parts = [
      Buffer.from("<< /Type /Catalog /Pages 2 0 R >>"),
      Buffer.from("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
      Buffer.from("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 204] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"),
      Buffer.concat([
        Buffer.from("<< /Type /XObject /Subtype /Image /Width 1200 /Height 400 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length " + jpeg.length + " >>\nstream\n"),
        jpeg,
        Buffer.from("\nendstream"),
      ]),
      Buffer.from("<< /Length 30 >>\nstream\nq 612 0 0 204 0 0 cm /Im0 Do Q\nendstream"),
    ];
    const pdf = [Buffer.from("%PDF-1.4\n")];
    const offsets = [];
    let size = pdf[0].length;
    parts.forEach((part, index) => {
      offsets.push(size);
      const whole = Buffer.concat([Buffer.from((index + 1) + " 0 obj\n"), part, Buffer.from("\nendobj\n")]);
      pdf.push(whole);
      size += whole.length;
    });
    pdf.push(Buffer.from("xref\n0 6\n0000000000 65535 f \n" + offsets.map(offset => String(offset).padStart(10, "0") + " 00000 n \n").join("")
      + "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n" + size + "\n%%EOF\n"));
    await fs.writeFile(files.scanned, Buffer.concat(pdf));
    const blank = await attach(files.blank);
    assert.deepEqual([blank.kind, blank.detail, blank.text], ["image", "1200×400 · Photo", ""], "A photo with no words in it was not attached as a photo alone.");
    const photo = await attach(files.photo);
    const scannedOutcome = await attach(files.scanned).catch(error => String(error));
    if (hasReader) {
      assert.equal(photo.detail, "1200×400 · Text", "The words in a photo were not read: " + JSON.stringify({ ...photo, imageDataBase64: null }));
      assert.ok(photo.text.startsWith("Image: sign.png (1200×400)\nExtracted content (on-device document OCR):\n") && photo.text.includes("4271"),
        "The words read in a photo were not kept with it: " + photo.text);
      assert.ok(photo.imageDataBase64, "A photo with words in it lost its picture.");
      assert.equal(scannedOutcome.kind, "pdf", "A scanned PDF page was not read: " + JSON.stringify(scannedOutcome));
      assert.equal(scannedOutcome.detail, "1 page", "A scanned PDF did not report its one page.");
      assert.ok(scannedOutcome.text.startsWith("--- Page 1 of 1 ---\n") && scannedOutcome.text.includes("4271"),
        "The words on a scanned PDF page were not read: " + scannedOutcome.text);
      proof.checks.push("Windows' own text reader read the words in a photo (kept beside its picture) and on a scanned PDF page, and a photo with no words stayed a photo.");
    } else {
      assert.deepEqual([photo.detail, photo.text], ["1200×400 · Photo", ""], "A photo was given text on a PC with no text reader.");
      assert.match(String(scannedOutcome), /Windows can't read text in pictures in your languages/,
        "A scanned PDF on a PC with no text reader was not refused with the reason: " + JSON.stringify(scannedOutcome));
      proof.checks.push("This PC has no Windows text reader for its languages: a photo stayed a photo and a scanned PDF was refused with that reason. Reading words in pictures is not proven on this PC.");
    }

    // A recording is transcribed on this PC by Windows' own media decoder and Windows Speech, or refused with the reason.
    const spoken = await getPage().evaluate(
      async text => Array.from(new Uint8Array(await window.__TAURI_INTERNALS__.invoke("synthesize_speech", { text }))),
      "The lighthouse keeper counts seven ships tonight.");
    files.spoken = path.join(attachDir, "spoken.wav");
    await fs.writeFile(files.spoken, Buffer.from(spoken));
    const listening = [
      "$ErrorActionPreference = 'Stop'",
      "Add-Type -AssemblyName System.Speech",
      "$english = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() | Where-Object { $_.Culture.TwoLetterISOLanguageName -eq 'en' }",
      "$decoder = Test-Path (Join-Path $env:windir 'System32\\mfplat.dll')",
      "if (-not $english) { 'none' } elseif (-not $decoder) { 'undecoded' } else { 'speech' }",
    ].join("; ");
    const canHear = (await runProcess("powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", listening])).stdout.trim();
    const heard = await attach(files.spoken).catch(error => String(error));
    if (canHear === "speech") {
      assert.equal(heard.kind, "audio", "A recording was not transcribed: " + JSON.stringify(heard));
      assert.match(heard.detail, /^\d+s · Transcript$/, "A transcribed recording did not show its length: " + heard.detail);
      assert.ok(heard.text.startsWith("Audio transcript: spoken.wav (") && heard.text.includes("Windows Speech"),
        "A transcript did not open with what it is: " + heard.text);
      assert.match(heard.text, /\n\n\[00:0\d\] \S/, "A transcript's lines did not carry their times: " + heard.text);
      proof.transcript = heard.text;
      proof.checks.push("Windows' own media decoder and Windows Speech transcribed a recording on this PC, each line with its time.");
    } else {
      const why = canHear === "none" ? /Windows has no English speech recognition on this PC/ : /Windows couldn't (read its sound|tell how long it is)/;
      assert.match(String(heard), why, "A recording this PC cannot transcribe was not refused with the reason: " + JSON.stringify(heard));
      proof.checks.push(canHear === "none"
        ? "This PC has no English speech reader: a recording was refused with that reason. Transcribing recordings is not proven on this PC."
        : "This PC has no Windows media decoder: a recording was refused with that reason. Transcribing recordings is not proven on this PC.");
    }
    for (const file of Object.values(files)) await fs.unlink(file);
    await fs.rmdir(attachDir);

    const chatTurn = (route, attachments, history) => ({
      turnId: randomUUID(), chatId: randomUUID(), route, model: route === "local" ? gateway.defaultModel : "",
      prompt: "Reply with the single word OK.", wording: { kind: "asWritten" }, history, attachments,
      allowScrubAndSend: false, useRag: false,
    });
    const sendChat = request => getPage().evaluate(async request => {
      const internals = window.__TAURI_INTERNALS__;
      const onReply = "__CHANNEL__:" + internals.transformCallback(() => {});
      try { return await internals.invoke("send_chat_turn", { request, onReply }); }
      catch (error) { return { refused: String(error) }; }
    }, request);
    const askChat = (route, attachments, history) => sendChat(chatTurn(route, attachments, history));
    const answeredLocally = await askChat("local", [wide], []);
    assert.ok(!answeredLocally.refused && !answeredLocally.failure && answeredLocally.reply.trim(),
      "A local turn with an attached file was not answered: " + JSON.stringify(answeredLocally));
    assert.equal(answeredLocally.sentRequest, null, "A local turn with an attached file reported something sent.");
    await invoke("set_security_profile", { profile: "privateCloud" });
    const earlier = [
      { role: "user", content: "Read this.", reworded: null, attachments: [wide] },
      { role: "assistant", content: "Done.", reworded: null, attachments: [] },
    ];
    for (const [attachments, history] of [[[wide], []], [[], earlier]]) {
      const cloud = await askChat("near", attachments, history);
      assert.match(String(cloud.refused), /Attached files stay on this PC/,
        "A cloud turn carrying an attached file was not refused: " + JSON.stringify(cloud));
    }
    // A cloud request can be reviewed before it goes, and one that no longer matches its review is refused before sending.
    const draft = chatTurn("near", [], []);
    const review = await invoke("review_chat_turn", { request: draft });
    assert.equal(review.state, "ready", "A NEAR request could not be reviewed: " + JSON.stringify(review));
    assert.equal(review.request.message, draft.prompt, "The review did not show the message that would be sent.");
    assert.match(review.fingerprint, /^[0-9a-f]{64}$/, "The review gave no fingerprint for the request.");
    const changed = await sendChat({ ...draft, prompt: "Reply with the single word NO.", reviewed: review.fingerprint });
    assert.match(String(changed.refused), /changed after preview/,
      "A request edited after its review was not refused: " + JSON.stringify(changed));
    proof.checks.push("A NEAR request was shown for review with nothing sent, and the same request edited after its review was refused before sending.");
    await invoke("set_security_profile", { profile: gateway.securityProfile });
    proof.checks.push("Text files were read on this PC (a long one cut to 12,000 characters, a UTF-16 one whole), an unreadable PDF and a binary file were refused, the local model answered a turn with a file attached, and a NEAR turn carrying a file, now or in an earlier message, was refused before sending.");
    await invoke("set_app_paused", { appId: connected.app.id, paused: true });
    await invoke("set_chat_model", { route: "zkapi", model: "cloak-qa/saved-pick" });

    await restart();
    const kept = (await invoke("list_connected_apps")).find(app => app.id === connected.app.id);
    assert.ok(kept, "The connected app was gone after a restart.");
    assert.deepEqual(
      [kept.paused, kept.monthlyLimitMicroUsd, kept.perRequestLimitMicroUsd, kept.dailyLimitMicroUsd],
      [true, 2500000, 100000, null], "The app's rules changed across a restart.");
    assert.equal((await invoke("get_app_state")).chatModels.zkapi, "cloak-qa/saved-pick",
      "The saved model for a provider was lost across a restart.");
    assert.equal(await invoke("remove_connected_app", { appId: connected.app.id }), true);
    proof.checks.push("A paused connected app was refused by the gateway on this PC and answered by the local model once resumed. Its pause and limits, and a saved model for a provider, were still there after restarting.");

    await checkSwitch(true);
    await button("Chat").click();
    await chatRow(second).waitFor();
    await chatRow(retried).waitFor();
    assert.equal(await chatList().getByRole("listitem").count(), 2, "Only the two saved chats should return.");

    await toggle(false);
    assert.deepEqual(stored(), { saving: false, chats: [], blobs: [] });
    await restart();
    await checkSwitch(false);
    await button("Chat").click();
    await chatList().getByText("No chats yet", { exact: true }).waitFor();
    proof.checks.push("Turning saving off deletes every saved chat and stays off after restarting.");
    await ensureLocalModel();
    proof.result = "passed";
  } catch (error) {
    proof.result = "failed";
    proof.error = String(error);
    throw error;
  } finally {
    await fs.writeFile(path.join(proofDir, "history.json"), JSON.stringify(proof, null, 2));
  }
}

// Drives the gateway's port and Restore Defaults in the installed app. Run it last: Restore Defaults forgets every approved folder.
async function verifySettings({ getPage, restart, record }) {
  const invoke = (command, args) => getPage().evaluate(
    ([name, input]) => window.__TAURI_INTERNALS__.invoke(name, input), [command, args]);
  const refusal = (command, args) => invoke(command, args).then(() => "done", error => String(error));
  const accepts = port => new Promise(resolve => {
    const socket = net.connect({ port, host: "127.0.0.1" });
    socket.once("connect", () => { socket.destroy(); resolve(true); });
    socket.once("error", () => resolve(false));
  });
  const closes = async port => {
    for (let attempt = 0; attempt < 50; attempt += 1) {
      if (!await accepts(port)) return true;
      await pause(100);
    }
    return false;
  };

  const before = await invoke("get_app_state");
  assert.equal(before.door.state, "open", "The gateway for connected apps is not running.");
  const home = before.doorPort;
  const connected = await invoke("create_connected_app", { name: "Cloak QA port app" });
  // A request that names no model is refused by the gateway itself, so it shows which port answers without a model running.
  const ask = port => fetch("http://127.0.0.1:" + port + "/v1/chat/completions", {
    method: "POST",
    headers: { "content-type": "application/json", authorization: "Bearer " + connected.oneTimeApiKey },
    body: JSON.stringify({ messages: [{ role: "user", content: "Reply with the single word OK." }] }),
  }).then(async answer => answer.status === 400 && (await answer.text()).includes("model is required."), () => false);
  const answersOn = async port => {
    for (let attempt = 0; attempt < 50; attempt += 1) {
      if (await ask(port)) return true;
      await pause(100);
    }
    return false;
  };
  assert.equal(home, 8742, "The gateway did not start on its default port.");
  assert.ok(await answersOn(home), "The gateway did not answer on its port.");

  const moved = await freePort();
  assert.equal((await invoke("set_door_port", { port: moved })).doorPort, moved, "The gateway did not report its new port.");
  assert.ok(await closes(home), "The gateway still accepted connections on its old port.");
  assert.ok(await answersOn(moved), "The gateway did not answer on its new port.");
  const holder = await listen();
  assert.match(await refusal("set_door_port", { port: holder.address().port }), /Another app is using this port/,
    "A port another app holds was not refused.");
  await close(holder);
  assert.match(await refusal("set_door_port", { port: 80 }), /1024/, "A port below 1024 was not refused.");
  assert.equal((await invoke("get_app_state")).doorPort, moved, "A refused port change moved the gateway.");
  assert.ok(await answersOn(moved), "The gateway stopped answering after a refused port change.");
  await restart();
  assert.equal((await invoke("get_app_state")).doorPort, moved, "The gateway's port was lost across a restart.");
  assert.ok(await answersOn(moved), "The gateway did not answer on its saved port after a restart.");
  record("The gateway moved to another port and answered there, with the old port closed. A port another app held and a port below 1024 were refused with the gateway left where it was, and the new port was still in use after restarting.");

  await invoke("update_settings", { patch: { veniceAllTiers: true, proofFreshness: "oneHour", freeMemory: "oneHour", quickBarShortcut: "Ctrl+Shift+K" } });
  const settings = state => [state.doorPort, state.veniceAllTiers, state.proofFreshness, state.doorModel,
    state.freeMemory, state.quickBarShortcut, state.quickBarRefusal];
  const defaults = [8742, false, "tenMinutes", "", "twoMinutes", "Alt+Space", null];
  assert.deepEqual(settings(await invoke("update_settings", { patch: { doorModel: "cloak-qa/every-app" } })),
    [moved, true, "oneHour", "cloak-qa/every-app", "oneHour", "Ctrl+Shift+K", null],
    "Changed settings were not reported.");
  const savedPick = before.chatModels.zkapi;
  const folders = (await invoke("list_rag_folders")).length;
  assert.deepEqual(settings(await invoke("restore_defaults")), defaults,
    "Restore Defaults did not put the settings and the port back.");
  assert.ok(await closes(moved), "The gateway still accepted connections on the port it left.");
  assert.ok(await answersOn(8742), "The gateway did not answer on its default port.");
  await restart();
  const restored = await invoke("get_app_state");
  assert.deepEqual(settings(restored), defaults, "Restored settings were lost across a restart.");
  assert.equal(restored.chatModels.zkapi, savedPick, "Restore Defaults lost the saved model for a provider.");
  assert.equal(restored.welcomed, true, "Restore Defaults forgot that the welcome tour was shown.");
  assert.deepEqual(await invoke("list_rag_folders"), [], "Restore Defaults kept an approved folder.");
  assert.ok((await invoke("list_connected_apps")).some(app => app.id === connected.app.id),
    "Restore Defaults removed a connected app.");
  assert.equal(await invoke("remove_connected_app", { appId: connected.app.id }), true);
  record("Restore Defaults put the port, All tiers, Hardware check, Free Memory, the Quick Bar's shortcut and the model for every app back, forgot " + folders
    + " approved folder(s), and kept the connected app, the saved model for a provider and the welcome. All of it held after restarting.");
}

module.exports = { verifyHistory, verifySettings };
