import assert from "node:assert/strict";
import test from "node:test";
import {
  checkDownloadDiskSpace,
  checkSimpleModelDiskSpace,
  evaluateSwarmPosture,
  formatSpeedBps,
  groupGgufQuantOptions,
  hardwareFitVerdict,
  isPreviewableTextPath,
  parseGgufShardFamily,
  recommendedQuantId,
  requiredDownloadBytes,
  selectedDownloadBytes,
} from "../src/lib/swarmClient.ts";

test("Swarm posture matrix uses canonical profile titles and never emits Anon Net or Local-only", () => {
  for (const profile of ["localOnly", "anonCloud", "privateCloud", "unknown_profile"]) {
    for (const offline of [false, true]) {
      for (const useTor of [false, true]) {
        for (const onion of [false, true]) {
          for (const localSnap of [false, true]) {
            for (const helperReady of [false, true]) {
              const decision = evaluateSwarmPosture({
                securityProfile: profile,
                offlineSessionEnforced: offline,
                useTorControlPlane: useTor,
                mirrorIsOnion: onion,
                offlineSnapshotOnly: localSnap,
                statusLoaded: true,
                statusError: null,
                sandboxEnforced: helperReady,
                workerBinaryAvailable: helperReady,
              });
              for (const text of [decision.unavailableReason, decision.catalogBlockedReason, decision.httpsBlockedReason, decision.p2pBlockedReason]) {
                if (!text) continue;
                assert.doesNotMatch(text, /Anon Net|Local-only/, `Non-canonical profile label in: ${text}`);
              }
              if (offline) {
                assert.equal(decision.httpsAllowed, false);
                assert.equal(decision.p2pAllowed, false);
                assert.equal(decision.canQueryControlPlane, false);
                assert.equal(decision.canBrowseCatalog, localSnap);
              }
              if (localSnap) {
                assert.equal(decision.canBrowseCatalog, true);
                assert.equal(decision.catalogBlockedReason, null);
                assert.equal(decision.canOfferLocalSnapshotSwitch, false);
              }
            }
          }
        }
      }
    }
  }
});

test("Strict Local only blocks both clearnet & Tor egress and offers Local Snapshot recovery; Anon only explains disabled HTTPS", () => {
  const localOnion = evaluateSwarmPosture({
    securityProfile: "localOnly",
    offlineSessionEnforced: false,
    useTorControlPlane: false,
    mirrorIsOnion: true,
    offlineSnapshotOnly: false,
    statusLoaded: true,
    statusError: null,
    sandboxEnforced: true,
    workerBinaryAvailable: true,
  });
  assert.equal(localOnion.canBrowseCatalog, false);
  assert.equal(localOnion.httpsAllowed, false);
  assert.equal(localOnion.canOfferClearnetOpenFaceSwitch, false);
  assert.equal(localOnion.canOfferLocalSnapshotSwitch, true);
  assert.match(localOnion.catalogBlockedReason ?? "", /Local only.*All modes/);
  assert.match(localOnion.httpsBlockedReason ?? "", /Local only.*All modes/);

  const localClearnet = evaluateSwarmPosture({
    securityProfile: "localOnly",
    offlineSessionEnforced: false,
    useTorControlPlane: false,
    mirrorIsOnion: false,
    offlineSnapshotOnly: false,
    statusLoaded: true,
    statusError: null,
    sandboxEnforced: true,
    workerBinaryAvailable: true,
  });
  assert.equal(localClearnet.canBrowseCatalog, false);
  assert.equal(localClearnet.httpsAllowed, false);
  assert.equal(localClearnet.canOfferLocalSnapshotSwitch, true);

  const anonOnline = evaluateSwarmPosture({
    securityProfile: "anonCloud",
    offlineSessionEnforced: false,
    useTorControlPlane: false,
    mirrorIsOnion: false,
    offlineSnapshotOnly: false,
    statusLoaded: true,
    statusError: null,
    sandboxEnforced: true,
    workerBinaryAvailable: true,
  });
  assert.equal(anonOnline.effectiveTor, true);
  assert.equal(anonOnline.canBrowseCatalog, true);
  assert.equal(anonOnline.httpsAllowed, false);
  assert.equal(anonOnline.canOfferClearnetOpenFaceSwitch, false);
  assert.match(anonOnline.httpsBlockedReason ?? "", /Anon only/);

  const allModesOffline = evaluateSwarmPosture({
    securityProfile: "privateCloud",
    offlineSessionEnforced: true,
    useTorControlPlane: false,
    mirrorIsOnion: false,
    offlineSnapshotOnly: true,
    statusLoaded: true,
    statusError: null,
    sandboxEnforced: true,
    workerBinaryAvailable: true,
  });
  assert.equal(allModesOffline.canBrowseCatalog, true);
  assert.equal(allModesOffline.httpsBlockedReason, "Downloads are paused while Offline Session is on.");
  assert.equal(allModesOffline.p2pBlockedReason, "Peer download is paused while Offline Session is on.");
});

