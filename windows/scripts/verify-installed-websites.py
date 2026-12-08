# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["pywinauto==0.6.9; sys_platform == 'win32'", "pillow==12.1.1; sys_platform == 'win32'"]
# ///
"""Use the installed desktop app to save websites and read them after the source goes offline."""
import argparse, json, re, socket, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib import import_module
from pathlib import Path
from uuid import uuid4

guest_check = import_module("verify-installed-guest")


def serve_site(token, requests):
    docs = {
        "/guide/": ("guide", f'<p>GUIDE_{token}</p><a href="/guide/chapter">Read chapter</a>'),
        "/guide/chapter": ("chapter", f'<p>CHAPTER_{token}</p><a href="/guide/">Read guide</a>'),
        "/interactive": ("live", """<button id="show">Reveal note</button><p id="note"></p><script>
          document.getElementById('show').onclick = async function () {
            const response = await fetch('/reveal', {method: 'POST'});
            document.getElementById('note').textContent = await response.text();
            this.hidden = true;
          };</script>"""),
    }

    class Site(BaseHTTPRequestHandler):
        def send(self, code, text, content_type):
            data = text.encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", content_type + "; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            requests.append("GET " + self.path)
            if self.path == "/robots.txt":
                return self.send(200, "User-agent: *\nAllow: /\n", "text/plain")
            if self.path not in docs:
                return self.send(404, "Missing", "text/plain")
            title, body = docs[self.path]
            self.send(200, f"<!doctype html><html lang='en'><title>Cloak fixture {title} {token}</title><body><main>{body}</main></body></html>", "text/html")

        def do_POST(self):
            requests.append("POST " + self.path)
            self.send(200, f"REVEALED_{token}", "text/plain") if self.path == "/reveal" else self.send(404, "Missing", "text/plain")

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def saved_entry(window, title_pattern):
    matches = re.compile(title_pattern).match
    return window.child_window(control_type="Button", visible_only=False, predicate_func=lambda element: matches(element.name))


def verify(executable, output):
    import win32clipboard, win32con
    from pywinauto import Desktop, keyboard
    from pywinauto.uia_defines import IUIA
    from pywinauto.timings import wait_until

    desktop = Desktop(backend="uia")
    IUIA().iuia.GetRootElement()
    button, control, text = guest_check.button, guest_check.control, guest_check.status_text
    token, requests = uuid4().hex[:12], []
    receipt = {
        "startedAtUtc": guest_check.utc_now(), "result": "failed", "fixture": token,
        "driver": "Windows UI Automation", "installedExecutable": str(executable),
        "executableSha256": guest_check.sha256(executable), "requests": requests,
    }
    server = serve_site(token, requests)
    port = server.server_port
    address = f"http://127.0.0.1:{port}"
    process = window = None

    def launch():
        nonlocal process, window
        process, window, _ = guest_check.launch_installed(desktop, executable)
        if guest_check.skip_tour(window, "Websites"):
            raise RuntimeError("The welcome tour opened again after its first launch")
        button(window, "Websites").invoke()

    def enter(path):
        field, expected = control(window, "Edit", "Website address"), address + path
        win32clipboard.OpenClipboard()
        try:
            win32clipboard.EmptyClipboard()
            win32clipboard.SetClipboardText(expected, win32con.CF_UNICODETEXT)
        finally:
            win32clipboard.CloseClipboard()
        field.set_focus()
        keyboard.send_keys("^a^v")
        wait_until(8, 0.2, lambda: field.iface_value.CurrentValue == expected)

    def method(name):
        control(window, "RadioButton", name).set_focus()
        keyboard.send_keys("{SPACE}")

    def open_entry(pattern):
        row = saved_entry(window, pattern)
        row.wait("exists enabled", timeout=60, retry_interval=0.5)
        row.wrapper_object().invoke()

    def remove_entry(pattern):
        button(window, "Remove saved website").invoke()
        button(window, "Remove copy").invoke()
        text(window, re.escape("Removed the saved copy from this PC."), 30)
        if saved_entry(window, pattern).exists(timeout=1):
            raise RuntimeError("Removed fixture is still present")

    try:
        launch()
        enter("/guide/")
        button(window, "Preview page").invoke()
        text(window, f"(?s).*GUIDE_{token}.*", 120)
        button(window, "Discard preview").invoke()

        method("Linked pages")
        enter("/guide/")
        button(window, "Preview linked pages").invoke()
        text(window, re.escape("2 pages ready to save on this PC."), 120)
        button(window, "Save website").invoke()
        text(window, re.escape("Saved 2 pages for offline reading."), 45)
        receipt["linkedPagesSaved"] = 2

        method("Interactive page")
        enter("/interactive")
        button(window, "Open browser").invoke()
        live = desktop.window(class_name="Chrome_WidgetWin_1", title_re=f".*Cloak fixture live {token}.*")
        live.wait("visible", timeout=90, retry_interval=0.5)
        live.set_focus()
        button(live, "Reveal note").invoke()
        text(live, f"REVEALED_{token}", 60)
        window.set_focus()
        button(window, "Capture page").invoke()
        text(window, f"(?s).*REVEALED_{token}.*", 120)
        button(window, "Save website").invoke()
        text(window, re.escape("Saved 1 page for offline reading."), 45)
        if "POST /reveal" not in requests:
            raise RuntimeError("The interactive action did not reach the fixture")
        receipt["interactivePageSaved"] = True

        process.terminate()
        process.wait(timeout=20)
        server.shutdown()
        server.server_close()
        server = None
        with socket.socket() as probe:
            probe.settimeout(2)
            if probe.connect_ex(("127.0.0.1", port)) == 0:
                raise RuntimeError("The original website is still reachable")
        receipt["fixtureOfflineAtUtc"] = guest_check.utc_now()

        launch()
        guide_entry, live_entry = f"^Cloak fixture (guide|chapter) {token}.*", f"^Cloak fixture live {token}.*"
        open_entry(guide_entry)
        control(window, "ComboBox", "Page").set_focus()
        keyboard.send_keys("{HOME}")
        first = text(window, f"(?s).*(GUIDE|CHAPTER)_{token}.*", 45)
        other = "GUIDE" if f"CHAPTER_{token}" in first else "CHAPTER"
        keyboard.send_keys("{END}")
        text(window, f"(?s).*{other}_{token}.*", 45)
        window.capture_as_image().save(output / "offline-linked-page.png")
        remove_entry(guide_entry)

        open_entry(live_entry)
        text(window, f"(?s).*REVEALED_{token}.*", 45)
        window.capture_as_image().save(output / "offline-interactive-page.png")
        remove_entry(live_entry)
        receipt.update(offlinePagesRead=3, removedCopies=2, result="passed")
    except Exception as error:
        receipt["error"] = f"{type(error).__name__}: {error}"
        guest_check.capture_failure(window, output, "website-failure")
        raise
    finally:
        receipt["finishedAtUtc"] = guest_check.utc_now()
        (output / "installed-websites.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        if server is not None:
            server.shutdown()
            server.server_close()
        if process is not None and process.poll() is None:
            process.terminate()
            process.wait(timeout=20)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--proof", required=True, type=Path)
    args = parser.parse_args()
    args.proof.mkdir(parents=True, exist_ok=True)
    verify(args.exe.resolve(strict=True), args.proof.resolve())
