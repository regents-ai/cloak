import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { JSDOM, ResourceLoader, VirtualConsole } from "jsdom";

// These checks run the generated reader's actual scripts and DOM interactions.
// JSDOM does not prove native WebView behavior, CSP enforcement, layout, media
// playback or operating-system network isolation. Native smoke tests remain due.
const bundle = realpathSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../reference/user-guide"));
const index = path.join(bundle, "index.html");

class BundleResources extends ResourceLoader {
  requested = [];
  rejected = [];

  fetch(url) {
    const reject = reason => {
      this.rejected.push({ url, reason });
      throw new Error(`Reader resource rejected: ${reason}: ${url}`);
    };
    const parsed = new URL(url);
    if (parsed.protocol !== "file:") return reject("remote or non-file URL");
    const filename = realpathSync(fileURLToPath(parsed));
    const relative = path.relative(bundle, filename);
    if (relative.startsWith(`..${path.sep}`) || relative === ".." || path.isAbsolute(relative)) {
      return reject("outside the bundled guide");
    }
    this.requested.push(relative);
    return Promise.resolve(readFileSync(filename));
  }
}

function eventAfter(window, eventName, action) {
  return new Promise((resolve, reject) => {
    const finish = () => {
      clearTimeout(timeout);
      resolve();
    };
    const timeout = setTimeout(() => {
      window.removeEventListener(eventName, finish);
      reject(new Error(`Reader did not emit ${eventName}`));
    }, 5000);
    window.addEventListener(eventName, finish, { once: true });
    try {
      action?.();
    } catch (error) {
      clearTimeout(timeout);
      window.removeEventListener(eventName, finish);
      reject(error);
    }
  });
}

async function openReader(t, { embedded = false } = {}) {
  const resources = new BundleResources();
  const errors = [];
  const networkAttempts = [];
  const scrolled = [];
  const messages = [];
  const virtualConsole = new VirtualConsole();
  virtualConsole.on("jsdomError", error => errors.push(error.message));
  const dom = await JSDOM.fromFile(index, {
    runScripts: "dangerously",
    resources,
    virtualConsole,
    pretendToBeVisual: true,
    beforeParse(window) {
      // Layout has no implementation in JSDOM; record the selected scroll target.
      window.scrollTo = () => {};
      window.HTMLElement.prototype.scrollIntoView = function () { scrolled.push(this.id); };
      const rejectNetwork = value => {
        networkAttempts.push(String(value));
        throw new Error(`Reader attempted a network API: ${value}`);
      };
      window.fetch = rejectNetwork;
      window.XMLHttpRequest.prototype.open = (_method, url) => rejectNetwork(url);
      window.WebSocket = class { constructor(url) { rejectNetwork(url); } };
      window.EventSource = class { constructor(url) { rejectNetwork(url); } };
      window.navigator.sendBeacon = rejectNetwork;
      if (embedded) {
        // Model the embedding boundary; the native host's receiver is tested
        // separately. This captures only what the actual reader delegates.
        Object.defineProperty(window, "parent", {
          configurable: true,
          value: {
            postMessage(message, targetOrigin) {
              messages.push({ message: structuredClone(message), targetOrigin });
            },
          },
        });
      }
    },
  });
  t.after(() => dom.window.close());
  if (dom.window.document.readyState !== "complete") await eventAfter(dom.window, "load");
  const assertLocal = () => {
    assert.deepEqual(errors, [], "generated reader raised a runtime or resource error");
    assert.deepEqual(resources.rejected, [], "reader requested an unbundled resource");
    assert.deepEqual(networkAttempts, [], "reader called a network API");
    for (const required of ["content.js", "guide.js", "guide.css"]) {
      assert.ok(resources.requested.includes(required), `${required} was not loaded from the bundle`);
    }
  };
  assertLocal();
  return { window: dom.window, document: dom.window.document, resources, scrolled, messages, assertLocal };
}

function chapterLinks(document) {
  return [...document.querySelectorAll("#chapters a")];
}

async function follow(window, link) {
  assert.ok(link, "expected a visible guide link");
  await eventAfter(window, "hashchange", () => link.click());
}

