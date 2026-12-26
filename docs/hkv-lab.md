# Long-context tests

Use this developer tool to compare synthetic inference trials on one machine. It never reads a chat,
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
