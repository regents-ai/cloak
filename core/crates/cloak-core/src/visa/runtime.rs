//! Only the installed, reviewed stdio server may be started. No shell or public MCP proxy.
use super::{ActionSpec, Command, Request, campaigns, card_pay, invalid, tasks};
use crate::integration_kit::{DirectHttpOptions, IntegrationHttp};
use crate::storage::{make_owner_only_dir, reject_symlink_path, user_home_dir};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    sync::watch,
    time::timeout,
};

const VERSION: &str = "5.1.2";
const NODE_VERSION: &str = "26.15.1";
const ENTRY: &str = "dist/mcp-server/index.js";
const ENTRY_SHA: &str = "8ba66389381c2b69b2b904161e93e34a0bf4b315a79ec5db1ad75a514174fe99";
const MODERN: &str = "2026-07-28";
const LIMIT: usize = 1024 * 1024;
const MAX_NODE_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_NODE_EXTRACT_BYTES: u64 = 384 * 1024 * 1024;
const MAX_NODE_EXTRACT_FILES: usize = 24_000;
const TARGET: &str = "https://auth.visacli.sh";
static CANCEL: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);
static SESSION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Copy)]
struct NodeDist { target: &'static str, archive_sha256: &'static str, bin_sha256: &'static str }

const fn current_node_dist() -> Option<NodeDist> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    return Some(NodeDist {
        target: "darwin-arm64",
        archive_sha256: "61736b6519adcc3142aba5a7cffe0763cd750f96b58a27ea4c95f109d9fe6515",
        bin_sha256: "7bc30ef77e903a8c55b5a37593066215598f18069d0f054d4b90db5011749470",
    });
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    return Some(NodeDist {
        target: "darwin-x64",
        archive_sha256: "e03baed9ebdf74d98987bff133984d3546458ace517fe6669c6e995ff0c61a32",
        bin_sha256: "e1c662e6fbcaa462bebf5aad30346e71c77ee18fb4b82cce2acdef5613985bda",
    });
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    return Some(NodeDist {
        target: "linux-arm64",
        archive_sha256: "445cbe20f8dd106dabd470c81bcb0f7758684dac81dc2b68dffcb8af6de927b5",
        bin_sha256: "62ef2e996f2243b00e542354359321a1fad6325906847ae49f6df1db3c2b5f5b",
    });
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    return Some(NodeDist {
        target: "linux-x64",
        archive_sha256: "1866b4e5a0116e006cdffd40c32980429760613406df18fa5e8900efd0a662cd",
        bin_sha256: "6ed25b3b5f44fc7cc4802bd4e71535b0a55a0b693f4d60c7f134b0ee06042a33",
    });
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"), all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"), all(target_os = "linux", target_arch = "x86_64"),
    )))]
    return None;
}

