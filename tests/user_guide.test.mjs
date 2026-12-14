import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, cp, rm, appendFile, writeFile, symlink, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { verify } from "../scripts/stage_user_guide.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const source = path.join(root, "reference/user-guide");

test("packaged guide covers every captured page and starts with inference", async () => {
  const { manifest } = await verify(source);
  const captured = JSON.parse(await readFile(path.join(root, "reference/user-guide-source.json"), "utf8"));
  assert.equal(manifest.entry, "/docs/cloak/inference");
  assert.deepEqual(manifest.pages.map(page => page.id), captured.pages.map(page => page.id));
  assert.ok(manifest.files.some(file => file.path.endsWith(".mp4")));
  assert.ok(manifest.files.some(file => file.path.endsWith(".webp")));
});

test("an offline package rejects changed, unlisted and linked files", async () => {
  const temporary = await mkdtemp(path.join(tmpdir(), "cloak-guide-"));
  try {
    const destination = path.join(temporary, "guide");
    await cp(source, destination, { recursive: true });
    const { raw } = await verify(source);
    await verify(destination, raw);
    await appendFile(path.join(destination, "guide.css"), "\n/* changed */\n");
    await assert.rejects(verify(destination, raw), /missing or changed/);
    await cp(path.join(source, "guide.css"), path.join(destination, "guide.css"));
    await writeFile(path.join(destination, "unexpected.txt"), "not in this release");
    await assert.rejects(verify(destination, raw), /unlisted files/);
    await rm(path.join(destination, "unexpected.txt"));
    if (process.platform !== "win32") {
      await symlink(path.join(source, "guide.css"), path.join(destination, "linked.css"));
      await assert.rejects(verify(destination, raw), /symlinks/);
    }
  } finally {
    await rm(temporary, { recursive: true, force: true });
  }
});
