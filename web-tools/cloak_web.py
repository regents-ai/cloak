"""Cloak's local website importer. Its caller owns preview, consent and storage."""

import argparse
import json
import os
import queue
import signal
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from urllib.parse import urlsplit

from websockets.exceptions import WebSocketException


class WebError(Exception):
    pass


def web_url(value):
    try:
        parts = urlsplit(value)
        if (
            parts.scheme in ("http", "https")
            and parts.hostname
            and not (parts.username is not None or parts.password is not None)
        ):
            _ = parts.port
            return value
    except ValueError:
        pass
    raise WebError("Enter an http or https website address without a password.")


def controls(messages):
    # os.read avoids holding a buffered stdin lock when a completed import exits.
    incoming = b""
    try:
        while chunk := os.read(0, 32):
            incoming += chunk
            while b"\n" in incoming:
                line, incoming = incoming.split(b"\n", 1)
                messages.put(line.strip().decode("ascii", "replace"))
    finally:
        messages.put("cancel")


def clean_env():
    names = {
        "PATH",
        "HOME",
        "USERPROFILE",
        "SYSTEMROOT",
        "WINDIR",
        "SYSTEMDRIVE",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "COMSPEC",
        "LANG",
        "LC_ALL",
    }
    return {k: v for k, v in os.environ.items() if k.upper() in names}


def read_import(url, site, messages):
    directory = (
        Path(sys.executable).parent
        if getattr(sys, "frozen", False)
        else Path(__file__).parent / "build" / "firecrawl" / "bin"
    )
    binary = directory / (
        "firecrawl-local.exe" if os.name == "nt" else "firecrawl-local"
    )
    if not binary.is_file():
        raise WebError("The website importer is missing. Reinstall Cloak.")
    args = [str(binary), "crawl" if site else "scrape", url]
    # An explicitly requested loopback development site can also be imported.
    if urlsplit(url).hostname not in ("localhost", "127.0.0.1", "::1"):
        args.append("--public-only")
    if site:
        args.extend(["--limit", "25", "--concurrency", "4"])
    with (
        tempfile.TemporaryDirectory(prefix="cloak-import-") as work,
        tempfile.TemporaryFile() as data,
    ):
        env = {
            **clean_env(),
            "FIRECRAWL_CLOUD": "off",
            "FIRECRAWL_LOCAL_BROWSER": "never",
            "FIRECRAWL_LOCAL_HOME": work,
            "FIRECRAWL_CLI_CREDENTIALS": str(Path(work) / "unused"),
        }
        with subprocess.Popen(
            args,
            env=env,
            cwd=work,
            stdin=subprocess.DEVNULL,
            stdout=data,
            stderr=subprocess.DEVNULL,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        ) as proc:
            try:
                while proc.poll() is None:
                    try:
                        if messages.get(timeout=0.15) == "cancel":
                            raise WebError("Import canceled.")
                    except queue.Empty:
                        pass
            finally:
                if proc.poll() is None:
                    proc.kill()
            if proc.returncode:
                raise WebError(
                    "The website could not be read. Check the address or open it interactively."
                )
        data.seek(0, os.SEEK_END)
        if data.tell() > 48 * 1024 * 1024:
            raise WebError(
                "This import is too large. Try one page or a narrower section of the site."
            )
        data.seek(0)
        record = json.load(data)
    pages = []
    skipped = len(record.get("errors", [])) + len(record.get("robotsBlocked", []))
    warnings = []
    for item in record.get("data", []) if site else [record.get("data") or {}]:
        meta = item.get("metadata") or {}
        text = (item.get("markdown") or "").strip()
        if item.get("blocked") or meta.get("statusCode", 200) >= 400 or not text:
            skipped += 1
            continue
        final_url = web_url(meta.get("url") or meta.get("sourceURL") or url)
        pages.append(
            {"url": final_url, "title": meta.get("title") or final_url, "text": text}
        )
        if (
            item.get("warning")
            and "Some content may require the interactive browser." not in warnings
        ):
            warnings.append("Some content may require the interactive browser.")
    if not pages:
        raise WebError(
            "No readable pages were returned. Try opening the website interactively."
        )
    if skipped:
        warnings.append(f"{skipped} page(s) were unavailable or excluded by the site.")
    if site and len(pages) == 25:
        warnings.append("The import reached its 25-page limit.")
    return {"pages": pages, "warnings": warnings}