// Scripts disabled. Hash schemas with JCS.
const PACKAGES: &[&str] = &[
    "2e01e6a5dc7b1438c7ecf31e4990f15ae9099f889b3db3c1f9f5bcaa027d1c54",
];
const LOCKED_NODE_MODULES: &str = "36d94c118bd09889310e8fe9bb2522352f53ff7ac8bbbd80febc88d457794079";
const LOCKED_PACKAGE_JSON: &str = include_str!("package.json");
const LOCKED_PACKAGE_LOCK: &str = include_str!("package-lock.json");
const NODES: &[&str] = &[
    "7bc30ef77e903a8c55b5a37593066215598f18069d0f054d4b90db5011749470",
    "e1c662e6fbcaa462bebf5aad30346e71c77ee18fb4b82cce2acdef5613985bda",
    "62ef2e996f2243b00e542354359321a1fad6325906847ae49f6df1db3c2b5f5b",
    "6ed25b3b5f44fc7cc4802bd4e71535b0a55a0b693f4d60c7f134b0ee06042a33",
    "ebd2d552c7bebde593dd0390530963ad28de56bccde6ce387cdbe55fb0b6fb8e",
    "9bd9754f5300bd7910f280d8e413f13bb1460b30457243aa366d253677e893f3",
];
const SCHEMAS: &[(&str, &str)] = &[
    ("status", "2c472b920a8f470a297a72d029aa26dd3adea06189c3516732a9b06d2f6b3bf4"),
    ("connect", "68add9017edaeb35f38ce0127aa202354fef9cd6ff1936c0f21247f18865c0c8"),
    ("read", "e58d6748dc248ea4ef7e98f1a524c0ef51c692d6b537e5e9c33588a1086dba78"),
    ("discover", "ce3fa36462f916797ffc59480f9dae0c2942f24684bcbb9246016cc1c0a0c867"),
    ("act", "ff5dbdebc39cdffeb155711351f4514268272433e1e36b8a94992ff0f762734a"),
    ("pay", "3b59ff0695f3a4cab22a5d380fff819e81c2eb0dda596d194991bc2ecf5c30e9"),
    ("payment_cancel", "e6406afb6bf61e2df3929ccf714d7b15fe487cc26baf549bef1a0e84e2fc10be"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimeState {
    Ready, NotInstalled, NodeMissing, NodeUnverified, WrongVersion,
    EntryMismatch, DependenciesDrifted, UnsupportedPlatform, Error,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    pub state: RuntimeState,
    pub version: Option<String>,
    pub expected_version: String,
    pub fingerprint: Option<String>,
    pub node_verified: bool,
    pub entry_verified: bool,
    pub dependencies_verified: bool,
    pub can_install: bool,
    pub ready: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyCapBucket {
    pub state: String,
    pub remaining_micros: Option<u64>,
    pub available_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyCapHeadroom {
    pub owner: DailyCapBucket,
    pub agent: DailyCapBucket,
    pub agent_source: Option<String>,
    pub observed_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerStep {
    pub capability: String,
    pub message: String,
    pub url: Option<String>,
    pub due_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub agent: String,
    pub name: String,
    pub wallet: String,
    pub directory: String,
    pub balance: Option<u64>,
    pub allowance: Option<u64>,
    #[serde(default)]
    pub daily_cap: Option<DailyCapHeadroom>,
    #[serde(default)]
    pub owner_steps: Vec<OwnerStep>,
    pub refreshed: i64,
}

#[derive(Default)]
pub(crate) struct Response {
    pub account: Option<Account>,
    pub search: Option<tasks::Search>,
    pub campaign_detail: Option<campaigns::CampaignDetail>,
    pub ephemeral_card: Option<card_pay::EphemeralCard>,
    pub link: Option<String>,
    pub checklist: Vec<String>,
    pub retry_after_seconds: Option<u64>,
    pub message: Option<String>,
}

struct Installation { node: PathBuf, entry: PathBuf, fingerprint: String, node_verified: bool, dependencies_verified: bool }
#[derive(Clone, Copy, PartialEq, Eq)]
enum InstallLayout { Locked, Global }

pub fn epoch() -> u64 { *CANCEL.borrow() }
pub fn stop() { CANCEL.send_modify(|e| *e = e.wrapping_add(1)); }
pub fn inspect() -> Inspection { scan().1 }
pub(crate) fn protocol_error() -> io::Error { invalid("Visa returned an unrecognized response. No request was retried.") }

/// Validates a transient Visa owner approval/setup URL (`https://app.visacli.sh/...`).
pub fn valid_handoff_url(raw: &str, agent_connected: bool) -> bool {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else { return false; };
    if url.scheme() != "https" || url.host_str() != Some("app.visacli.sh")
        || !url.username().is_empty() || url.password().is_some() || url.port().is_some()
    {
        return false;
    }
    let first = url.path_segments().and_then(|mut s| s.next()).unwrap_or_default();
    matches!(first, "connect" | "setup" | "approve" | "approvals" | "agents" | "renew" | "settings")
        || (!agent_connected && url.path() == "/protected-agent")
}

fn hash_tree(root: &Path, relative: &Path, hasher: &mut Sha256, left: &mut u64, skip_lock: bool) -> io::Result<()> {
    let path = if relative.as_os_str().is_empty() { root.to_owned() } else { root.join(relative) };
    let meta = path.symlink_metadata()?;
    if meta.is_dir() {
        let mut names = fs::read_dir(&path)?.map(|e| e.map(|f| f.file_name())).collect::<io::Result<Vec<_>>>()?;
        names.sort();
        for name in names {
            if matches!(name.to_str(), Some(".bin" | ".env" | ".env.local" | ".envrc"))
                || (skip_lock && name == ".package-lock.json")
            {
                continue;
            }
            hash_tree(root, &relative.join(name), hasher, left, skip_lock)?;
        }
    } else if meta.is_file() && meta.len() <= *left {
        *left -= meta.len();
        let name = relative.as_os_str().as_encoded_bytes();
        hasher.update((name.len() as u64).to_be_bytes());
        hasher.update(name);
        hasher.update(meta.len().to_be_bytes());
        io::copy(&mut fs::File::open(&path)?, hasher)?;
    } else {
        return Err(invalid("Unexpected package file. Check the Visa CLI installation."));
    }
    Ok(())
}

fn env_visa_cli_prefix() -> Option<PathBuf> {
    std::env::var_os("CLOAK_VISA_CLI_PREFIX").filter(|s| !s.is_empty()).map(PathBuf::from)
}

fn candidate_prefixes() -> Vec<PathBuf> {
    if let Some(p) = env_visa_cli_prefix() { return vec![p]; }
    let mut prefixes = Vec::new();
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") { prefixes.push(PathBuf::from(local).join("cloak/visa-cli")); }
        if let Ok(roaming) = std::env::var("APPDATA") { prefixes.push(PathBuf::from(roaming).join("npm")); }
        if let Some(h) = user_home_dir() { prefixes.extend([h.join(".local/share/cloak/visa-cli"), h.join(".npm-global")]); }
    }
    #[cfg(not(windows))]
    {
        if let Some(h) = user_home_dir() { prefixes.extend([h.join(".local/share/cloak/visa-cli"), h.join(".local")]); }
        prefixes.extend([PathBuf::from("/opt/homebrew"), PathBuf::from("/usr/local")]);
        #[cfg(target_os = "linux")]
        prefixes.push(PathBuf::from("/usr"));
        if let Some(h) = user_home_dir() { prefixes.push(h.join(".npm-global")); }
    }
    prefixes
}

fn candidate_installs(prefix: &Path) -> Vec<(InstallLayout, PathBuf)> {
    [(InstallLayout::Locked, prefix.join("node_modules/@visa/cli")),
     (InstallLayout::Global, prefix.join("lib/node_modules/@visa/cli"))]
        .into_iter().filter(|(_, p)| p.is_dir()).collect()
}

fn node_candidates_for(prefix: &Path) -> Vec<PathBuf> {
    #[cfg(windows)]
    return vec![prefix.join("node.exe"), prefix.join("bin/node.exe"), PathBuf::from("C:\\Program Files\\nodejs\\node.exe")];
    #[cfg(not(windows))]
    {
        let mut list = vec![prefix.join("runtime/bin/node"), prefix.join("bin/node")];
        if managed_prefix().ok().as_deref() == Some(prefix) {
            if let Some(h) = user_home_dir() { list.push(h.join(".local/bin/node")); }
            list.extend(["/opt/homebrew/bin/node", "/usr/local/bin/node", "/usr/bin/node"].map(PathBuf::from));
        }
        list
    }
}

fn is_verified_node(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.len() <= 512 * 1024 * 1024)
        && fs::read(path).is_ok_and(|b| NODES.contains(&hex::encode(Sha256::digest(&b)).as_str()))
}

fn resolve_node_binary(prefix: &Path) -> Option<(PathBuf, bool)> {
    let mut fallback = None;
    for candidate in node_candidates_for(prefix) {
        if let Ok(canon) = candidate.canonicalize() && canon.is_file() {
            if is_verified_node(&canon) { return Some((canon, true)); }
            fallback.get_or_insert((canon, false));
        }
    }
    fallback
}

fn managed_prefix() -> io::Result<PathBuf> {
    env_visa_cli_prefix()
        .or_else(|| user_home_dir().map(|h| h.join(".local/share/cloak/visa-cli")))
        .ok_or_else(|| invalid("Could not locate your home folder."))
}

fn resolve_verified_node_and_npm() -> Option<(PathBuf, PathBuf)> {
    let (node, verified) = resolve_node_binary(&managed_prefix().ok()?)?;
    if !verified { return None; }
    let prefixes = [
        Some(node.parent()?.join("..")),
        #[cfg(target_os = "macos")]
        ["/opt/homebrew/", "/usr/local/"].into_iter().find(|p| node.starts_with(p)).map(PathBuf::from),
    ];
    prefixes.into_iter().flatten().find_map(|root| {
        let canon = root.join("lib/node_modules/npm/bin/npm-cli.js").canonicalize().ok()?;
        canon.is_file().then_some((node.clone(), canon))
    })
}

fn verify_tree_hash(layout: InstallLayout, prefix: &Path, pkg_root: &Path) -> io::Result<(String, bool)> {
    let (mut digest, mut left) = (Sha256::new(), 512 * 1024 * 1024);
    let (hash_root, skip_lock) = match layout {
        InstallLayout::Locked => (prefix.join("node_modules").canonicalize()?, true),
        InstallLayout::Global => (pkg_root.to_owned(), false),
    };
    hash_tree(&hash_root, Path::new(""), &mut digest, &mut left, skip_lock)?;
    let fp = format!("{:x}", digest.finalize());
    let ok = match layout {
        InstallLayout::Locked => fp == LOCKED_NODE_MODULES,
        InstallLayout::Global => PACKAGES.contains(&fp.as_str()),
    };
    Ok((fp, ok))
}

fn make_inspection(
    state: RuntimeState, version: Option<String>, fingerprint: Option<String>,
    checks: (bool, bool, bool), can_install: bool, detail: impl Into<String>,
) -> Inspection {
    Inspection {
        ready: state == RuntimeState::Ready, state, version, expected_version: VERSION.into(), fingerprint,
        node_verified: checks.0, entry_verified: checks.1, dependencies_verified: checks.2,
        can_install, detail: detail.into(),
    }
}

fn is_verified_entry(pkg_root: &Path) -> bool {
    let entry = pkg_root.join(ENTRY);
    entry.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024 * 1024)
        && fs::read(&entry).is_ok_and(|b| format!("{:x}", Sha256::digest(&b)) == ENTRY_SHA)
}

fn evaluate_candidate(
    prefix: &Path, layout: InstallLayout, pkg_dir: &Path, can_install: bool,
) -> (Option<Installation>, Inspection) {
    let fail = |state, ver, checks, msg: &str| (None, make_inspection(state, ver, None, checks, can_install, msg));
    let Ok(root) = pkg_dir.canonicalize() else {
        return fail(
            RuntimeState::Error, None, (false, false, false),
            "Could not open the Visa CLI folder. Check its files and permissions.",
        );
    };
    let Some((node, node_verified)) = resolve_node_binary(prefix) else {
        return fail(RuntimeState::NodeMissing, None, (false, false, false),
            "Visa CLI is present, and Cloak needs its verified Node.js runtime. Choose Install Visa CLI to set it up automatically.");
    };
    let manifest_path = root.join("package.json");
    let Some(manifest) = manifest_path.symlink_metadata().ok().filter(|m| m.is_file() && m.len() <= LIMIT as u64)
        .and_then(|_| fs::File::open(&manifest_path).ok()).and_then(|f| serde_json::from_reader::<_, Value>(f).ok())
    else {
        return fail(
            RuntimeState::Error, None, (node_verified, false, false),
            "Could not read or verify the Visa CLI package manifest.",
        );
    };
    let found_version = manifest["version"].as_str().map(str::to_owned);
    if manifest["name"] != "@visa/cli" || found_version.as_deref() != Some(VERSION) {
        let msg = format!("Found Visa CLI {}. Cloak requires version {VERSION}.", found_version.as_deref().unwrap_or("unknown"));
        return fail(RuntimeState::WrongVersion, found_version, (node_verified, false, false), &msg);
    }
    if !is_verified_entry(&root) {
        return fail(RuntimeState::EntryMismatch, found_version, (node_verified, false, false),
            "Visa CLI server files do not match the verified 5.1.2 release. Reinstall to continue.");
    }
    let Ok((fingerprint, deps_ok)) = verify_tree_hash(layout, prefix, &root) else {
        return fail(RuntimeState::Error, found_version, (node_verified, true, false),
            "Could not verify the Visa CLI dependency folder. Reinstall or check permissions.");
    };
    let (state, detail) = if current_node_dist().is_none() {
        (RuntimeState::UnsupportedPlatform, "Visa CLI 5.1.2 supports macOS and Linux. You can still draft and review here.")
    } else if !node_verified {
        (
            RuntimeState::NodeUnverified,
            concat!(
                "Visa CLI 5.1.2 is installed, and Cloak needs a verified Node.js runtime. ",
                "Choose Install Visa CLI to install it automatically."
            ),
        )
    } else if !deps_ok {
        (RuntimeState::DependenciesDrifted,
            "Visa CLI 5.1.2 is installed, and its dependencies differ from Cloak’s verified build. Sync Visa CLI to continue.")
    } else {
        (RuntimeState::Ready, "Visa CLI 5.1.2 is verified and ready to connect.")
    };
    let inspection = make_inspection(
        state, found_version, Some(fingerprint.clone()), (node_verified, true, deps_ok), can_install, detail,
    );
    let install = (state == RuntimeState::Ready).then_some(Installation {
        node, entry: root.join(ENTRY), fingerprint, node_verified, dependencies_verified: deps_ok,
    });
    (install, inspection)
}

fn scan() -> (Option<Installation>, Inspection) {
    let supported_os = current_node_dist().is_some();
    let mut best = None;
    for prefix in candidate_prefixes() {
        for (layout, pkg_dir) in candidate_installs(&prefix) {
            let (install, report) = evaluate_candidate(&prefix, layout, &pkg_dir, supported_os);
            if install.is_some() { return (install, report); }
            best.get_or_insert(report);
        }
    }
    if let Some(report) = best { return (None, report); }
    let node_verified = managed_prefix().ok().and_then(|p| resolve_node_binary(&p)).is_some_and(|(_, ok)| ok);
    let (state, detail) = if !supported_os {
        (
            RuntimeState::UnsupportedPlatform,
            "Visa CLI 5.1.2 supports macOS and Linux. You can still draft and review tasks locally here.",
        )
    } else {
        (RuntimeState::NotInstalled, "Install Visa CLI 5.1.2 to verify your Visa card and connect.")
    };
    (None, make_inspection(state, None, None, (node_verified, false, false), supported_os, detail))
}

fn locate() -> io::Result<Installation> {
    let (install, report) = scan();
    install.ok_or_else(|| io::Error::other(report.detail))
}

fn parse_tar_size(field: &[u8]) -> io::Result<u64> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        return field[1..].iter().try_fold(0u64, |acc, &b| {
            acc.checked_shl(8).and_then(|v| v.checked_add(u64::from(b))).ok_or_else(|| invalid("Unexpected Node.js archive header."))
        });
    }
    let s = std::str::from_utf8(field).map_err(|_| invalid("Unexpected Node.js archive header."))?
        .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    if s.is_empty() { Ok(0) } else { u64::from_str_radix(s, 8).map_err(|_| invalid("Unexpected Node.js archive header.")) }
}

