"""Compute a real answer using the shipped plugin and a QA-only Mesa software Vulkan device."""
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import winreg


def main(runtime, proof, mesa):
    env = os.environ.copy()
    env["PATH"] = str(mesa / "bin") + os.pathsep + env["PATH"]
    manifest = json.loads((mesa / "share/vulkan/icd.d/lvp_icd.x86_64.json").read_text())
    manifest["ICD"]["library_path"] = str(mesa / "bin/vulkan_lvp.dll")
    registered = proof / "qa-lavapipe-icd.json"
    registered.write_text(json.dumps(manifest))
    env["VK_DRIVER_FILES"] = str(registered)
    env["VK_ICD_FILENAMES"] = str(registered)
    env["VK_LOADER_DEBUG"] = "error,warn,driver"
    # A Windows loader can ignore driver environment overrides in elevated runner processes.
    # Register only on this disposable test runner. Production never installs an ICD.
    with winreg.CreateKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Khronos\Vulkan\Drivers") as drivers:
        winreg.SetValueEx(drivers, str(registered), 0, winreg.REG_DWORD, 0)
    # Supply the matching loader for this software driver when no Windows graphics driver ships one.
    shutil.copyfile(mesa / "bin/vulkan-1.dll", runtime / "vulkan-1.dll")
    inspect = subprocess.run([str(mesa / "bin/vulkaninfo.exe"), "--summary"], env=env,
                             capture_output=True, text=True, errors="replace", timeout=60)
    (proof / "vulkan-driver.txt").write_text(inspect.stdout + inspect.stderr, encoding="utf-8")
    env["GGML_BACKEND_PATH"] = str(runtime / "vulkan/ggml-vulkan.dll")
    env["GGML_VK_VISIBLE_DEVICES"] = "0"  # Force the normally excluded software device only in this child.
    server = str(runtime / "llama-server.exe")
    listed = subprocess.run([server, "--list-devices"], cwd=runtime, env=env,
                            capture_output=True, text=True, errors="replace", timeout=90)
    (proof / "vulkan-devices.txt").write_text(listed.stdout + listed.stderr, encoding="utf-8")
    listed.check_returncode()
    device = re.search(r"^\s*(Vulkan\d+):\s*(.*(?:llvmpipe|lavapipe).*)$", listed.stdout, re.I | re.M)
    if not device:
        raise RuntimeError(f"Mesa did not enumerate via the shipped plugin: {listed.stdout} {listed.stderr}")
    weights, = (proof / "models/smollm2-360m-instruct").glob("*.gguf")
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    args = [server, "--offline", "--no-webui", "--host", "127.0.0.1", "--port", str(port),
            "--model", str(weights), "--alias", "qa-vulkan", "--ctx-size", "512", "--parallel", "1",
            "--device", device[1], "--n-gpu-layers", "2", "--fit", "off", "--no-warmup"]
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    base = f"http://127.0.0.1:{port}"
    log = proof / "vulkan-inference.txt"
    with log.open("wb") as stream:
        proc = subprocess.Popen(args, cwd=runtime, env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 420
            while time.monotonic() < deadline:
                if proc.poll() is not None:
                    raise RuntimeError(f"Vulkan startup exited {proc.returncode}; see vulkan-inference.txt")
                try:
                    with http.open(base + "/health", timeout=2) as resp:
                        if resp.status == 200:
                            break
                except (urllib.error.URLError, TimeoutError):
                    pass
                time.sleep(0.5)
            else:
                raise TimeoutError("Vulkan startup timed out")
            body = {"model": "qa-vulkan", "messages": [{"role": "user", "content": "Name a fruit."}],
                    "temperature": 0, "max_tokens": 8}
            request = urllib.request.Request(base + "/v1/chat/completions", data=json.dumps(body).encode(),
                                             headers={"Content-Type": "application/json"})
            with http.open(request, timeout=180) as response:
                reply = json.load(response)
        finally:
            proc.kill()
            proc.wait()
    evidence = log.read_text(encoding="utf-8", errors="replace")
    offloaded = re.search(r"offloaded\s+([1-9][0-9]*)/([0-9]+) layers to GPU", evidence, re.I)
    if not offloaded or device[1] not in evidence or not reply["choices"][0]["message"]["content"].strip():
        raise RuntimeError("Missing positive layer offload, device, or completion evidence")
    result = {"device": device[2].strip(), "softwareDevice": True, "offloadedLayers": int(offloaded[1]),
              "modelLayers": int(offloaded[2]), "reply": reply["choices"][0]["message"]["content"],
              "completionTokens": reply["usage"]["completion_tokens"]}
    (proof / "software-vulkan.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print(result)


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