def capture_browser(url, messages, *, headless=False):
    from browser_use.browser.local import LocalBrowser
    from websockets.sync.client import connect

    browser = LocalBrowser()
    try:
        settings = browser.tmp / "profile" / "Default"
        settings.mkdir(parents=True)
        (settings / "Preferences").write_text(
            json.dumps(
                {
                    "signin": {"allowed": False},
                    "sync": {"requested": False},
                    "credentials_enable_service": False,
                    "profile": {"password_manager_enabled": False},
                }
            ),
            encoding="utf-8",
        )
        endpoint = browser.start(headless=headless)
        with connect(
            endpoint,
            open_timeout=8,
            close_timeout=2,
            max_size=16 * 1024 * 1024,
            proxy=None,
        ) as connection:
            sequence = 0

            def request(method, params=None, session=None):
                nonlocal sequence
                sequence += 1
                message = {"id": sequence, "method": method, "params": params or {}}
                if session:
                    message["sessionId"] = session
                connection.send(json.dumps(message))
                while True:
                    response = json.loads(connection.recv(timeout=12))
                    if response.get("id") == sequence:
                        if "error" in response:
                            raise WebError(
                                "The browser page changed. Return to the page and try again."
                            )
                        return response["result"]

            def page_targets():
                return [
                    t
                    for t in request("Target.getTargets")["targetInfos"]
                    if t["type"] == "page"
                ]

            def attach(target):
                return request(
                    "Target.attachToTarget",
                    {"targetId": target["targetId"], "flatten": True},
                )["sessionId"]

            initial = attach(page_targets()[0])
            request("Page.navigate", {"url": url}, initial)
            request("Target.detachFromTarget", {"sessionId": initial})
            print("READY", file=sys.stderr, flush=True)
            while True:
                if browser.proc.poll() is not None:
                    raise WebError("The browser was closed before a page was captured.")
                try:
                    action = messages.get(timeout=0.2)
                except queue.Empty:
                    continue
                if action == "cancel":
                    raise WebError("Capture canceled.")
                if action == "save":
                    break

            candidates = []
            for target in page_targets():
                session = attach(target)
                state = request(
                    "Runtime.evaluate",
                    {"expression": "document.visibilityState", "returnByValue": True},
                    session,
                )
                candidates.append((session, state["result"].get("value") == "visible"))
            active = [session for session, visible in candidates if visible]
            if len(candidates) == 1:
                active = [candidates[0][0]]
            if len(active) != 1:
                raise WebError(
                    "Leave the page you want open in one browser tab and try again."
                )
            session = active[0]
            frame = request("Page.getFrameTree", session=session)["frameTree"]["frame"]
            if frame.get("unreachableUrl"):
                raise WebError("The browser could not load this page.")
            final_url = web_url(frame["url"])
            # Read only the rendered text of the top-level document. No user code or form values.
            world = request(
                "Page.createIsolatedWorld",
                {"frameId": frame["id"], "worldName": "Cloak reader"},
                session,
            )
            value = (
                request(
                    "Runtime.evaluate",
                    {
                        "contextId": world["executionContextId"],
                        "expression": "({title: document.title, text: document.body?.innerText || ''})",
                        "returnByValue": True,
                    },
                    session,
                )["result"].get("value")
                or {}
            )
            text = value.get("text", "").strip()
            if not text:
                raise WebError("This page has no visible text to save.")
            return {
                "pages": [
                    {
                        "title": value.get("title") or final_url,
                        "url": final_url,
                        "text": text,
                    }
                ],
                "warnings": [],
            }
    finally:
        browser.stop()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=["import", "browse"])
    parser.add_argument("--url", required=True)
    parser.add_argument("--scope", choices=["page", "site"], default="page")
    args = parser.parse_args()
    # Never inherit an account, cloud override or proxy from the app's environment.
    env = clean_env()
    os.environ.clear()
    os.environ.update(env)
    os.environ.update(
        ANONYMIZED_TELEMETRY="false",
        BROWSER_USE_AUTO_LOGIN="false",
        BROWSER_USE_SETUP_LOGGING="false",
        PYTHON_DOTENV_DISABLED="1",
    )
    if os.name == "nt" and getattr(sys, "frozen", False):
        import ctypes

        ctypes.windll.kernel32.SetDllDirectoryW(None)
    url = web_url(args.url.strip())
    messages = queue.Queue()
    threading.Thread(target=controls, args=(messages,), daemon=True).start()
    result = (
        read_import(url, args.scope == "site", messages)
        if args.mode == "import"
        else capture_browser(url, messages)
    )
    sys.stdout.buffer.write(
        json.dumps(result, ensure_ascii=False).encode("utf-8") + b"\n"
    )


if __name__ == "__main__":

    def terminate(*_):
        raise SystemExit(1)

    signal.signal(signal.SIGTERM, terminate)
    try:
        main()
    except WebError as error:
        print(error, file=sys.stderr)
        sys.exit(1)
    except (
        OSError,
        ValueError,
        RuntimeError,
        KeyError,
        IndexError,
        WebSocketException,
    ) as error:
        message = str(error)
        if "No Chrome" in message or "No Google Chrome" in message:
            message = "Install Chrome, Chromium or Microsoft Edge to open an interactive page."
        else:
            message = "The website could not be opened or captured. Check the address and try again."
        print(message, file=sys.stderr)
        sys.exit(1)