fn parse_tar_str(field: &[u8]) -> io::Result<String> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    std::str::from_utf8(&field[..end]).map(str::to_owned).map_err(|_| invalid("Unexpected Node.js archive path."))
}

fn parse_pax_records(data: &[u8]) -> (Option<String>, Option<u64>) {
    let (mut path, mut size, mut rest) = (None, None, data);
    while let Some(sp) = rest.iter().position(|&b| b == b' ') {
        let Some(len) = std::str::from_utf8(&rest[..sp]).ok().and_then(|s| s.parse::<usize>().ok()) else { break; };
        if len == 0 || len > rest.len() || len <= sp + 1 { break; }
        let body = rest[sp + 1..len].strip_suffix(b"\n").unwrap_or(&rest[sp + 1..len]);
        if let Some(val) = body.strip_prefix(b"path=") && let Ok(s) = std::str::from_utf8(val) {
            path = Some(s.to_owned());
        } else if let Some(val) = body.strip_prefix(b"size=")
            && let Some(n) = std::str::from_utf8(val).ok().and_then(|s| s.parse::<u64>().ok())
        {
            size = Some(n);
        }
        rest = &rest[len..];
    }
    (path, size)
}

fn safe_relative_subpath<'a>(raw: &'a str, root_prefix: &str) -> io::Result<Option<&'a Path>> {
    let trimmed = raw.strip_prefix("./").unwrap_or(raw).strip_prefix(root_prefix)
        .ok_or_else(|| invalid("Unexpected file path in Node.js archive."))?.trim_end_matches('/');
    if trimmed.is_empty() { return Ok(None); }
    let rel = Path::new(trimmed);
    if trimmed.starts_with('/') || trimmed.contains('\\') || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(invalid("Unsafe file path in Node.js archive."));
    }
    Ok(Some(rel))
}

