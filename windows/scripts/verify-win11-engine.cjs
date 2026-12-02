const { createHash } = require("node:crypto");
const { createReadStream } = require("node:fs");
const fs = require("node:fs/promises");
const path = require("node:path");

const model = "SmolLM2 360M Instruct";
const weightsSha = "48ab3034d0dd401fbc721eb1df3217902fee7dab9078992d66431f09b7750201";

async function verifyEngine({ getPage, proofDir }) {
  async function ensureLocalModel() {
    const page = getPage();
    await page.getByRole("button", {name: "Local Models", exact: true}).click();
    const ready = page.getByText(new RegExp("^Running " + model + " on http://127[.]0[.]0[.]1:"));
    const download = page.getByRole("button", {name: "Download " + model, exact: true});
    const start = page.getByRole("button", {name: "Start " + model, exact: true});
    await download.or(start).or(ready).first().waitFor({ timeout: 45000 });
    if (await download.isVisible()) {
      await download.click();
      await start.waitFor({ timeout: 360000 });
    }
    if (await start.isVisible()) await start.click();
    await ready.first().waitFor({ timeout: 120000 });
    return ready.first().innerText();
  }

  const status = await ensureLocalModel();
  const modelDir = path.join(process.env.LOCALAPPDATA, "Regents", "Cloak", "models", "smollm2-360m-instruct");
  const files = (await fs.readdir(modelDir, {recursive:true})).filter(name => name.toLowerCase().endsWith('.gguf'));
  if (files.length !== 1) throw new Error("Expected one downloaded SmolLM2 weights file.");
  const sha = createHash('sha256');
  for await (const block of createReadStream(path.join(modelDir, files[0]))) sha.update(block);
  const digest = sha.digest('hex');
  if (digest !== weightsSha) throw new Error("The installed model differs from the upstream weights.");

  const page = getPage();
  await page.getByRole("button", {name:"Websites", exact:true}).click();
  await page.getByRole("button", {name:/Friend beta guide/}).click();
  await page.getByRole("textbox", {name:"Ask Local AI about this page"}).fill("What is the title of this guide? Answer in one sentence.");
  await page.getByRole("button", {name:"Ask Local AI", exact:true}).click();
  const answer = page.locator(".web-answer");
  await answer.waitFor({timeout:180000});
  const answerText = (await answer.innerText()).trim();
  if (!answerText) throw new Error("The local model returned no readable answer.");
  if (answerText.startsWith("No local AI server responded on 127.0.0.1")) {
    throw new Error("The website reader displayed its connection instructions instead of a model response.");
  }
  await fs.writeFile(path.join(proofDir, "local-model.json"), JSON.stringify({
    model, weightsSha256:digest, runtimeSummary:status, offlinePageAnswer:answerText
  }, null, 2));
  await page.screenshot({path:path.join(proofDir,"local-model-answer.png")});
  return ensureLocalModel;
}

module.exports = { verifyEngine };
