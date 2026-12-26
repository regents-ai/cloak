# Long-context tests

Use this developer tool to compare synthetic inference trials on one machine. The viewer never reads a chat,
starts a model, signs a receipt or shares a result. A saved benchmark from **Local → Benchmarks**
uses a different format and cannot be imported here.

## Try the example

From the repository root, use a debug build with the optional `hkv-lab` feature. These commands work
without a model, network access, a Cloak account or a running app. Set `CARGO_TARGET_DIR` if you use
a shared build directory.

```sh
cargo +1.100.1 build --manifest-path core/Cargo.toml --locked -p cloak-cli --features hkv-lab
cli="${CARGO_TARGET_DIR:-core/target}/debug/cloak"
report=tests/hkv/fixtures/fixture-only.ndjson
"$cli" hkv-lab plan --profile paired --json
"$cli" hkv-lab validate --file "$report" --json
"$cli" hkv-lab compare --file "$report" --json
```

The example has **one fictional pair and one skipped trial**. It illustrates a tradeoff. The second
worker tree uses 6 GiB at peak instead of 8 GiB, while generation slows from 50 to 40 tokens per
second. The skip contributes no samples. No hardware was measured.

- Exit 0 means the report is valid. A fictional result says `fixture_only`.
- Exit 2 means the request or data is invalid. Diagnostics identify a field and a one-based row
  number when available. Zero means the problem applies to the file or command.
- Exit 3 means `--require-hardware` found no corroborated comparable trials.
- Exit 4 means an input or output could not be accessed.

## Read a comparison

Select one [plan](../tests/hkv/contracts/hkv-plan-v1.json) profile from `smoke`, `paired`,
`resume`, `capacity` and `stress`. This prints parameters only. The [trial format](../tests/hkv/contracts/hkv-trial-v1.schema.json)
requires one complete JSON object on each line, with no additional fields. Use a local regular file,
at most 32 KiB per line, 16 MiB per report and 8,192 trials. Keep each campaign and size together.
Use a new group for each independent run. Never add prompts, completions, file names or identifiers
from a personal session.

The importer checks the runtime types and field lists, rejects duplicate keys and compares only
declared treatments. Each range gives the sample count, median, minimum and maximum. Timing uses
microseconds. Memory and disk measurements use bytes. An unavailable measurement is omitted
from the range and counted in `missing_metrics`. A reported zero is a measured zero.

- `arms` shows the available observations per treatment and per workload.
- `pairs` compares like-for-like trials. Generation speed uses the intervals between tokens.
  A positive memory reduction saves memory. A positive decode regression means slower output.
- `exclusions` explains missing pairs and incomplete evidence. A wrong answer is scored separately
  from a worker failure. Work that never started is counted by its reason.
- An optional `--evidence FILE` supplies the run record explicitly. The importer never opens a path
  found in the report. A matching record corroborates the measurements but cannot prove who made them.

Only a complete campaign can merit review. One self-reported run cannot establish suitability for
other machines. None of these commands change app settings, raise context limits, enable disk-backed
chat or publish results. Build without the feature to omit the commands. Release builds omit them
even if the feature is selected.

## Open a report in Cloak

Build a development app with `cargo +1.100.1 build --locked --manifest-path desktop/Cargo.toml -p cloak-desktop --features hkv-lab`.
In an unlocked disposable profile choose **Local → Benchmarks → Long-context tests → Open local report**.
Select the bundled `fixture-only.ndjson` or a trial report. Use **Next** to inspect each baseline or
unmatched group. **Details** shows identifiers and reasons for exclusions. The comparison uses
medians over matched observations. Individual panels summarize all completed trials for that arm.
The lab reads only the selected file. Closing the report, leaving Benchmarks or locking Cloak clears it.

## Run an isolated example

The external supervisor runs on Python 3.12. It is separate from the desktop package. The mock
worker uses only the standard library. With Python 3.12 and uv already installed, choose an unused
output path for each invocation.

```sh
uv run --offline --frozen --project scripts/hkv_lab python -B scripts/hkv_lab/run.py \
  --mock --output ./hkv-example
"$cli" hkv-lab compare --file ./hkv-example/smoke-4096.ndjson --json
```

Add `--profile resume --target 131072` to exercise reopening after a worker restart. On macOS,
`--check-sandbox` also applies the worker sandbox to this example. Even a complete mock run
contains fictional data. Scheduled trials without prerequisites record reasons for skipping.

## Run the optional MLX experiment

Use an idle Apple Silicon Mac. The optional `mlx` extra locks
[HorizonKV 0.2.1](https://github.com/ashhart/HKV/tree/d710a7cc35360f8bf12a35a313c41e9d834de11a)
and MLX-LM to the revisions in [the lockfile](../scripts/hkv_lab/uv.lock).
Prepare the developer environment separately with `uv sync --project scripts/hkv_lab --locked --extra mlx`.
No model weights are supplied or downloaded. Use only an independently
verified, read-only copy of `mlx-community/Qwen4-35B-A3B-4bit-text`. Place its lock **outside**
the model directory. The JSON object must contain exactly these fields.

- `model` is that exact identifier.
- `revision` is the full 40-character lowercase hexadecimal upstream revision.
- `files` lists every artifact once. Each object has a flat relative `path`, integer `bytes` and
  lowercase `sha256`. Include weights, indexes, config, tokenizer and the chat template.
  Links, executable model code, unlisted files and changes to the files are rejected.

Set device-specific ceilings for working memory and temporary disk space, both in GiB.
Start with the small smoke experiment. A report directory must be new.

```sh
uv run --frozen --offline --project scripts/hkv_lab --extra mlx python -B scripts/hkv_lab/run.py \
  --profile smoke --model-root "$HKV_MODEL_ROOT" --model-lock "$HKV_MODEL_LOCK" \
  --ram-gib "$HKV_RAM_GIB" --disk-gib "$HKV_DISK_GIB" --output "$HKV_OUTPUT"
```

The supervisor generates synthetic inputs. It checks the sandbox before loading weights, then
watches the worker, disk use, memory pressure and time. Each worker can write only into its own
temporary trial directory. The supervisor removes that directory after the trial, including
unencrypted synthetic cache files. An interrupted cleanup is retried on the next launch for
identified abandoned trials. Reports and their evidence files remain in the chosen directory.
Use `--evidence` with the matching comparison to inspect corroborated runs. A report alone
does not establish readiness. Windows, Linux and Intel Macs can run the example and read reports.

The two attention measurements are separate. Add `hot_kv_bytes` and `decode_kv_bytes` once to
get the active attention cache. Total process memory also includes model weights and other state.
Cold blocks take more disk space as the context grows. A resume trial verifies the metadata,
saved arrays and each layer’s data, index and super-box files before reopening the snapshot.
Use fresh trials for this revision. Reports from an older engine cannot qualify a new run.

Keep the million-token stress run opt-in. Four simultaneous decoders are unsupported by the
pinned single-batch adapter. A session switch measures serial work. This experiment never
connects to an installed chat worker or changes the defaults for a model.
