#!/bin/bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
work=$1
src=$(mktemp -d)
mkdir -p "$src/Sources/Baseline"
cp -R "$repo/app/Sources/CloakControl" "$repo/app/Sources/CloakChat" "$repo/host/Sources/CloakHost" "$src/Sources/"
cp "$here/Baseline.swift" "$src/Sources/Baseline/Run.swift"
cat > "$src/Package.swift" <<'SWIFT'
// swift-tools-version: 6.2
import PackageDescription
let package=Package(name:"Benchmark",platforms:[.macOS("26.0")],targets:[
  .target(name:"CloakControl"), .target(name:"CloakHost"),
  .target(name:"CloakChat",dependencies:["CloakControl","CloakHost"],linkerSettings:[.linkedLibrary("sqlite3")]),
  .executableTarget(name:"Baseline",dependencies:["CloakChat"])])
SWIFT
swift build --package-path "$src" --product Baseline -j 3
bin=$(swift build --package-path "$src" --show-bin-path)
/usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network*)' "$bin/Baseline" "$work/sources" "$src/extractions" "$work/text-results.json"
