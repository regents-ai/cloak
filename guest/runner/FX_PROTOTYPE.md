# Experimental `vercel-labs/fx` Guest Runner Prototype

Replaces `Node.js 24.22.2` + `Pi 1.3.0` + `sol-pi` inside Cloak's sealed Linux arm64 microVM with the statically-linked `vercel-labs/fx` (`v0.0.18`, Apache-2.0) Zig binary (`4.9 MB` compressed / `7.1 MB` binary).

## Pinned Binary (`v0.0.18`)
- URL: `https://github.com/vercel-labs/fx/releases/download/v0.0.18/fx-linux-aarch64.tar.gz`
- Verified via `fx-linux-aarch64.tar.gz.sha256`

## Measured Results (Linux arm64, `cloak-guest-build` + mock `127.0.0.1:8742/v1`)
- `initrd.gz` (compressed): `121.45 MiB` -> `76.16 MiB` (`-45.29 MiB` / `-37.3%`)
- Uncompressed initramfs (guest tmpfs RAM): `284.86 MiB` -> `149.20 MiB` (`-135.65 MiB` / `-47.6%`)
- Total VM runtime (`Image + initrd.gz`): `157.37 MiB` -> `112.08 MiB` (`-45.29 MiB` / `-28.8%`)
- `--version` cold start (median, n=10): `106.6 ms` (`106.2 MiB` RSS) -> `0.3 ms` (`8.5 MiB` RSS)
- Single-turn JSON (median, n=5): `168.8 ms` (`112.2 MiB` RSS) -> `4.1 ms` (`8.6 MiB` RSS)
- Tool-calling turn (`bash`/`shell`, median, n=5): `187.6 ms` (`115.5 MiB` RSS) -> `17.5 ms` (`13.4 MiB` RSS)
- `torsocks` child shell env: `LD_PRELOAD=libtorsocks.so` and `ALL_PROXY=socks5h://127.0.0.1:9050` preserved.

## Known Trade-offs (v0.0.18)
1. Live per-step streaming: `v0.0.18` `fx ask --json` emits all `tool_calls` at task end (live `--stream-events` landed on `fx` `main` post-`v0.0.18`, and `fx acp` in `v0.0.18` still checks Vercel's model catalog instead of custom `providers`).
2. Static binary & `torsocks`: `LD_PRELOAD` does not intercept `fx`'s own static Zig syscalls (so built-in `web_fetch` won't use `torsocks`, though Cloak's NIC-less VM fails closed and child `curl`/`bash` still inherit `libtorsocks.so`).
3. Admission-time guard & `sol-pi`: Cloak's TypeScript `cloak-session-guard.ts` and `NVlabs/SoL-Pi` extensions are Pi-specific and would need native equivalents (or hooks) before promoting to `main`.
