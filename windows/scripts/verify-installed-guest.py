# /// script
# requires-python = ">=3.11"
# dependencies = ["playwright==1.58.0"]
# ///
"""Click Start and Stop in the installed Windows app and record the guest reply."""

import argparse
import ctypes
import hashlib
import json
import os
import platform
import re
import socket
import subprocess
import time
from datetime import datetime, timezone
from pathlib import Path
from urllib.error import URLError
from urllib.parse import parse_qs, urlsplit
from urllib.request import urlopen
from uuid import UUID

from playwright.sync_api import Error as PlaywrightError
from playwright.sync_api import expect, sync_playwright

RUNNING = re.compile(
    r"^Linux guest running \(Hyper-V runtime ID ([0-9a-fA-F-]{36})\): "
    r"cloak-sender returned TURN on port 8020\.$"
)
STOPPED = "Hyper-V MicroVM stopped (ready to start)"


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def is_main_window(url):
    parts = urlsplit(url)
    return parts.hostname == "tauri.localhost" and "window" not in parse_qs(parts.query)


def running_executable(pid):
    query = (
        "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); "
        f"(Get-Process -Id {pid} -ErrorAction Stop).Path"
    )
    result = subprocess.run(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", query],
        capture_output=True,
        check=True,
        encoding="utf-8",
        timeout=20,
    )
    return Path(result.stdout.strip())


def record_startup_diagnostics(process, output, receipt):
    # Query Windows before closing the app. The helper itself has no visible window.
    query = r"""
$ErrorActionPreference = 'Stop'
$file = Join-Path $env:CLOAK_PROOF_DIRECTORY 'startup-diagnostics.json'
$details = [ordered]@{ processTree = @(); webview2Versions = @{}; windows = @() }
function Save-Diagnostics {
    $details | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $file -Encoding UTF8
}
$runtime = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
foreach ($key in "HKCU:\Software\$runtime", "HKLM:\Software\WOW6432Node\$runtime") {
    $details.webview2Versions[$key] = Get-ItemPropertyValue -LiteralPath $key -Name pv -ErrorAction SilentlyContinue
}
$fields = 'ProcessId','ParentProcessId','Name','ExecutablePath','SessionId'
$all = Get-CimInstance Win32_Process -Property $fields
$ids = @([uint32]$env:CLOAK_PROOF_PID)
for ($i = 0; $i -lt $ids.Count; $i++) {
    $ids += @($all | Where-Object { $_.ParentProcessId -eq $ids[$i] -and $_.ProcessId -notin $ids } | ForEach-Object ProcessId)
}
$details.processTree = @($all | Where-Object { $_.ProcessId -in $ids } | Select-Object -Property $fields)
Save-Diagnostics

Add-Type -AssemblyName UIAutomationClient
Add-Type -Namespace CloakProof -Name Native -MemberDefinition @'
    [System.Runtime.InteropServices.DllImport("user32.dll")]
    public static extern System.IntPtr GetForegroundWindow();
'@
$foreground = [CloakProof.Native]::GetForegroundWindow().ToInt64()
$root = [System.Windows.Automation.AutomationElement]::RootElement
$condition = [System.Windows.Automation.Condition]::TrueCondition
$windows = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $condition)
foreach ($window in $windows) {
    $w = $window.Current
    if ($w.ProcessId -notin $ids -and $w.Name -notmatch 'Regents Cloak|regents-cloak|WebView2') { continue }
    $entry = [ordered]@{
        processId = $w.ProcessId; handle = $w.NativeWindowHandle; class = $w.ClassName
        title = $w.Name; foreground = $w.NativeWindowHandle -eq $foreground; controls = @()
    }
    $details.windows += $entry
    Save-Diagnostics
    foreach ($child in $window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition)) {
        $control = $child.Current
        if ($control.ControlType.ProgrammaticName -in 'ControlType.Text','ControlType.Button','ControlType.Hyperlink') {
            $entry.controls += @{ type = $control.ControlType.ProgrammaticName; text = $control.Name }
        }
    }
    Save-Diagnostics
    if ($entry.foreground) {
        Add-Type -AssemblyName System.Drawing
        $rect = $w.BoundingRectangle
        if ($rect.Width -gt 0 -and $rect.Height -gt 0) {
            $bitmap = [Drawing.Bitmap]::new([int]$rect.Width, [int]$rect.Height)
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.CopyFromScreen([int]$rect.Left, [int]$rect.Top, 0, 0, $bitmap.Size)
                $bitmap.Save((Join-Path $env:CLOAK_PROOF_DIRECTORY 'startup-foreground.png'), [Drawing.Imaging.ImageFormat]::Png)
            } finally {
                $graphics.Dispose()
                $bitmap.Dispose()
            }
        }
    }
}
"""
    try:
        result = subprocess.run(
            ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", query],
            env={
                **os.environ,
                "CLOAK_PROOF_PID": str(process.pid),
                "CLOAK_PROOF_DIRECTORY": str(output),
            },
            capture_output=True,
            text=True,
            errors="replace",
            timeout=30,
            creationflags=subprocess.CREATE_NO_WINDOW,
            check=False,
        )
        if result.returncode:
            receipt["startupDiagnosticsError"] = result.stderr.strip()
    except (OSError, subprocess.TimeoutExpired) as error:
        receipt["startupDiagnosticsError"] = type(error).__name__