fn skip_tar_pad(reader: &mut impl Read, size: u64) -> io::Result<()> {
    let pad = ((512 - (size % 512)) % 512) as usize;
    if pad > 0 { reader.read_exact(&mut [0u8; 512][..pad])?; }
    Ok(())
}

fn extract_node_tar_gz(archive: &Path, dest_root: &Path, dist: NodeDist) -> io::Result<()> {
    make_owner_only_dir(dest_root)?;
    let root_prefix = format!("node-v{NODE_VERSION}-{}/", dist.target);
    let mut reader = GzDecoder::new(fs::File::open(archive)?);
    let mut header = [0u8; 512];
    let (mut pax_path, mut pax_size, mut gnu_longname): (Option<String>, Option<u64>, Option<String>) = (None, None, None);
    let (mut files, mut total_bytes) = (0usize, 0u64);

    loop {
        match reader.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        if header.iter().all(|&b| b == 0) { break; }
        let typeflag = header[156];
        let size = pax_size.take().unwrap_or(parse_tar_size(&header[124..136])?);
        if matches!(typeflag, b'x' | b'g' | b'L') {
            if size > 64 * 1024 { return Err(invalid("Oversized metadata entry in Node.js archive.")); }
            let mut meta = vec![0u8; size as usize];
            reader.read_exact(&mut meta)?;
            skip_tar_pad(&mut reader, size)?;
            if typeflag == b'x' {
                (pax_path, pax_size) = parse_pax_records(&meta);
            } else if typeflag == b'L' {
                let end = meta.iter().position(|&b| b == 0).unwrap_or(meta.len());
                gnu_longname = Some(std::str::from_utf8(&meta[..end])
                    .map_err(|_| invalid("Unexpected long path in Node.js archive."))?.to_owned());
            }
            continue;
        }
        let name = if let Some(p) = pax_path.take() {
            gnu_longname = None;
            p
        } else if let Some(p) = gnu_longname.take() {
            p
        } else {
            let (base, prefix) = (parse_tar_str(&header[0..100])?, parse_tar_str(&header[345..500])?);
            if prefix.is_empty() { base } else { format!("{prefix}/{base}") }
        };
        if typeflag == b'5' {
            if let Some(rel) = safe_relative_subpath(&name, &root_prefix)? {
                let out = dest_root.join(rel);
                reject_symlink_path(&out)?;
                fs::create_dir_all(&out)?;
            }
        } else if matches!(typeflag, 0 | b'0') {
            files += 1;
            total_bytes = total_bytes.checked_add(size).ok_or_else(|| invalid("Node.js archive exceeds extraction limit."))?;
            if files > MAX_NODE_EXTRACT_FILES || total_bytes > MAX_NODE_EXTRACT_BYTES {
                return Err(invalid("Node.js archive exceeds extraction limit."));
            }
            if let Some(rel) = safe_relative_subpath(&name, &root_prefix)? {
                let out = dest_root.join(rel);
                if let Some(p) = out.parent() { fs::create_dir_all(p)?; }
                reject_symlink_path(&out)?;
                let mut file = fs::File::create(&out)?;
                if io::copy(&mut (&mut reader).take(size), &mut file)? != size {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = if rel == Path::new("bin/node") { 0o700 } else { 0o600 };
                    let _ = fs::set_permissions(&out, fs::Permissions::from_mode(mode));
                }
            } else {
                io::copy(&mut (&mut reader).take(size), &mut io::sink())?;
            }
        } else {
            io::copy(&mut (&mut reader).take(size), &mut io::sink())?;
        }
        skip_tar_pad(&mut reader, size)?;
    }
    Ok(())
}

async fn download_and_extract_verified_node(
    dist: NodeDist, staging: &Path, current: &(dyn Fn() -> bool + Send + Sync), cancel: &mut watch::Receiver<u64>,
) -> io::Result<(PathBuf, PathBuf)> {
    let url = format!("https://nodejs.org/dist/v{NODE_VERSION}/node-v{NODE_VERSION}-{}.tar.gz", dist.target);
    let client = IntegrationHttp::build_direct(DirectHttpOptions {
        timeout: Duration::from_secs(180), connect_timeout: Some(Duration::from_secs(20)), https_only: true, ..Default::default()
    }).map_err(|_| invalid("Could not start the verified Node.js download."))?;
    let mut resp = tokio::select! {
        _ = cancel.changed() => return Err(invalid("Visa CLI installation was stopped.")),
        res = client.get(&url).send() => res.and_then(|r| r.error_for_status())
            .map_err(|_| invalid("Could not download Node.js. Check your connection and try again."))?,
    };
    let archive_path = staging.join(".node-dist.tar.gz");
    let (mut out, mut hasher, mut downloaded) = (fs::File::create(&archive_path)?, Sha256::new(), 0u64);
    loop {
        if !current() || cancel.has_changed().unwrap_or(true) {
            return Err(invalid("Visa CLI installation was stopped."));
        }
        let chunk = tokio::select! {
            _ = cancel.changed() => return Err(invalid("Visa CLI installation was stopped.")),
            next = resp.chunk() => next.map_err(|_| {
                invalid("Interrupted while downloading Node.js. Check your connection and try again.")
            })?,
        };
        let Some(bytes) = chunk else { break };
        downloaded = downloaded.checked_add(bytes.len() as u64).ok_or_else(|| invalid("Node.js download exceeded size limit."))?;
        if downloaded > MAX_NODE_ARCHIVE_BYTES { return Err(invalid("Node.js download exceeded size limit.")); }
        hasher.update(&bytes);
        out.write_all(&bytes)?;
    }
    out.flush()?;
    drop(out);
    if hex::encode(hasher.finalize()) != dist.archive_sha256 {
        return Err(invalid("Downloaded Node.js archive did not match Cloak’s verified checksum. Nothing was changed."));
    }
    let runtime_dir = staging.join("runtime");
    let (archive_clone, runtime_clone) = (archive_path.clone(), runtime_dir.clone());
    tokio::task::spawn_blocking(move || extract_node_tar_gz(&archive_clone, &runtime_clone, dist))
        .await.map_err(|_| invalid("Could not unpack the verified Node.js archive."))??;
    let _ = fs::remove_file(&archive_path);
    let (node_bin, npm_cli) = (runtime_dir.join("bin/node"), runtime_dir.join("lib/node_modules/npm/bin/npm-cli.js"));
    let bin_bytes = fs::read(&node_bin).map_err(|_| invalid("Verified Node.js binary was missing after unpack."))?;
    if hex::encode(Sha256::digest(&bin_bytes)) != dist.bin_sha256 || !npm_cli.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(invalid("Unpacked Node.js binary did not match Cloak’s verified checksum. Nothing was changed."));
    }
    Ok((node_bin, npm_cli))
}

