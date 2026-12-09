# /// script
# requires-python = ">=3.11,<3.14"
# dependencies = ["pywinauto==0.6.9; sys_platform == 'win32'", "pillow==12.1.1; sys_platform == 'win32'"]
# ///
"""Click Start and Stop in the installed Windows app and record the guest reply."""
import argparse, ctypes, hashlib, json, os, platform, re, subprocess, time
from datetime import datetime, timezone
from pathlib import Path

RUNNING = "The Sealed VM is running."
STOPPED = "The Sealed VM is stopped."


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def control(window, kind, name, timeout=60):
    target = window.child_window(control_type=kind, visible_only=False, predicate_func=lambda elem: elem.name == name)
    target.wait("exists enabled", timeout=timeout, retry_interval=0.5)
    return target.wrapper_object()


def button(window, name):
    from pywinauto.uia_defines import NoPatternInterfaceError
    wrapper = control(window, "Button", name, timeout=75)
    try:
        wrapper.iface_scroll_item.ScrollIntoView()
    except NoPatternInterfaceError:
        pass
    wrapper.set_focus()
    return wrapper


def skip_tour(window, first_screen_button):
    """Skips the welcome tour (first launch only) and returns whether it was shown."""
    named = lambda name: window.child_window(control_type="Button", visible_only=False, predicate_func=lambda elem: elem.name == name)
    close_btn, skip_btn, behind, seen_behind, deadline = named("Close welcome"), named("Skip"), named(first_screen_button), False, time.monotonic() + 75
    while time.monotonic() < deadline:
        for dismiss_name, dismiss_ctrl in (("Close welcome", close_btn), ("Skip", skip_btn)):
            if dismiss_ctrl.exists(timeout=0.2, retry_interval=0.1):
                button(window, dismiss_name).invoke()
                dismiss_ctrl.wait_not("exists", timeout=30, retry_interval=0.5)
                return True
        if behind.exists(timeout=0.3, retry_interval=0.1):
            if seen_behind:
                return False
            seen_behind = True
            time.sleep(1)
    raise RuntimeError("Cloak's first screen did not appear")


def open_cloud_provider(window, name, ready_pattern):
    """Opens a Cloud AI provider from the grouped provider dropdown."""
    from pywinauto import keyboard
    picker = control(window, "ComboBox", "Cloud AI provider", timeout=60)
    picker.set_focus()
    for step in ("select", "down", "expand"):
        try:
            if step == "select":
                picker.select(name)
            elif step == "down":
                picker.set_focus()
                keyboard.send_keys("{DOWN}")
            else:
                picker.set_focus()
                keyboard.send_keys("%{DOWN}")
                try:
                    control(window, "ListItem", name, timeout=5).invoke()
                except Exception:
                    keyboard.send_keys("{DOWN}{ENTER}")
        except Exception:
            pass
        try:
            status_text(window, ready_pattern, 4)
            return
        except Exception:
            continue


def status_text(window, pattern, timeout):
    matches = re.compile(pattern).fullmatch
    status = window.child_window(control_type="Text", visible_only=False, found_index=0, predicate_func=lambda elem: matches(elem.name))
    status.wait("exists", timeout=timeout, retry_interval=0.5)
    return status.wrapper_object().element_info.name


def launch_installed(desktop, executable):
    from pywinauto.application import process_module
    process = subprocess.Popen(
        [str(executable)], cwd=executable.parent,
        env={**os.environ, "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": "--force-renderer-accessibility"},
    )
    window = desktop.window(process=process.pid, class_name="Tauri Window", title="Regents Cloak")
    window.wait("visible", timeout=75, retry_interval=0.5)
    window.set_focus()
    actual = Path(process_module(process.pid))
    if not executable.samefile(actual):
        raise RuntimeError(f"Cloak started from an unexpected path: {actual}")
    return process, window, actual


def capture_failure(window, output, prefix):
    if window is not None and window.exists(timeout=1):
        window.capture_as_image().save(output / f"{prefix}.png")
        controls = [f"{c.element_info.control_type}: {c.element_info.name}" for c in window.descendants()]
        (output / f"{prefix}-screen.txt").write_text("\n".join(controls), encoding="utf-8")


def verify(executable, output):
    from pywinauto import Desktop
    from pywinauto.uia_defines import IUIA

    receipt = {
        "startedAtUtc": utc_now(), "installedExecutable": str(executable), "windowsVersion": platform.version(),
        "architecture": platform.machine(), "administratorToken": bool(ctypes.windll.shell32.IsUserAnAdmin()),
        "driver": "Windows UI Automation", "result": "failed",
    }
    process = window = None
    try:
        guest = executable.parent / "guest"
        receipt.update(executableSha256=sha256(executable), guestDirectory=str(guest),
                       kernelSha256=sha256(guest / "Image"), initrdSha256=sha256(guest / "initrd.gz"))
        desktop = Desktop(backend="uia", allow_magic_lookup=False)
        IUIA().iuia.GetRootElement()
        process, window, actual = launch_installed(desktop, executable)
        receipt.update(processId=process.pid, runningExecutable=str(actual))

        receipt["welcomeTourShown"] = skip_tour(window, "Cloud AI")
        if not receipt["welcomeTourShown"]:
            raise RuntimeError("The welcome tour did not open on the first launch")
        button(window, "Cloud AI").invoke()
        stopped_pattern = re.escape(STOPPED)
        open_cloud_provider(window, "Anon Inference", stopped_pattern)
        status_text(window, stopped_pattern, 60)
        start = button(window, "Start Sealed VM")
        receipt["startClickedAtUtc"] = utc_now()
        start.invoke()
        receipt["bootSummary"] = status_text(window, r"The Sealed VM is running(?:\.| \(.*\)\.)", 240)
        receipt["runningAtUtc"] = utc_now()
        stop = button(window, "Stop VM")
        window.capture_as_image().save(output / "running.png")
        stop.invoke()
        receipt["stopSummary"] = status_text(window, stopped_pattern, 60)
        button(window, "Start Sealed VM")
        window.capture_as_image().save(output / "stopped.png")
        receipt.update(finalState="stopped", result="passed")
    except Exception as error:
        receipt["error"] = f"{type(error).__name__}: {error}"
        capture_failure(window, output, "failure")
        raise
    finally:
        receipt["finishedAtUtc"] = utc_now()
        (output / "installed-boot-receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        if process is not None and process.poll() is None:
            process.terminate()
            process.wait(timeout=15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("installed_executable", type=Path)
    parser.add_argument("proof_directory", type=Path)
    args = parser.parse_args()
    args.proof_directory.mkdir(parents=True, exist_ok=True)
    verify(args.installed_executable.resolve(strict=True), args.proof_directory.resolve())
