"use strict";
(() => {
  const data = window.CLOAK_GUIDE;
  const article = document.getElementById("article");
  if (!data?.pages?.length) {
    article.textContent = "The guide is incomplete. Reinstall Cloak to restore its documentation.";
    return;
  }
  const pages = new Map(data.pages.map(page => [page.id, page]));
  const search = document.getElementById("search");
  const chapters = document.getElementById("chapters");
  const menu = document.getElementById("menu");
  const visited = [];
  let current = "";
  let rendered = false;
  document.getElementById("snapshot").textContent = `Docs ${data.docs_release} · ${data.snapshot_date} · ${data.pages.length} pages`;
  document.getElementById("provenance").textContent = data.provenance;

  function drawContents() {
    chapters.replaceChildren();
    const words = search.value.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
    let group = null;
    let matches = 0;
    for (const page of data.pages) {
      const haystack = `${page.title} ${page.text}`.toLocaleLowerCase();
      if (!words.every(word => haystack.includes(word))) continue;
      matches++;
      if (group !== page.group && !words.length) {
        group = page.group;
        const heading = document.createElement("h2");
        heading.textContent = group;
        chapters.append(heading);
      }
      const link = document.createElement("a");
      link.href = `#${page.id}`;
      link.textContent = page.title;
      if (page.id === current) link.setAttribute("aria-current", "page");
      if (words.length) {
        const excerpt = document.createElement("span");
        excerpt.className = "search-excerpt";
        const start = Math.max(0, page.text.toLocaleLowerCase().indexOf(words[0]) - 50);
        excerpt.textContent = `${start ? "…" : ""}${page.text.slice(start, start + 150)}…`;
        link.append(excerpt);
      }
      chapters.append(link);
    }
    document.getElementById("search-status").textContent = words.length ? `${matches} ${matches === 1 ? "page" : "pages"} found` : "";
  }

  function showPage() {
    let route;
    try { route = decodeURI(location.hash.slice(1)); } catch { route = data.entry; }
    if (route === "article") { article.focus(); return; }
    const [path, rawAnchor] = (route || data.entry).split("#", 2);
    const page = pages.get(path);
    if (!page) {
      article.replaceChildren();
      const title = document.createElement("h1");
      title.id = "page-title";
      title.textContent = "That page isn’t in this guide";
      const link = document.createElement("a");
      link.href = `#${data.entry}`;
      link.textContent = "Open the inference guide";
      article.append(title, link);
      current = "";
      drawContents();
      return;
    }
    const changed = current !== page.id;
    if (changed && current) visited.push(current);
    current = page.id;
    if (changed) {
      article.innerHTML = page.html;
      document.title = `${page.title} · Cloak User Guide`;
      window.scrollTo(0, 0);
      if (rendered) article.focus({ preventScroll: true });
      rendered = true;
    }
    let anchor = rawAnchor;
    try { if (anchor) anchor = decodeURIComponent(anchor); } catch { anchor = null; }
    if (anchor) {
      const target = document.getElementById(anchor);
      if (target && article.contains(target)) {
        let parent = target.parentElement;
        while (parent && parent !== article) {
          if (parent.tagName === "DETAILS") parent.open = true;
          parent = parent.parentElement;
        }
        target.scrollIntoView();
      }
    }
    drawContents();
    document.getElementById("back").disabled = visited.length === 0;
    document.body.classList.remove("menu-open");
    menu.setAttribute("aria-expanded", "false");
  }

  document.getElementById("back").addEventListener("click", () => {
    const previous = visited.pop();
    if (!previous) return;
    current = "";
    location.hash = previous;
  });
  search.addEventListener("input", drawContents);
  menu.addEventListener("click", () => {
    const open = document.body.classList.toggle("menu-open");
    menu.setAttribute("aria-expanded", String(open));
    if (open) search.focus();
  });
  document.addEventListener("keydown", event => {
    if (event.key === "Escape" && document.activeElement === search && search.value) {
      event.preventDefault();
      search.value = "";
      drawContents();
      return;
    }
    if (event.key === "Escape" && document.body.classList.contains("menu-open")) {
      event.preventDefault();
      document.body.classList.remove("menu-open");
      menu.setAttribute("aria-expanded", "false");
      menu.focus();
      return;
    }
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
      event.preventDefault();
      document.body.classList.add("menu-open");
      menu.setAttribute("aria-expanded", "true");
      search.focus();
    }
  });
  document.addEventListener("click", event => {
    const link = event.target instanceof Element ? event.target.closest("a") : null;
    if (!link || !link.classList.contains("external")) return;
    // macOS intercepts the user-activated navigation in WKNavigationDelegate.
    // The Tauri frame delegates only the URL; the host asks before opening a browser.
    if (window.parent !== window) {
      event.preventDefault();
      window.parent.postMessage({ type: "cloak-guide-external", url: link.href }, location.origin === "null" ? "*" : location.origin);
    }
  });
  window.addEventListener("hashchange", showPage);
  showPage();
})();