/// Installs the exact SHA-512-locked `@visa/cli@5.1.2` dependency tree (and pinned Node.js runtime
/// if needed) with scripts disabled, verifying all SHA-256 checksums before swapping it in.
pub(crate) async fn install(request: &Request, allowed: &(dyn Fn() -> bool + Send + Sync)) -> io::Result<Inspection> {
    let dist = current_node_dist().ok_or_else(|| invalid("One-click Visa CLI install is available on macOS and Linux."))?;
    let current = || allowed() && request.epoch == Some(epoch());
    if !current() { return Err(invalid("Visa needs Cloud allowed with Strict Offline Session off to install.")); }
    let mut cancel = CANCEL.subscribe();
    let _session = SESSION.try_lock().map_err(|_| invalid("Another Visa request is still active."))?;
    let target = managed_prefix()?;
    let parent = target.parent().ok_or_else(|| invalid("Could not locate Cloak’s local share folder."))?;
    reject_symlink_path(parent)?;
    reject_symlink_path(&target)?;
    make_owner_only_dir(parent)?;

    let stage_dir = tempfile::Builder::new().prefix(".visa-cli-staging-").tempdir_in(parent)?;
    let home_dir = tempfile::Builder::new().prefix(".visa-cli-npm-home-").tempdir_in(parent)?;
    let (staging, npm_home) = (stage_dir.path(), home_dir.path());
    make_owner_only_dir(staging)?;
    make_owner_only_dir(npm_home)?;
    let (node, npm_cli, downloaded_runtime) = match resolve_verified_node_and_npm() {
        Some((n, npm)) => (n, npm, false),
        None => { let (n, npm) = download_and_extract_verified_node(dist, staging, &current, &mut cancel).await?; (n, npm, true) }
    };
    let preserve_managed_runtime = !downloaded_runtime && target.join("runtime/bin/node").is_file();
    fs::write(staging.join("package.json"), LOCKED_PACKAGE_JSON)?;
    fs::write(staging.join("package-lock.json"), LOCKED_PACKAGE_LOCK)?;

    let mut cmd = tokio::process::Command::new(&node);
    cmd.arg(&npm_cli)
        .args(["ci", "--ignore-scripts", "--omit=dev", "--no-audit", "--no-fund", "--silent"])
        .current_dir(staging).env_clear().env("HOME", npm_home).env("npm_config_cache", npm_home.join(".npm"))
        .envs([
            ("npm_config_globalconfig", "/dev/null"), ("npm_config_ignore_scripts", "true"),
            ("npm_config_audit", "false"), ("npm_config_fund", "false"),
            ("npm_config_update_notifier", "false"), ("PATH", "/usr/bin:/bin"),
        ])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    if !current() || cancel.has_changed().unwrap_or(true) { return Err(invalid("Visa CLI installation was stopped.")); }
    let mut child = cmd.spawn().map_err(|_| invalid("Could not start npm to install Visa CLI."))?;
    tokio::select! {
        _ = cancel.changed() => { let _ = child.kill().await; return Err(invalid("Visa CLI installation was stopped.")); }
        done = timeout(Duration::from_secs(90), child.wait()) => match done {
            Ok(Ok(s)) if s.success() => {}
            Ok(Ok(_)) => return Err(invalid("npm could not download Visa CLI 5.1.2. Check your internet connection and try again.")),
            Ok(Err(_)) => return Err(invalid("Could not finish installing Visa CLI.")),
            Err(_) => {
                let _ = child.kill().await;
                return Err(invalid("Installing Visa CLI timed out. Check your connection and try again."));
            }
        }
    };
    let pkg_root = staging.join("node_modules/@visa/cli");
    if !is_verified_entry(&pkg_root) || !verify_tree_hash(InstallLayout::Locked, staging, &pkg_root).is_ok_and(|(_, ok)| ok) {
        return Err(invalid("Downloaded Visa CLI files did not match Cloak’s verified checksum. Nothing was changed."));
    }
    if !current() || cancel.has_changed().unwrap_or(true) {
        return Err(invalid("Connection settings changed. Visa CLI was not replaced."));
    }
    let (backup, had_target) = (parent.join(format!(".visa-cli-backup-{}", uuid::Uuid::new_v4())), target.exists());
    if had_target && fs::rename(&target, &backup).is_err() {
        return Err(invalid("Could not replace the existing Visa CLI folder."));
    }
    if fs::rename(staging, &target).is_err() {
        if had_target { let _ = fs::rename(&backup, &target); }
        return Err(invalid("Could not finalize the Visa CLI installation."));
    }
    let moved_runtime = preserve_managed_runtime
        && backup.join("runtime").is_dir()
        && fs::rename(backup.join("runtime"), target.join("runtime")).is_ok();
    let report = inspect();
    if !report.ready {
        if moved_runtime { let _ = fs::rename(target.join("runtime"), backup.join("runtime")); }
        if fs::rename(&target, staging).is_err() || (had_target && fs::rename(&backup, &target).is_err()) {
            return Err(invalid("Visa CLI verification failed. Check the installation folder before trying again."));
        }
        return Err(invalid("Visa CLI verification failed. The previous setup was kept."));
    }
    if had_target { let _ = fs::remove_dir_all(&backup); }
    Ok(report)
}

pub(crate) struct Client<'a> {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
    tools: BTreeMap<String, String>,
    allowed: &'a (dyn Fn() -> bool + Send + Sync),
}

