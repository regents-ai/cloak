# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["pywinauto==0.6.9; sys_platform == 'win32'", "pillow==12.1.1; sys_platform == 'win32'"]
# ///
"""Click Start and Stop in the installed Windows app and record the guest reply."""

import argparse
import ctypes
import hashlib
import json
import os
import platform
import re
import subprocess
import time
from datetime import datetime, timezone
from pathlib import Path
from uuid import UUID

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


def button(window, name):
    from pywinauto.uia_defines import NoPatternInterfaceError

    control = window.child_window(
        control_type="Button",
        visible_only=False,
        predicate_func=lambda elem: elem.name == name,
    )
    control.wait("exists enabled", timeout=75, retry_interval=0.5)
    wrapper = control.wrapper_object()
    try:
        wrapper.iface_scroll_item.ScrollIntoView()
    except NoPatternInterfaceError:
        pass  # Keyboard focus also brings standard web buttons into view.
    wrapper.set_focus()
    return wrapper


def skip_tour(window, first_screen_button):
    """Skips the welcome tour, which opens with the first screen on the first launch only.

    Returns whether it was shown. While it is open, Windows sees its buttons and
    none of the screen behind it.
    """

    def named(name):
        return window.child_window(
            control_type="Button",
            visible_only=False,
            predicate_func=lambda elem: elem.name == name,
        )

    skip, behind = named("Skip"), named(first_screen_button)
    seen_behind = False
    deadline = time.monotonic() + 75
    while time.monotonic() < deadline:
        if skip.exists(timeout=0.3, retry_interval=0.1):
            button(window, "Skip").invoke()
            skip.wait_not("exists", timeout=30, retry_interval=0.5)
            return True
        if behind.exists(timeout=0.3, retry_interval=0.1):
            if seen_behind:
                return False
            # The tour opens a moment after the first screen: look once more.
            seen_behind = True
            time.sleep(1)
    raise RuntimeError("Cloak's first screen did not appear")


def status_text(window, pattern, timeout):
    # Scoped to the installed app. The live announcement may repeat the status label.
    matches = re.compile(pattern).fullmatch
    status = window.child_window(
        control_type="Text",
        visible_only=False,
        found_index=0,
        predicate_func=lambda elem: matches(elem.name),
    )
    status.wait("exists", timeout=timeout, retry_interval=0.5)
    return status.wrapper_object().element_info.name


def verify(executable, output):
    from pywinauto import Desktop
    from pywinauto.application import process_module
    from pywinauto.uia_defines import IUIA

    receipt = {
        "startedAtUtc": utc_now(),
        "installedExecutable": str(executable),
        "windowsVersion": platform.version(),
        "architecture": platform.machine(),
        "administratorToken": bool(ctypes.windll.shell32.IsUserAnAdmin()),
        "driver": "Windows UI Automation",
        "result": "failed",
    }
    process = None
    window = None
    try:
        receipt["executableSha256"] = sha256(executable)
        guest = executable.parent / "guest"
        receipt["guestDirectory"] = str(guest)
        receipt["kernelSha256"] = sha256(guest / "Image")
        receipt["initrdSha256"] = sha256(guest / "initrd.gz")

        # Open the accessibility client before WebView2 starts, including on cold installs.
        desktop = Desktop(backend="uia", allow_magic_lookup=False)
        IUIA().iuia.GetRootElement()
        process = subprocess.Popen(
            [str(executable)],
            cwd=executable.parent,
            env={
                **os.environ,
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": "--force-renderer-accessibility",
            },
        )
        receipt["processId"] = process.pid
        window = desktop.window(
            process=process.pid, class_name="Tauri Window", title="Regents Cloak"
        )
        window.wait("visible", timeout=75, retry_interval=0.5)
        window.set_focus()
        actual = Path(process_module(process.pid))
        receipt["runningExecutable"] = str(actual)
        if not executable.samefile(actual):
            raise RuntimeError(f"Cloak started from an unexpected path: {actual}")

        # verify-clean-install.ps1 refused a machine with Cloak data, so this is the first launch.
        receipt["welcomeTourShown"] = skip_tour(window, "Private Cloud")
        if not receipt["welcomeTourShown"]:
            raise RuntimeError("The welcome tour did not open on the first launch")
        button(window, "Private Cloud").invoke()
        stopped_pattern = "^" + re.escape(STOPPED) + "$"
        status_text(window, stopped_pattern, 60)
        start = button(window, "Start Sealed VM")
        receipt["startClickedAtUtc"] = utc_now()
        start.invoke()
        summary = status_text(window, RUNNING, 240)
        receipt["runningAtUtc"] = utc_now()
        receipt["bootSummary"] = summary
        receipt["runtimeId"] = str(UUID(RUNNING.fullmatch(summary).group(1)))
        stop = button(window, "Stop VM")
        window.capture_as_image().save(output / "running.png")
        stop.invoke()
        receipt["stopSummary"] = status_text(window, stopped_pattern, 60)
        button(window, "Start Sealed VM")
        window.capture_as_image().save(output / "stopped.png")
        receipt["finalState"] = "stopped"
        receipt["result"] = "passed"
    except Exception as error:
        receipt["error"] = f"{type(error).__name__}: {error}"
        if window is not None and window.exists(timeout=1):
            window.capture_as_image().save(output / "failure.png")
            controls = [
                f"{c.element_info.control_type}: {c.element_info.name}"
                for c in window.descendants()
            ]
            (output / "failure-screen.txt").write_text(
                "\n".join(controls), encoding="utf-8"
            )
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
