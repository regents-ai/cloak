# Dory 2.0 CPU preview

Cloak runs the [pinned NVIDIA BF16 GGUF](../../../reference/models.md#dory-20-4b-desktop-preview)
in text Chat. This is development work. An installed build must still be qualified on each host.

## One turn

1. Choose the official model in Local or import a local GGUF. A renamed file has the same
   architecture and digest. The storage layer opens a regular file and passes the handle to Rust.
2. Chat snapshots 1–4 loops for that message. Two is the default. Changing the saved choice
   during a reply affects the next message. Reasoning effort has a separate budget.
3. The service runs one inference task at a time per process, with space for two waiting tasks.
   Only the running task reserves memory. It releases the reservation when the worker exits.
4. The loader checks the bytes in its owned buffer before interpreting them. A path replacement
   cannot replace those bytes during generation. There is no shared prompt or prefix cache.
5. A turn visits 28 fixed layers plus 24 per loop. Every pass has independent attention,
   convolution and recurrent state. The text decoder withholds hidden reasoning.
   Stop closes the stream and lets the worker release its memory before another turn starts.

The 4,096-token limit includes the template, history, private reasoning and reply.
Long conversations may need a new chat. The engine does not drop older turns, reduce the
loop count or switch providers to fit. It supports no vision, tools, speculative decoding or
other quantizations. Inference uses no local server or subprocess. A user-initiated download
is a separate network operation.

## Memory

The file occupies 8,243,634,912 bytes. The following estimates use one CPU job, the full
desktop context, F32 attention state, 256 MiB of scratch space and 192 MiB for the tokenizer.
The free-memory column includes another 2 GiB of headroom. The app also accounts for its OS
reserve and other active work through the existing desktop memory budget.

| Loops | Layer visits per token | Attention | Recurrent state | Free memory estimate |
| --- | --- | --- | --- | --- |
| 1 | 52 | 192 MiB | 20.2 MiB | 10.33 GiB |
| 2 | 76 | 288 MiB | 29.9 MiB | 10.43 GiB |
| 3 | 100 | 384 MiB | 39.6 MiB | 10.53 GiB |
| 4 | 124 | 480 MiB | 49.3 MiB | 10.64 GiB |

The loader checks remaining memory before allocating, at intervals while reading, before
decoding and during inference. Other programs can allocate between checks. These estimates
are not an OS memory limit. Temporary buffers are cleared where practical. The OS may retain
pages in swap or diagnostic data.

## Small, offline checks

From the desktop workspace, use the pinned toolchain and cached crates. Leave
`CLOAK_DORY_GGUF` unset. None of these commands downloads or opens the official weights.
Run each command separately on a host with room for compilation.

```sh
cargo +1.100.1 test --offline --locked -j 1 -p cloak-dory --features fixture-pilot -- --test-threads=1
cargo +1.100.1 test --offline --locked -j 1 -p cloak-desktop-service --features fixture-pilot --test dory_selection -- --test-threads=1
cargo +1.100.1 test --offline --locked -j 1 -p cloak-desktop --features fixture-pilot --test dory_chat -- --test-threads=1
```

The 14,080-byte miniature graph uses nonzero weights. Its independent F64 calculation and
frozen values check logits with absolute tolerance 0.00002 and relative tolerance 0.0002.
This demonstrates loop behavior on the fixture. Official-weight numerical agreement
still needs trusted, versioned reference logits for each loop count.

To check the refusal path, use an isolated, memory-limited Linux environment. Point
`CLOAK_DORY_SPARSE` at a sparse file of exactly 8,243,634,912 bytes and select only
`dory_rejects_low_memory_before_reading_weights` from the `dory` target with `--ignored`.
The test must see a capacity error before the first chunk. It cancels at that boundary
even if memory is available.

## Opt-in qualification

Use a dedicated, idle host with sufficient free physical memory for the model **and**
the rest of the system. Do not run these during other heavy work or on a memory-constrained
desktop. Use an isolated profile. Disable network egress and collect the operating system’s
peak memory, file handles and network observations. The official model is never fetched
by these checks. Point `CLOAK_DORY_GGUF` at an existing verified file **for one command only**.

Run one target at a time from the desktop workspace. Use `cargo +1.100.1 test --offline
--locked --release -j 1 -p <package> --features fixture-pilot --test <target> -- --ignored
--test-threads=1 --nocapture`.

| Package | Target | Evidence |
| --- | --- | --- |
| `cloak-dory` | `dory_format` | Token IDs, roles, Unicode and rejection of invalid inputs |
| `cloak-dory` | `dory_official` | Same fixed token sequence, streamed replies, Stop and a fresh turn for all four settings |
| `cloak-desktop-service` | `dory_real_gguf` | Isolated import, service routing, observed token use, cancellation and cleanup |

For a native display, the optional `dory_window` example in `cloak-desktop` requires
`fixture-pilot` and the same explicit weight path. The window and service exercises
check the four-loop memory estimate before setting up a profile or importing the file.
Each actual load checks again. The window can use more than 8 GiB of resident memory.
For ordinary UI work use `dory_chat` with no model. Run the full exercise separately
on an idle machine, then verify a model switch, restart and reload. Report this independently from
the lightweight GPUI keyboard check. Preserve pass, failure and skip counts and keep machine
paths, prompts, answers and weights out of shared artifacts.
