import assert from "node:assert/strict";
import test from "node:test";
import { guideExternalURL } from "../src/lib/userGuide.ts";

const frame = {} as Window;
const origin = "http://tauri.localhost";
const message = (url = "https://regents.sh/cloak") => ({ data: { type: "cloak-guide-external", url }, source: frame, origin });

test("bundled guide accepts HTTP(S) links for browser confirmation", () => {
  assert.equal(guideExternalURL(message(), frame, origin), "https://regents.sh/cloak");
  assert.equal(guideExternalURL(message("http://localhost:4000/docs"), frame, origin), "http://localhost:4000/docs");
});

test("guide messages from another frame or origin are ignored", () => {
  assert.equal(guideExternalURL(message(), null, origin), null);
  assert.equal(guideExternalURL({ ...message(), source: {} as Window }, frame, origin), null);
  assert.equal(guideExternalURL({ ...message(), origin: "https://regents.sh" }, frame, origin), null);
  assert.equal(guideExternalURL({ ...message(), origin: "null" }, frame, origin), null);
});

test("opaque origins still require the exact bundled frame", () => {
  const opaque = { ...message(), origin: "null" };
  assert.equal(guideExternalURL(opaque, frame, "null"), "https://regents.sh/cloak");
  assert.equal(guideExternalURL({ ...opaque, source: {} as Window }, frame, "null"), null);
});

test("guide messages reject native commands, file paths, malformed data and embedded credentials", () => {
  for (const url of ["javascript:alert(1)", "data:text/html,hello", "file:///tmp/guide.html", "cloak://run", "/docs/cloak", "https://user:secret@regents.sh/", "not a URL"]) {
    assert.equal(guideExternalURL(message(url), frame, origin), null, url);
  }
  for (const data of [null, "https://regents.sh", { type: "other", url: "https://regents.sh" }, { type: "cloak-guide-external" }, { type: "cloak-guide-external", url: 7 }]) {
    assert.equal(guideExternalURL({ ...message(), data }, frame, origin), null);
  }
});