impl Client<'_> {
    async fn rpc(&mut self, method: &str, mut params: Value) -> io::Result<Value> {
        if !(self.allowed)() { return Err(invalid("Connection settings changed.")); }
        self.next += 1;
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": MODERN,
            "io.modelcontextprotocol/clientInfo": {"name": "Cloak", "version": "1"},
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let mut bytes = serde_json::to_vec(&json!({"jsonrpc": "2.0", "method": method, "params": params, "id": self.next}))?;
        if bytes.len() >= 12 * LIMIT { return Err(protocol_error()); }
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        loop {
            let mut line = Vec::new();
            (&mut self.output).take(LIMIT as u64).read_until(b'\n', &mut line).await?;
            if line.last() != Some(&b'\n') { return Err(protocol_error()); }
            let reply: Value = serde_json::from_slice(&line)?;
            if reply["jsonrpc"] != "2.0" { return Err(protocol_error()); }
            if let Some(name) = reply["method"].as_str() {
                if reply.get("id").is_some() || !name.starts_with("notifications/") || name == "notifications/tools/list_changed" {
                    return Err(protocol_error());
                }
                continue;
            }
            if reply["id"] != self.next || reply.get("error").is_some() { return Err(protocol_error()); }
            return reply.get("result").cloned().ok_or_else(protocol_error);
        }
    }

    async fn negotiate(&mut self) -> io::Result<()> {
        let discovery = self.rpc("server/discover", json!({})).await?;
        if !discovery.is_object() || !discovery["supportedVersions"].as_array().is_some_and(|v| v.iter().any(|x| x == MODERN)) {
            return Err(protocol_error());
        }
        let mut params = json!({});
        for _ in 0..8 {
            let page = self.rpc("tools/list", params).await?;
            for tool in page["tools"].as_array().ok_or_else(protocol_error)? {
                let name = tool["name"].as_str().ok_or_else(protocol_error)?;
                let jcs = crate::jcs::canonical_jcs_bytes(&(&tool["inputSchema"], &tool["outputSchema"]))
                    .map_err(|_| protocol_error())?;
                if self.tools.insert(name.into(), format!("{:x}", Sha256::digest(jcs))).is_some() {
                    return Err(protocol_error());
                }
            }
            let Some(cursor) = page["nextCursor"].as_str() else { return Ok(()); };
            params = json!({"cursor": cursor});
        }
        Err(protocol_error())
    }

    pub(crate) fn require_tool(&self, name: &str) -> io::Result<()> {
        if !SCHEMAS.iter().any(|(t, h)| *t == name && self.tools.get(name).is_some_and(|v| v == h)) {
            return Err(invalid("This Visa tool has changed or is unavailable."));
        }
        Ok(())
    }

    pub(crate) async fn tool(&mut self, name: &str, args: Value) -> io::Result<Value> {
        self.require_tool(name)?;
        let response = self.rpc("tools/call", json!({"name": name, "arguments": args})).await?;
        let data = &response["structuredContent"];
        if matches!(name, "status" | "act" | "pay")
            && args.get("idempotency_key").or(args.get("operation")).is_some()
            && data["code"] == "owner_declined"
            && data["next"] == "stop"
        {
            return Ok(data.clone());
        }
        if name == "pay"
            && ((data["code"] == "invalid_request" && data["detail"] == "card_checkout_look")
                || data.get("card_question").is_some())
        {
            return Ok(data.clone());
        }
        if response["isError"] == true || data["ok"] == false || data.get("code").is_some() || data.get("error").is_some() {
            return Err(invalid(match data["code"].as_str().unwrap_or("") {
                "owner_declined" => "You declined the request in Visa.",
                "update_required" => "Visa CLI needs an update. Run Update Visa CLI in Overview.",
                "grant_required" => "This agent has no active spending approval. Reconnect it in the Visa Console.",
                "agent_inactive" | "setup_required" => "Check your original agent in Visa before continuing.",
                "expired" => "The Visa request expired. Check its status.",
                "limit_reached" => "This amount exceeds your Visa spending limit or daily limit.",
                "over_max" => "The cost is higher than the maximum amount you approved.",
                "wallet_funds_insufficient" => "Your Visa OUSD wallet does not hold enough for this amount.",
                "blocked" => "Visa refused this request. Nothing was charged or sent.",
                "merchant_unsupported" => "This merchant or checkout page is not supported for Visa card pay yet.",
                "conflict" => "This task or payment changed in Visa. Refresh status before trying again.",
                "outcome_unknown" => "The result is not confirmed yet. Check status before trying anything else.",
                "rate_limited" => "Visa is limiting requests. Try again later.",
                "local_keystore" => "Visa could not access the system keychain.",
                _ => "Visa could not complete this step. Check its status before continuing.",
            }));
        }
        if !data["next"].is_string() || !data["turn"].is_string() { return Err(protocol_error()); }
        Ok(data.clone())
    }
}

// The owner link is transient. Do not persist it in a draft, journal or diagnostic.
pub(crate) fn owner_link(data: &Value) -> Option<String> {
    const POINTERS: &[&str] = &[
        "/approval_url", "/setup_url", "/owner_url", "/owner/url", "/setup/owner_url", "/connect_url",
        "/approval/url", "/connection/url", "/setup/url", "/connection/approval_url",
        "/continuation/url", "/card_purchase/approval/url", "/payment/approval/url",
        "/waiting_on/approval_url", "/waiting_on/url", "/url",
    ];
    POINTERS.iter().find_map(|key| data.pointer(key)?.as_str().map(str::to_owned))
}

pub(crate) fn response_meta(envelope: &Value, include_link: bool) -> Response {
    let ans = envelope.get("operation").filter(|o| o.is_object()).unwrap_or(envelope);
    Response {
        link: include_link.then(|| owner_link(ans).or_else(|| owner_link(envelope))).flatten(),
        checklist: checklist_lines(ans).or_else(|| checklist_lines(envelope)).unwrap_or_default(),
        retry_after_seconds: ans["retry_after_seconds"].as_u64().or(envelope["retry_after_seconds"].as_u64()),
        message: ans["say"].as_str().or(envelope["say"].as_str())
            .or(ans["message"].as_str()).or(envelope["message"].as_str()).map(str::to_owned),
        ..Response::default()
    }
}

pub(crate) fn checklist_lines(data: &Value) -> Option<Vec<String>> {
    let raw = data.get("show")?;
    let clean = |s: &str| {
        let t: String = s.chars().filter(|c| !c.is_control()).take(240).collect();
        (!t.trim().is_empty()).then_some(t)
    };
    let lines: Vec<String> = if let Some(arr) = raw.as_array() {
        arr.iter().filter_map(Value::as_str).filter_map(clean).take(12).collect()
    } else if let Some(text) = raw.as_str() {
        text.lines().filter_map(clean).take(12).collect()
    } else {
        return None;
    };
    (!lines.is_empty()).then_some(lines)
}

