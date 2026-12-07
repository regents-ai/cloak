import { copyFile, mkdir } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const source = new URL("../../guest/build/amd64/", import.meta.url);
const destination = new URL("../src-tauri/target/installer-guest/", import.meta.url);

await mkdir(destination, { recursive: true });
for (const name of ["Image", "initrd.gz"]) {
  await copyFile(new URL(name, source), new URL(name, destination));
}

execFileSync("uv", ["run", "--python", "3.13",
  fileURLToPath(new URL("../../web-tools/build.py", import.meta.url)),
  fileURLToPath(new URL("../src-tauri/target/web-tools", import.meta.url)),
], { stdio: "inherit" });

execFileSync("uv", ["run", "--python", "3.13",
  fileURLToPath(new URL("./stage-llama.py", import.meta.url)),
  fileURLToPath(new URL("../src-tauri/target/llama-runtime", import.meta.url)),
], { stdio: "inherit" });

const workspaceAgent = new URL("../src-tauri/target/workspace-agent/", import.meta.url);
execFileSync("uv", ["run", "--python", "3.13",
  fileURLToPath(new URL("../workspace-agent/build.py", import.meta.url)),
  fileURLToPath(workspaceAgent),
], { stdio: "inherit" });

const near = new URL("../../guest/near/", import.meta.url);
const nearTarget = new URL("../src-tauri/target/near-build/", import.meta.url);
execFileSync("cargo", ["build", "--release", "--locked", "--target-dir", fileURLToPath(nearTarget)],
  { cwd: fileURLToPath(near), stdio: "inherit" });
const binaries = new URL("../src-tauri/target/cloud-binaries/", import.meta.url);
await mkdir(binaries, { recursive: true });
await copyFile(new URL("release/cloak-near.exe", nearTarget), new URL("cloak-near.exe", binaries));

// The sender for Boundless and Venice chats paid from this PC's wallet.
const sender = new URL("../../guest/sender/", import.meta.url);
const senderTarget = new URL("../src-tauri/target/sender-build/", import.meta.url);
execFileSync("cargo", ["build", "--release", "--locked", "--target-dir", fileURLToPath(senderTarget)],
  { cwd: fileURLToPath(sender), stdio: "inherit" });
await copyFile(new URL("release/cloak-sender.exe", senderTarget), new URL("cloak-sender.exe", binaries));

// Tor, which the Sealed VM, zkAPI and every chat sent over Tor go through.
execFileSync("uv", ["run", "--python", "3.13",
  fileURLToPath(new URL("./stage-tor.py", import.meta.url)),
  fileURLToPath(binaries),
], { stdio: "inherit" });

// The iOS Companion handoff server (`cloak-handoff.exe`), pinned alongside Tor/NEAR/Sender.
const handoffArch = { x64: "amd64", x86_64: "amd64", arm64: "arm64", aarch64: "arm64" }[
  process.env.TAURI_ENV_ARCH || process.arch
];
if (!handoffArch) {
  throw new Error(`Unsupported Windows architecture for cloak-handoff: ${process.env.TAURI_ENV_ARCH || process.arch}`);
}
execFileSync(
  "go",
  ["build", "-trimpath", "-o", fileURLToPath(new URL("cloak-handoff.exe", binaries)), "."],
  {
    cwd: fileURLToPath(new URL("../../handoff/", import.meta.url)),
    env: { ...process.env, CGO_ENABLED: "0", GOOS: "windows", GOARCH: handoffArch },
    stdio: "inherit",
  },
);

// The `cloak` command, which reaches the running app over its control channel. It gets a
// folder of its own, the one the installers put on PATH, so no helper is on PATH with it.
const core = new URL("../../core/", import.meta.url);
const cliTarget = new URL("../src-tauri/target/cli-build/", import.meta.url);
execFileSync("cargo", ["build", "--release", "--locked", "--package", "cloak-cli", "--target-dir", fileURLToPath(cliTarget)],
  { cwd: fileURLToPath(core), stdio: "inherit" });
const cli = new URL("../src-tauri/target/cloak-cli/", import.meta.url);
await mkdir(cli, { recursive: true });
await copyFile(new URL("release/cloak.exe", cliTarget), new URL("cloak.exe", cli));
