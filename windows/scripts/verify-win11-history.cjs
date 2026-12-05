const assert = require("node:assert/strict");
const { createHash, randomUUID } = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");
const { setTimeout: pause } = require("node:timers/promises");

// Drives Chat in the installed app. It starts and ends with the local model serving.
async function verifyHistory({ getPage, restart, proofDir, ensureLocalModel }) {
  const directory = path.join(process.env.LOCALAPPDATA, "Regents", "Cloak");
  const filename = "chat-history.sqlite3";
  const proof = { checks: [] };
  const button = name => getPage().getByRole("button", { name, exact: true });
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
    await button("General").click();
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
    await button("Local AI").click();
    assert.equal(await getPage().getByRole("article").count(), 0, "New Chat did not open an empty chat.");
  }

  async function answered(reply) {
    await reply.getByText(/Managed llama-server.*loopback/i).waitFor({ timeout: 180000 });
    await button("Sending…").waitFor({ state: "hidden" });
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
    await button("General").click();
    await autoRead(false).click();
    await autoRead(true).waitFor();
    await newLocalChat();
    await send(makePrompt());
    await played(2);
    await button("General").click();
    await autoRead(true).click();
    await autoRead(false).waitFor();
    proof.checks.push("Windows' own voice returned audible speech as a WAV file. Read aloud played a reply and finished, and with automatic reading on a new reply was played without a press.");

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
    assert.equal(await replies().first().locator(".answer-text").first().innerText(), answer);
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

    // The local model ends with the app, so the restart above left it stopped.
    const retried = makePrompt();
    await newLocalChat();
    await composer().fill(retried);
    await button("Send").click();
    await failed().getByText("Not answered", { exact: true }).waitFor({ timeout: 60000 });
    await button("Sending…").waitFor({ state: "hidden" });
    assert.equal(await replies().count(), 0);
    assert.equal(stored().blobs.length, 3, "A failed turn should save its question and no reply.");
    await ensureLocalModel();
    await button("Chat").click();
    await failed().getByRole("button", { name: "Ask Again", exact: true }).click();
    await answered(replies().first());
    assert.equal(await failed().count(), 0, "The failure notice stayed after the answer arrived.");
    assert.equal(await user().count(), 1, "Asking again repeated the question.");
    assert.equal(stored().blobs.length, 4);
    await getPage().screenshot({ path: path.join(proofDir, "history-retried.png") });
    proof.checks.push("With the local model stopped, a turn shows as not answered. Asking again after starting the model answers it in place, with the question shown once.");

    // A chat keeps the provider it started with, so the cloud turn needs an empty chat.
    await button("General").click();
    const profiles = getPage().getByRole("radiogroup", { name: "Where AI can run" });
    const previousProfile = await profiles.getByRole("radio", { checked: true }).innerText();
    await profiles.getByRole("radio", { name: "Cloud allowed", exact: true }).click();
    await profiles.getByRole("radio", { name: "Cloud allowed", checked: true }).waitFor();
    await button("Chat").click();
    await newChat().click();
    await button("NEAR TEE").click();
    const blocked = "Cloak QA placeholder: -----BEGIN TEST PRIVATE KEY-----";
    await composer().fill(blocked);
    await button("Test Block").click();
    await replies().last().getByText("Blocked before send", { exact: true }).waitFor();
    await button("Sending…").waitFor({ state: "hidden" });
    assert.equal(await sentRecord().count(), 0, "A blocked turn offered a record of something sent.");
    assert.equal(stored().chats.length, 2, "A refused turn created a saved chat.");
    assert.equal(stored().blobs.length, 4, "A refused turn was saved to chat history.");
    await button("General").click();
    await profiles.getByRole("radio", { name: previousProfile, exact: true }).click();
    await profiles.getByRole("radio", { name: previousProfile, checked: true }).waitFor();
    proof.checks.push("With saving on, the firewall blocked a synthetic private-key header before dispatch and saved neither message.");

    await restart();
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

module.exports = { verifyHistory };