fn parse_cap_bucket(val: &Value) -> Option<DailyCapBucket> {
    let state = val["state"].as_str()?.to_owned();
    let remaining_micros = val["remaining_micros"]
        .as_str().and_then(|s| s.parse::<u64>().ok())
        .or(val["remaining_micros"].as_u64());
    let available_at = val["available_at"].as_str().map(str::to_owned);
    Some(DailyCapBucket { state, remaining_micros, available_at })
}

fn parse_daily_cap(data: &Value) -> Option<DailyCapHeadroom> {
    let dch = data.pointer("/money/daily_cap_headroom")?;
    Some(DailyCapHeadroom {
        owner: parse_cap_bucket(&dch["owner"])?,
        agent: parse_cap_bucket(&dch["agent"])?,
        agent_source: dch.pointer("/agent/source").and_then(Value::as_str).map(str::to_owned),
        observed_at: dch["observed_at"].as_str().map(str::to_owned),
    })
}

fn parse_owner_steps(data: &Value) -> Vec<OwnerStep> {
    data["owner_steps"].as_array().into_iter().flatten().take(8).filter_map(|step| {
        let message = step["message"].as_str()?.trim();
        if message.is_empty() { return None; }
        let url = step["url"].as_str().filter(|u| valid_handoff_url(u, true)).map(str::to_owned);
        Some(OwnerStep {
            capability: step["capability"].as_str().unwrap_or("account").to_owned(),
            message: message.chars().take(240).collect(),
            url,
            due_at: step["due_at"].as_str().map(str::to_owned),
        })
    }).collect()
}