test("Split GGUF grouping flags incomplete shards, excludes mmproj/imatrix, and validates shard bounds", () => {
  const options = groupGgufQuantOptions([
    { path: "Model-Q4_K_M-00001-of-00003.gguf", size: 4_000_000_000 },
    { path: "Model-Q4_K_M-00003-of-00003.gguf", size: 2_000_000_000 },
    { path: "  Model-Q4_K_M-00001-of-00003.gguf  ", size: 123 },
    { path: "Model-Q8_0-1-of-2.gguf", size: 8_000_000_000 },
    { path: "Model-Q8_0-2-of-2.gguf", size: 8_000_000_000 },
    { path: "mmproj-model-f16.gguf", size: 800_000_000 },
    { path: "weights/imatrix.gguf", size: 12_000_000 },
    { path: "Solo-Q6_K.gguf", size: 10_000_000_000 },
  ]);
  assert.equal(options.length, 3);
  const incomplete = options.find((o) => o.displayName.includes("Model-Q4_K_M"));
  assert.ok(incomplete);
  assert.equal(incomplete.isComplete, false);
  assert.equal(incomplete.shardCount, 2);
  assert.equal(incomplete.expectedShardCount, 3);
  assert.match(incomplete.displayName, /2\/3 shards · incomplete/);

  const completeSplit = options.find((o) => o.displayName.includes("Model-Q8_0"));
  assert.ok(completeSplit);
  assert.equal(completeSplit.isComplete, true);
  assert.deepEqual(completeSplit.includePatterns, ["Model-Q8_0-1-of-2.gguf", "Model-Q8_0-2-of-2.gguf"]);
  assert.equal(selectedDownloadBytes(60_000_000_000, completeSplit.id, options), 16_000_000_000);
  assert.equal(selectedDownloadBytes(60_000_000_000, "", options), 60_000_000_000);

  assert.equal(parseGgufShardFamily("Weird-0-of-3.gguf"), null);
  assert.equal(parseGgufShardFamily("Weird-4-of-3.gguf"), null);
  assert.equal(parseGgufShardFamily("Single-1-of-1.gguf"), null);
  assert.equal(parseGgufShardFamily("-00001-of-00002.gguf"), null);
});

test("Disk reservation matches Rust coordinator.rs math across APFS/NTFS 1x and non-hard-link 2x volumes", () => {
  const oneMiB = 1_048_576;
  const maxOverhead = 256 * oneMiB;
  assert.equal(requiredDownloadBytes(512_000, true), 512_000 + oneMiB);
  assert.equal(requiredDownloadBytes(512_000, false), 1_024_000 + oneMiB);
  const tenGiB = 10 * 1_073_741_824;
  assert.equal(requiredDownloadBytes(tenGiB, true), tenGiB + maxOverhead);
  assert.equal(requiredDownloadBytes(tenGiB, false), tenGiB * 2 + maxOverhead);
  assert.deepEqual(checkDownloadDiskSpace(0, 100, true), { status: "unknown" });
  assert.deepEqual(checkDownloadDiskSpace(tenGiB, null, true), { status: "unknown" });
  const low = checkDownloadDiskSpace(tenGiB, tenGiB + maxOverhead - 1, true);
  assert.equal(low.status, "insufficient");
  if (low.status === "insufficient") assert.equal(low.shortfallBytes, 1);
});

test("checkSimpleModelDiskSpace reserves 256 MiB and accounts for resumed partial downloads", () => {
  const reserve = 256 * 1_048_576;
  const fourGiB = 4 * 1_073_741_824;
  assert.deepEqual(checkSimpleModelDiskSpace(fourGiB, 0, null), { status: "unknown" });
  const low = checkSimpleModelDiskSpace(fourGiB, 0, fourGiB + reserve - 1);
  assert.equal(low.status, "insufficient");
  const resumed = checkSimpleModelDiskSpace(fourGiB, 3 * 1_073_741_824, 1_073_741_824 + reserve);
  assert.equal(resumed.status, "sufficient");
});

test("Sprint 1-3 hardwareFitVerdict, recommendedQuantId, formatSpeedBps, and isPreviewableTextPath", () => {
  const ram16 = 16 * 1_073_741_824;
  assert.equal(hardwareFitVerdict(0, ram16).tone, "muted");
  assert.equal(hardwareFitVerdict(6_000_000_000, ram16).tone, "ok");
  assert.equal(hardwareFitVerdict(11_000_000_000, ram16).tone, "warn");
  assert.equal(hardwareFitVerdict(20_000_000_000, ram16).tone, "err");

  const opts = groupGgufQuantOptions([
    { path: "Model-Q2_K.gguf", size: 3_000_000_000 },
    { path: "Model-Q4_K_M.gguf", size: 5_000_000_000 },
    { path: "Model-Q8_0.gguf", size: 12_000_000_000 },
  ]);
  assert.equal(recommendedQuantId(opts, ram16), "Model-Q4_K_M.gguf");
  assert.equal(formatSpeedBps(0), "—");
  assert.equal(formatSpeedBps(12_500_000), "12.5 MB/s");
  assert.equal(isPreviewableTextPath("README.md"), true);
  assert.equal(isPreviewableTextPath("modeling_custom.py"), true);
  assert.equal(isPreviewableTextPath("../etc/passwd"), false);
  assert.equal(isPreviewableTextPath("index.html"), false);
  assert.equal(isPreviewableTextPath("weights.gguf"), false);
});