test("the bundled reader opens on inference and renders all 59 chapters", async t => {
  const reader = await openReader(t);
  const { document, window } = reader;
  const article = document.getElementById("article");
  assert.equal(article.querySelector("h1")?.textContent, "Local AI on Mac, Windows & Linux");
  assert.equal(article.querySelector("h2")?.textContent, "Inference matrix: what runs on your computer");
  assert.match(document.getElementById("snapshot").textContent, /59 pages/);
  assert.equal(document.getElementById("back").disabled, true);

  const chapters = chapterLinks(document).map(link => ({ href: link.getAttribute("href"), title: link.textContent }));
  assert.equal(chapters.length, 59);
  assert.equal(new Set(chapters.map(chapter => chapter.href)).size, 59);
  for (const chapter of chapters) {
    const link = chapterLinks(document).find(candidate => candidate.getAttribute("href") === chapter.href);
    await follow(window, link);
    assert.equal(article.querySelectorAll("h1").length, 1, `${chapter.href} has an ambiguous title`);
    assert.equal(article.querySelector("h1#page-title")?.textContent, chapter.title, chapter.href);
    assert.equal(document.querySelector('#chapters a[aria-current="page"]')?.getAttribute("href"), chapter.href);
  }
  reader.assertLocal();
});

test("MLX search, Escape, chapter navigation, Back and heading links work locally", async t => {
  const reader = await openReader(t);
  const { document, window } = reader;
  const search = document.getElementById("search");
  search.focus();
  search.value = "MLX";
  search.dispatchEvent(new window.Event("input", { bubbles: true }));
  const results = chapterLinks(document);
  assert.ok(results.length > 0 && results.length < 59, "search must narrow the chapter list");
  assert.ok(results.some(link => link.getAttribute("href") === "#/docs/cloak/inference"));
  assert.ok(results.some(link => link.getAttribute("href") === "#/docs/cloak/local/models"));
  assert.equal(document.getElementById("search-status").textContent, `${results.length} pages found`);
  assert.ok(document.querySelector("#chapters .search-excerpt"), "search should show a useful excerpt");

  search.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  assert.equal(search.value, "");
  assert.equal(chapterLinks(document).length, 59);
  assert.equal(document.getElementById("search-status").textContent, "");
  assert.equal(document.activeElement, search);

  await follow(window, document.querySelector('#article a[href="#/docs/cloak/local/models"]'));
  assert.equal(document.querySelector("#article h1")?.textContent, "Models & Studio");
  assert.equal(document.activeElement, document.getElementById("article"));
  assert.equal(document.getElementById("back").disabled, false);
  await eventAfter(window, "hashchange", () => document.getElementById("back").click());
  assert.equal(document.querySelector("#article h1")?.textContent, "Local AI on Mac, Windows & Linux");
  assert.equal(document.getElementById("back").disabled, true);

  const anchor = "auto-discovery-of-external-local-servers-127-0-0-1";
  await follow(window, document.querySelector(`#article a[href="#/docs/cloak/local/models#${anchor}"]`));
  assert.equal(document.querySelector("#article h1")?.textContent, "Models & Studio");
  assert.ok(document.getElementById(anchor), "the internal heading must exist");
  assert.equal(reader.scrolled.at(-1), anchor, "heading navigation must select the requested section");
  reader.assertLocal();
});

test("a missing chapter can recover to the previously displayed inference guide", async t => {
  const reader = await openReader(t);
  const { document, window } = reader;
  assert.equal(document.querySelector("#article h1")?.textContent, "Local AI on Mac, Windows & Linux");
  await eventAfter(window, "hashchange", () => { window.location.hash = "/docs/cloak/not-in-this-snapshot"; });
  assert.equal(document.querySelector("#article h1")?.textContent, "That page isn’t in this guide");
  await follow(window, document.querySelector('#article a[href="#/docs/cloak/inference"]'));
  assert.equal(document.querySelector("#article h1")?.textContent, "Local AI on Mac, Windows & Linux");
  assert.equal(document.querySelector("#article h2")?.textContent, "Inference matrix: what runs on your computer");
  assert.equal(document.querySelector('#chapters a[aria-current="page"]')?.getAttribute("href"), "#/docs/cloak/inference");
  reader.assertLocal();
});

test("an embedded reader delegates a clicked external link and keeps the guide open", async t => {
  const reader = await openReader(t, { embedded: true });
  const { document, window } = reader;
  const link = document.querySelector('#article a.external[href^="https://"]');
  assert.ok(link, "the inference guide must expose its online reference");
  assert.equal(reader.messages.length, 0, "opening the guide must not request a browser");
  const before = window.location.href;
  const click = new window.MouseEvent("click", { bubbles: true, cancelable: true, button: 0 });
  link.dispatchEvent(click);
  assert.equal(click.defaultPrevented, true);
  assert.equal(window.location.href, before);
  assert.deepEqual(reader.messages, [{
    message: { type: "cloak-guide-external", url: link.href },
    targetOrigin: "*",
  }]);
  assert.equal(document.querySelector("#article h1")?.textContent, "Local AI on Mac, Windows & Linux");
  reader.assertLocal();
});
