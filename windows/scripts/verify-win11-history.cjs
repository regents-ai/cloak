const assert = require("node:assert/strict");
const { createHash, randomUUID } = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");

async function verifyHistory({ getPage, restart, proofDir, ensureLocalModel }) {
  const directory = path.join(process.env.LOCALAPPDATA, "Regents", "Cloak");
  const filename = "chat-history.sqlite3";
  const proof = { checks: [] };
  const button = name => getPage().getByRole("button", { name, exact: true });
  const user = () => getPage().getByRole("article", { name: "Your message" });
  const replies = () => getPage().getByRole("article", { name: "Assistant reply" });
  const makePrompt = () => "Reference " + randomUUID() + ". Name one color in a single word.";

  async function checkSwitch(checked) {
    await button("General").click();
    await getPage().getByRole("switch", { name: "Save chat history", checked })
      .and(getPage().locator(":enabled")).waitFor();
  }

  async function toggle(checked) {
    await checkSwitch(!checked);
    await getPage().getByRole("switch", {name: "Save chat history"}).click();
    await checkSwitch(checked);
  }

  async function send(prompt) {
    await button("Chat").click();
    await button("Local AI").click();
    const reply = replies().nth(await replies().count());
    await getPage().getByRole("textbox", {name: "Message prompt"}).fill(prompt);
    await button("Send").click();
    await reply.getByText(/Managed llama-server.*loopback/i).waitFor({timeout: 180000});
    await button("Sending…").waitFor({state: "hidden"});
    const answer = await reply.locator("p").first().innerText();
    assert.ok(answer.trim(), "The bundled model returned an empty answer.");
    return answer;
  }

  function stored() {
    const db = new DatabaseSync(path.join(directory, filename), { readOnly: true });
    try {
      return {
        session: db.prepare("SELECT id FROM chat_session").get()?.id,
        blobs: db.prepare("SELECT sealed FROM chat_messages ORDER BY rowid").all()
          .map(row => Buffer.from(row.sealed))
      };
    } finally { db.close(); }
  }

  try {
    await checkSwitch(false);
    const ephemeral = makePrompt();
    await send(ephemeral);
    assert.deepEqual(stored(), {session: undefined, blobs: []});
    proof.checks.push("Saving starts off. Sending a local turn creates no stored messages.");

    await toggle(true);
    const saved = makePrompt();
    const answer = await send(saved);
    const { session, blobs } = stored();
    assert.ok(session);
    assert.equal(blobs.length, 2, "Only turns sent after opting in should be stored.");
    const dpapiHeader = Buffer.from("01000000d08c9ddf0115d1118c7a00c04fc297eb", "hex");
    assert.ok(blobs.every(blob => blob.subarray(0, dpapiHeader.length).equals(dpapiHeader)),
      "Expected both messages to have Windows DPAPI's protected-data header.");
    const checkedFiles = (await fs.readdir(directory)).filter(name =>
      name === filename || name.startsWith(filename + "-"));
    const plaintext = [ephemeral, saved, '"text":' + JSON.stringify(answer)];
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
    proof.dpapiProtectedMessages = blobs.length;
    proof.checks.push("Both saved messages are protected by Windows. No readable prompt or serialized reply appears in the chat database or its side files.");

    await restart();
    await checkSwitch(true);
    await button("Chat").click();
    await user().getByText(saved, {exact: true}).waitFor();
    assert.equal(await user().count(), 1);
    assert.equal(await replies().count(), 1);
    assert.equal(await replies().locator("p").first().innerText(), answer);
    proof.restoredReplySha256 = createHash("sha256").update(answer).digest("hex");
    await getPage().screenshot({path: path.join(proofDir, "history-restored.png")});
    proof.checks.push("The saved prompt and exact model reply return after restarting. The earlier unsaved turn stays gone.");

    await button("Clear chat").click();
    await button("Cancel").click();
    assert.equal(stored().blobs.length, 2);
    await button("Clear chat").click();
    await button("Delete chat").click();
    await user().waitFor({state: "hidden"});
    const cleared = stored();
    assert.ok(cleared.session && cleared.session !== session);
    assert.equal(cleared.blobs.length, 0);
    // A model turn that began in the old conversation can still finish after deletion.
    await getPage().evaluate(({ sessionId, id }) => window.__TAURI_INTERNALS__.invoke("save_chat_message", {
      sessionId, message: {id, role: "assistant", text: "Late test response", route: "local", model: "fixture"}
    }), {sessionId: session, id: randomUUID()});
    assert.equal(stored().blobs.length, 0);

    // A chat keeps the provider it started with, so the cloud turn needs the empty chat.
    await button("General").click();
    const profiles = getPage().getByRole("radiogroup", {name: "Where AI can run"});
    const previousProfile = await profiles.getByRole("radio", {checked: true}).innerText();
    await profiles.getByRole("radio", {name: "Cloud allowed", exact: true}).click();
    await profiles.getByRole("radio", {name: "Cloud allowed", checked: true}).waitFor();
    await button("Chat").click();
    await button("NEAR TEE").click();
    const blocked = "Cloak QA placeholder: -----BEGIN TEST PRIVATE KEY-----";
    await getPage().getByRole("textbox", {name: "Message prompt"}).fill(blocked);
    await button("Test Block").click();
    await replies().last().getByText("Blocked before send", {exact: true}).waitFor();
    await button("Sending…").waitFor({state: "hidden"});
    assert.equal(stored().blobs.length, 0, "A refused turn was saved to chat history.");
    await button("General").click();
    await profiles.getByRole("radio", {name: previousProfile, exact: true}).click();
    await profiles.getByRole("radio", {name: previousProfile, checked: true}).waitFor();
    proof.checks.push("With saving on, the firewall blocked a synthetic private-key header before dispatch and saved neither message.");

    await restart();
    await checkSwitch(true);
    await button("Chat").click();
    assert.equal(await getPage().getByRole("article").count(), 0);
    proof.checks.push("Cancel keeps the chat. Confirming deletes it across restarts, keeps saving on, and rejects a late write from the deleted conversation.");

    await ensureLocalModel();
    await send(makePrompt());
    assert.equal(stored().blobs.length, 2);
    await toggle(false);
    assert.deepEqual(stored(), {session: undefined, blobs: []});
    await restart();
    await checkSwitch(false);
    await button("Chat").click();
    assert.equal(await getPage().getByRole("article").count(), 0);
    proof.checks.push("Turning saving off removes the next saved chat and stays off after restarting.");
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