def wait_for_main_webview(endpoint, process, receipt):
    deadline = time.monotonic() + 75
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(
                f"Installed Cloak exited during startup ({process.returncode})"
            )
        try:
            with urlopen(f"{endpoint}/json/list", timeout=2) as response:
                targets = json.load(response)
            observed = receipt.setdefault("webviewDebugTargets", [])
            for target in targets:
                info = {"type": target["type"], "url": target["url"]}
                if info not in observed:
                    observed.append(info)
            if any(t["type"] == "page" and is_main_window(t["url"]) for t in targets):
                return
        except (URLError, TimeoutError, ConnectionError):
            pass  # WebView2 starts after the native app.
        time.sleep(0.25)
    raise TimeoutError(
        "Installed Cloak did not open its main WebView2 window in 75 seconds"
    )


def verify(executable, output):
    # Only this app process inherits the WebView2 automation endpoint.
    with socket.socket() as port_probe:
        port_probe.bind(("127.0.0.1", 0))
        port = port_probe.getsockname()[1]
    endpoint = f"http://127.0.0.1:{port}"
    app_env = {
        **os.environ,
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": (
            f"--remote-debugging-address=127.0.0.1 --remote-debugging-port={port}"
        ),
    }
    receipt = {
        "startedAtUtc": utc_now(),
        "installedExecutable": str(executable),
        "windowsVersion": platform.version(),
        "architecture": platform.machine(),
        "administratorToken": bool(ctypes.windll.shell32.IsUserAnAdmin()),
        "result": "failed",
    }
    process = None
    try:
        receipt["executableSha256"] = sha256(executable)
        guest = executable.parent / "guest"
        receipt["guestDirectory"] = str(guest)
        receipt["kernelSha256"] = sha256(guest / "Image")
        receipt["initrdSha256"] = sha256(guest / "initrd.gz")
        process = subprocess.Popen(
            [str(executable)], cwd=executable.parent, env=app_env
        )
        receipt["processId"] = process.pid
        try:
            wait_for_main_webview(endpoint, process, receipt)
        except (OSError, RuntimeError, ValueError):
            record_startup_diagnostics(process, output, receipt)
            raise
        actual = running_executable(process.pid)
        receipt["runningExecutable"] = str(actual)
        if not executable.samefile(actual):
            raise RuntimeError(f"Cloak started from an unexpected path: {actual}")
        with sync_playwright() as playwright:
            browser = playwright.chromium.connect_over_cdp(endpoint)
            page = next(
                p for c in browser.contexts for p in c.pages if is_main_window(p.url)
            )
            receipt["webviewUrl"] = page.url
            main = page.get_by_role("main")
            start = main.get_by_role("button", name="Start Sealed VM", exact=True)
            stop = main.get_by_role("button", name="Stop VM", exact=True)
            stopped = main.get_by_text(STOPPED, exact=True)
            try:
                nav = page.get_by_role("navigation", name="Cloak sections")
                nav.get_by_role("button", name="Private Cloud", exact=True).click(
                    timeout=60_000
                )
                expect(stopped).to_be_visible(timeout=60_000)
                expect(start).to_be_enabled()
                receipt["startClickedAtUtc"] = utc_now()
                start.click()
                running = main.locator("p").filter(has_text=RUNNING)
                expect(running).to_be_visible(timeout=240_000)
                summary = running.inner_text()
                receipt["runningAtUtc"] = utc_now()
                receipt["bootSummary"] = summary
                receipt["runtimeId"] = str(UUID(RUNNING.fullmatch(summary).group(1)))
                expect(stop).to_be_enabled()
                stop.scroll_into_view_if_needed()
                page.screenshot(path=output / "running.png")
                stop.click()
                expect(stopped).to_be_visible(timeout=60_000)
                expect(start).to_be_enabled()
                receipt["stopSummary"] = stopped.inner_text()
                receipt["finalState"] = "stopped"
                start.scroll_into_view_if_needed()
                page.screenshot(path=output / "stopped.png")
                receipt["result"] = "passed"
            except Exception as error:
                # Keep the visible app state available when a runner fails the check.
                try:
                    if not page.is_closed():
                        page.screenshot(path=output / "failure.png", timeout=5000)
                        (output / "failure-screen.txt").write_text(
                            main.inner_text(timeout=5000), encoding="utf-8"
                        )
                    if stop.is_visible() and stop.is_enabled():
                        stop.click(timeout=5000)
                        expect(stopped).to_be_visible(timeout=60_000)
                except (OSError, PlaywrightError, AssertionError) as diagnostic_error:
                    error.add_note(
                        f"Additional failure recording the app state: {diagnostic_error}"
                    )
                raise
    except Exception as error:
        receipt["error"] = str(error)
        raise
    finally:
        receipt["finishedAtUtc"] = utc_now()
        (output / "installed-boot-receipt.json").write_text(
            json.dumps(receipt, indent=2) + "\n", encoding="utf-8"
        )
        if process is not None and process.poll() is None:
            process.terminate()
            process.wait(timeout=15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("installed_executable", type=Path)
    parser.add_argument("proof_directory", type=Path)
    args = parser.parse_args()
    args.proof_directory.mkdir(parents=True, exist_ok=True)
    verify(
        args.installed_executable.resolve(strict=True), args.proof_directory.resolve()
    )