fn account(data: &Value, prior: Option<&Account>) -> io::Result<Account> {
    let agent = &data["agent"];
    let id = agent["id"].as_str().or(agent["agent_id"].as_str()).or(agent["tap_agent_id"].as_str()).ok_or_else(protocol_error)?;
    let wallet = (data["wallet_context"]["chain_id"].as_u64() == Some(4217))
        .then(|| data["wallet_context"]["account_address"].as_str()).flatten().unwrap_or_default();
    let micros = |k: &str| data["money"][k].as_str().and_then(|v| v.parse::<u64>().ok());
    if data["connected"] != true || id.is_empty() || id.len() > 128
        || agent["lifecycle"].as_str().is_some_and(|s| s != "active")
        || prior.is_some_and(|b| {
            b.agent != id
                || (b.wallet != wallet && (!b.wallet.is_empty() || !crate::vault::is_valid_evm_address(wallet)))
        })
    {
        return Err(invalid("Could not verify the original Visa agent and wallet."));
    }
    Ok(Account {
        agent: id.into(),
        name: agent["name"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(id).into(),
        wallet: wallet.into(),
        directory: agent["directory"].as_str().or(agent["directory_origin"].as_str()).map(str::to_owned)
            .or_else(|| agent["tap_agent_id"].as_str().filter(|s| !s.is_empty()).map(|s| format!("ID {s} · Environment unverified")))
            .unwrap_or_else(|| "Unverified".into()),
        balance: micros("balance_micros"),
        allowance: micros("authorization_remaining_micros"),
        daily_cap: parse_daily_cap(data),
        owner_steps: parse_owner_steps(data),
        refreshed: chrono::Utc::now().timestamp(),
    })
}

pub(crate) async fn read(
    data_dir: &Path, request: &Request, binding: Option<&Account>, query: &str,
    allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<Response> {
    let command = &request.command;
    let current = || allowed() && request.epoch == Some(epoch());
    let allowed = &current;
    let mut cancel = CANCEL.subscribe();
    let _session = SESSION.try_lock().map_err(|_| invalid("Another Visa request is still active."))?;
    let install = locate()?;
    if current_node_dist().is_none() || !install.node_verified || !install.dependencies_verified || install.fingerprint.is_empty() {
        return Err(invalid("This Visa CLI installation has not been verified for live launch on this device."));
    }
    if !allowed() || cancel.has_changed().unwrap_or(true) || (binding.is_none() && *command != Command::Connect) {
        return Err(invalid("Review the connection before continuing."));
    }
    let home = data_dir.join("visa/runtime");
    reject_symlink_path(&home)?;
    make_owner_only_dir(&home)?;
    let mut cmd = tokio::process::Command::new(install.node);
    cmd.arg(install.entry).current_dir(&home).env_clear().env("HOME", &home).env("VISA_CLI_HOME", home.join("visa"))
        .envs([
            ("VISA_CLI_RUNTIME", "Cloak"), ("VISA_SUPPRESS_BROWSER", "1"), ("VISA_RUNTIME_CUSTODY_PROFILE", "os"),
            ("VISA_AUTO_UPDATE", "off"), ("VISA_TEMPO_NETWORK", "mainnet"), ("VISA_AUTH_URL", TARGET),
            ("VISA_CLI_NO_CRASH_REPORTS", "1"),
        ])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(not(windows))]
    cmd.env("PATH", "/usr/bin:/bin");
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn()?;
    let mut client = Client {
        input: child.stdin.take().ok_or_else(protocol_error)?,
        output: BufReader::new(child.stdout.take().ok_or_else(protocol_error)?),
        next: 0, tools: BTreeMap::new(), allowed,
    };
    let call = async {
        client.negotiate().await?;
        let args = binding.map_or_else(|| json!({}), |b| json!({"agent": b.agent}));
        let mut status = client.tool("status", args.clone()).await?;
        if *command == Command::Connect && binding.is_none() && status["connected"] != true {
            if status["turn"] == "owner" {
                return Ok(Response {
                    link: owner_link(&status),
                    message: Some("Finish the existing setup in Visa, then choose Continue setup.".into()),
                    ..Response::default()
                });
            }
            if status["next"] != "connect" && status["next"] != "call_again" {
                return Err(invalid(match status.pointer("/setup/reason").and_then(Value::as_str) {
                    Some("expired") => "Setup expired. Open Visa to restart setup.",
                    Some("declined") => "Setup was declined in Visa. No new request was sent.",
                    _ => "Check the pending setup in Visa.",
                }));
            }
            let setup = client.tool("connect", json!({})).await?;
            if setup["state"] != "connected" && (setup["turn"] == "owner" || setup["next"] == "call_again") {
                let link = owner_link(&setup);
                let msg = if link.is_some() {
                    "Review Cloak in Visa. After approval, return here and choose Continue setup."
                } else {
                    "Visa is still waiting. Check your Visa Console, then choose Continue setup."
                };
                return Ok(Response { link, message: Some(msg.into()), ..Response::default() });
            }
            status = client.tool("status", args).await?;
        }
        let mut active = account(&status, binding)?;
        if binding.is_none() {
            let verified = client.tool("status", json!({"agent": active.agent})).await?;
            active = account(&verified, Some(&active))?;
        }
        let mut result = Response::default();
        match command {
            Command::Find | Command::IncludeAll => {
                result.search = Some(tasks::find(&mut client, &active.agent, query, *command == Command::IncludeAll).await?);
            }
            Command::Submit | Command::Check => {
                result = tasks::worker(data_dir, &mut client, request, &active, allowed).await?;
            }
            Command::Settle => {
                result = tasks::settle_task(data_dir, &mut client, request, &active).await?;
            }
            Command::PostCampaign => {
                let Some(ActionSpec::PostCampaign(draft)) = &request.extra else {
                    return Err(invalid("Enter campaign details before posting."));
                };
                result = campaigns::post_campaign(data_dir, &mut client, request, &active, draft, allowed).await?;
            }
            Command::CheckCampaign => {
                result = campaigns::check_campaign(data_dir, &mut client, request, &active).await?;
            }
            Command::CampaignStatus => {
                let Some(ActionSpec::CampaignStatus { task_id }) = &request.extra else {
                    return Err(invalid("Choose a posted campaign to inspect."));
                };
                result = campaigns::campaign_status(&mut client, &active, task_id).await?;
            }
            Command::ManageCampaign => {
                let Some(ActionSpec::ManageCampaign(spec)) = &request.extra else {
                    return Err(invalid("Choose a campaign action before continuing."));
                };
                result = campaigns::manage_campaign(data_dir, &mut client, request, &active, spec).await?;
            }
            Command::CardPay => {
                let Some(ActionSpec::CardPay(spec)) = &request.extra else {
                    return Err(invalid("Enter checkout details before starting card pay."));
                };
                result = card_pay::start_or_resume(data_dir, &mut client, request, &active, spec, allowed).await?;
            }
            Command::CheckCardPay => {
                result = card_pay::check_or_collect(data_dir, &mut client, request, &active).await?;
            }
            Command::CardCheckoutResult => {
                let Some(ActionSpec::CardOutcome(spec)) = &request.extra else {
                    return Err(invalid("Choose a checkout result to report."));
                };
                result = card_pay::report_outcome(data_dir, &mut client, request, &active, spec).await?;
            }
            Command::CancelPayment => {
                result = card_pay::cancel_payment(data_dir, &mut client, request, &active).await?;
            }
            Command::Connect | Command::Refresh => {
                result.checklist = checklist_lines(&status).unwrap_or_default();
                result.message = status["say"].as_str().map(str::to_owned);
            }
            Command::State | Command::Inspect | Command::Install | Command::Enable
            | Command::Disable | Command::Disconnect | Command::Save | Command::Stage
            | Command::ClearFiles | Command::Compose | Command::Review
            | Command::RecordPayout | Command::DismissProposal => {}
        }
        result.account = Some(active);
        Ok(result)
    };
    let result = tokio::select! {
        _ = cancel.changed() => Err(invalid("Visa stopped. Check status before continuing.")),
        outcome = timeout(Duration::from_secs(30), call) => outcome
            .unwrap_or_else(|_| Err(invalid("Visa did not respond. Check status before continuing."))),
    };
    drop(client);
    if timeout(Duration::from_millis(300), child.wait()).await.is_err() { let _ = child.kill().await; }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_handoff_url_enforces_origin_and_paths() {
        assert!(valid_handoff_url(
            "https://app.visacli.sh/connect/abc",
            false
        ));
        assert!(valid_handoff_url(
            "https://app.visacli.sh/approve/op-1",
            true
        ));
        assert!(valid_handoff_url(
            "https://app.visacli.sh/protected-agent",
            false
        ));
        assert!(!valid_handoff_url(
            "https://app.visacli.sh/protected-agent",
            true
        ));
        assert!(!valid_handoff_url(
            "http://app.visacli.sh/connect/abc",
            false
        ));
        assert!(!valid_handoff_url(
            "https://evil.example/connect/abc",
            false
        ));
        assert!(!valid_handoff_url(
            "https://user@app.visacli.sh/connect/abc",
            false
        ));
        assert!(!valid_handoff_url(
            "https://app.visacli.sh:8443/connect/abc",
            false
        ));
        assert!(!valid_handoff_url("https://app.visacli.sh/wallet", true));
    }

    #[test]
    fn runtime_state_serializes_as_expected() {
        assert_eq!(
            serde_json::to_value(RuntimeState::DependenciesDrifted).unwrap(),
            json!("dependenciesDrifted")
        );
        assert_eq!(
            serde_json::to_value(RuntimeState::NotInstalled).unwrap(),
            json!("notInstalled")
        );
        assert_eq!(
            serde_json::to_value(RuntimeState::Ready).unwrap(),
            json!("ready")
        );
        let report = make_inspection(
            RuntimeState::DependenciesDrifted,
            Some("5.1.2".into()),
            Some("abc".into()),
            (true, true, false),
            true,
            "Sync needed",
        );
        assert!(!report.ready);
        assert!(report.can_install);
        assert_eq!(report.expected_version, "5.1.2");
    }

    #[test]
    fn locked_manifest_pins_exact_version() {
        let pkg: Value = serde_json::from_str(LOCKED_PACKAGE_JSON).unwrap();
        assert_eq!(pkg["dependencies"]["@visa/cli"], VERSION);
        let lock: Value = serde_json::from_str(LOCKED_PACKAGE_LOCK).unwrap();
        assert_eq!(lock["lockfileVersion"], 3);
        assert!(
            lock["packages"]["node_modules/@visa/cli"]["integrity"]
                .as_str()
                .is_some_and(|s| s.starts_with("sha512-"))
        );
    }

    #[test]
    fn epoch_advances_monotonically_on_stop() {
        let before = epoch();
        stop();
        assert_eq!(epoch(), before.wrapping_add(1));
    }

    #[test]
    fn account_validation_rejects_mismatch_and_inactive() {
        let valid = json!({
            "connected": true,
            "agent": {
                "id": "agent-1",
                "name": "Cloak Worker",
                "lifecycle": "active",
                "directory": "production"
            },
            "wallet_context": {
                "chain_id": 4217,
                "account_address": "0x1111111111111111111111111111111111111111"
            },
            "money": {
                "balance_micros": "1500000",
                "authorization_remaining_micros": "0"
            }
        });
        let first = account(&valid, None).unwrap();
        assert_eq!(first.balance, Some(1_500_000));
        assert_eq!(first.directory, "production");

        let mut drifted = valid.clone();
        drifted["agent"]["id"] = json!("agent-2");
        assert!(account(&drifted, Some(&first)).is_err());

        let mut paused = valid;
        paused["agent"]["lifecycle"] = json!("paused");
        assert!(account(&paused, None).is_err());
    }
}
