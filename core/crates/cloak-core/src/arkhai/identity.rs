//! SCM buyer identity and RFC 9421 market signatures.
use std::{fmt, io::Read, path::Path};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::{self, Ed25519KeyPair, KeyPair},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{ArkhaiError, ensure};
use crate::vault::{VaultIdentityEntry, WalletRecoveryVault};
use crate::{
    colony_crypto::{personal_message_digest, recover_address_from_digest},
    storage,
};

pub const REQUEST_PROFILE: &str = "arkhai.market-request-signature.v3";
pub const RESPONSE_PROFILE: &str = "arkhai.market-response-signature.v3";
pub const SIGNATURE_LABEL: &str = "market";
pub const RESPONSE_MAX_SKEW_SECS: i64 = 300;
pub const DESCRIPTOR_PATH: &str = "/.well-known/arkhai/registry-descriptor.json";
pub const DESCRIPTOR_OPERATION: &str = "registry.descriptor.read";
const KEY_FILE: &str = "arkhai_identity.key";
pub const VAULT_IDENTITY_KIND: &str = "arkhai_scm_ed25519";
type Headers = Vec<(&'static str, String)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScmScheme {
    Ed25519,
    Eip191,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScmPrincipal {
    pub scheme: ScmScheme,
    pub identifier: String,
}

impl ScmPrincipal {
    pub fn parse(text: &str) -> Result<Self, ArkhaiError> {
        let (scheme, id) = text.split_once(':').ok_or_else(invalid)?;
        let scheme = ScmScheme::deserialize(serde_json::Value::String(scheme.into()))
            .map_err(|_| invalid())?;
        let principal = Self {
            scheme,
            identifier: id.into(),
        };
        principal.validate()?;
        Ok(principal)
    }
    pub fn principal_text(&self) -> String {
        let scheme = match self.scheme {
            ScmScheme::Ed25519 => "ed25519",
            ScmScheme::Eip191 => "eip191",
        };
        format!("{scheme}:{}", self.identifier)
    }
    pub fn validate(&self) -> Result<(), ArkhaiError> {
        let id = &self.identifier;
        let valid = match self.scheme {
            ScmScheme::Ed25519 => {
                id.len() == 43
                    && URL_SAFE_NO_PAD
                        .decode(id)
                        .is_ok_and(|pk| pk.len() == 32 && URL_SAFE_NO_PAD.encode(pk) == *id)
            }
            ScmScheme::Eip191 => {
                id.len() == 42
                    && id.starts_with("0x")
                    && id[2..]
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            }
        };
        ensure(valid, "signature_invalid", "Invalid SCM principal.")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmBuyerIdentity {
    pub scheme: ScmScheme,
    pub identifier: String,
    pub principal: String,
    pub storage: String,
}

pub struct ScmEd25519Signer(Ed25519KeyPair, ScmPrincipal);

impl fmt::Debug for ScmEd25519Signer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.1, f)
    }
}

impl ScmEd25519Signer {
    pub fn from_seed(seed: [u8; 32]) -> Result<Self, ArkhaiError> {
        let key =
            Ed25519KeyPair::from_seed_unchecked(&*Zeroizing::new(seed)).map_err(|_| invalid())?;
        let identifier = URL_SAFE_NO_PAD.encode(key.public_key().as_ref());
        Ok(Self(
            key,
            ScmPrincipal {
                scheme: ScmScheme::Ed25519,
                identifier,
            },
        ))
    }
    pub fn from_base64url_seed(text: &str) -> Result<Self, ArkhaiError> {
        let mut buf = Zeroizing::new([0u8; 33]);
        ensure(
            text.len() == 43 && URL_SAFE_NO_PAD.decode_slice(text, &mut *buf) == Ok(32),
            "identity_invalid",
            "Invalid SCM buyer key.",
        )?;
        let mut seed = Zeroizing::new([0u8; 32]);
        seed.copy_from_slice(&buf[..32]);
        let encoded = Zeroizing::new(URL_SAFE_NO_PAD.encode(&seed[..]));
        ensure(
            encoded.as_str() == text,
            "identity_invalid",
            "Invalid SCM buyer key.",
        )?;
        Self::from_seed(*seed)
    }
    pub fn generate() -> Result<(Self, Zeroizing<String>), ArkhaiError> {
        let mut seed = Zeroizing::new([0; 32]);
        SystemRandom::new()
            .fill(&mut *seed)
            .map_err(|_| ArkhaiError::coded("identity_error", "Cannot generate buyer key."))?;
        Ok((
            Self::from_seed(*seed)?,
            Zeroizing::new(URL_SAFE_NO_PAD.encode(&seed[..])),
        ))
    }
    pub fn principal(&self) -> &ScmPrincipal {
        &self.1
    }
    pub fn public_identity(&self) -> ScmBuyerIdentity {
        ScmBuyerIdentity {
            scheme: self.1.scheme,
            identifier: self.1.identifier.clone(),
            principal: self.1.principal_text(),
            storage: "ownerOnlyKeyFile".into(),
        }
    }
    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.0
            .sign(msg)
            .as_ref()
            .try_into()
            .expect("Ed25519 signature length")
    }
}

pub fn load_signer(data_dir: &Path) -> Result<Option<ScmEd25519Signer>, ArkhaiError> {
    read_identity(data_dir, |signer, _| signer)
}

fn read_identity<T>(
    data_dir: &Path,
    use_key: impl FnOnce(ScmEd25519Signer, &str) -> T,
) -> Result<Option<T>, ArkhaiError> {
    let Some((mut file, meta)) =
        storage::open_regular_file_no_follow(&data_dir.join(KEY_FILE), "SCM buyer key")?
    else {
        return Ok(None);
    };
    #[cfg(unix)]
    ensure(
        std::os::unix::fs::MetadataExt::mode(&meta) & 0o077 == 0,
        "identity_invalid",
        "Buyer key must be owner-only.",
    )?;
    ensure(
        meta.len() == 43,
        "identity_invalid",
        "Invalid buyer key length.",
    )?;
    let mut seed = Zeroizing::new([0; 43]);
    file.read_exact(&mut *seed)?;
    let text = std::str::from_utf8(&*seed).map_err(|_| invalid())?;
    Ok(Some(use_key(
        ScmEd25519Signer::from_base64url_seed(text)?,
        text,
    )))
}

pub fn export_vault_identity(data_dir: &Path) -> Result<Option<VaultIdentityEntry>, ArkhaiError> {
    read_identity(data_dir, |signer, seed| VaultIdentityEntry {
        kind: VAULT_IDENTITY_KIND.into(),
        principal: signer.public_identity().principal,
        seed_base64url: seed.into(),
    })
}

pub(crate) fn validate_vault_identity(entry: &VaultIdentityEntry) -> Result<(), ArkhaiError> {
    ensure(
        entry.kind == VAULT_IDENTITY_KIND,
        "identity_invalid",
        "Unknown backup identity kind.",
    )?;
    let signer = ScmEd25519Signer::from_base64url_seed(&entry.seed_base64url)?;
    ensure(
        signer.public_identity().principal == entry.principal,
        "identity_invalid",
        "SCM key does not match its identity.",
    )
}

pub fn import_vault_identity(
    data_dir: &Path,
    entry: &VaultIdentityEntry,
) -> Result<bool, ArkhaiError> {
    validate_vault_identity(entry)?;
    let path = data_dir.join(KEY_FILE);
    storage::with_file_lock(&path, || {
        if let Some(local) = load_public_identity(data_dir)? {
            ensure(
                local.principal == entry.principal,
                "identity_conflict",
                "A different buyer identity is already present.",
            )?;
            return Ok(false);
        }
        storage::reject_symlink_path(&path)?;
        storage::write_owner_only_atomically(&path, entry.seed_base64url.as_bytes())?;
        Ok(true)
    })
}

pub fn load_public_identity(data_dir: &Path) -> Result<Option<ScmBuyerIdentity>, ArkhaiError> {
    Ok(load_signer(data_dir)?.map(|s| s.public_identity()))
}

fn create_identity(path: &Path) -> Result<ScmBuyerIdentity, ArkhaiError> {
    storage::reject_symlink_path(path)?;
    let (signer, seed) = ScmEd25519Signer::generate()?;
    storage::write_owner_only_atomically(path, seed.as_bytes())?;
    Ok(signer.public_identity())
}

pub fn ensure_identity(data_dir: &Path) -> Result<(ScmBuyerIdentity, bool), ArkhaiError> {
    let path = data_dir.join(KEY_FILE);
    storage::with_file_lock(&path, || match load_public_identity(data_dir)? {
        Some(id) => Ok((id, false)),
        None => Ok((create_identity(&path)?, true)),
    })
}

pub fn rotate_identity(data_dir: &Path) -> Result<(ScmBuyerIdentity, Option<String>), ArkhaiError> {
    let path = data_dir.join(KEY_FILE);
    storage::with_file_lock(&path, || {
        let old = load_public_identity(data_dir)?.map(|id| id.principal);
        Ok((create_identity(&path)?, old))
    })
}

fn save_verified_backup(
    dest: &Path,
    entry: &VaultIdentityEntry,
    passphrase: &str,
) -> Result<(), ArkhaiError> {
    let sealed = WalletRecoveryVault::seal_with_identities(
        &[],
        std::slice::from_ref(entry),
        passphrase,
        WalletRecoveryVault::DEFAULT_ROUNDS,
        chrono::Utc::now(),
    )
    .map_err(|e| ArkhaiError::coded("backup_error", e.to_string()))?;
    crate::credentials::EncryptedCredentialStore::save_verified_backup(dest, &sealed, passphrase)
        .map_err(|e| ArkhaiError::coded("backup_error", e.to_string()))
}

/// Creates or rotates the active SCM Ed25519 identity behind verified `.cloakvault` backup(s).
/// Rotation requires an exact `expected_prior` match and saves `<stem>-previous.cloakvault`.
pub fn create_identity_with_backup(
    data_dir: &Path,
    expected_prior: Option<&str>,
    destination: &Path,
    passphrase: &str,
) -> Result<ScmBuyerIdentity, ArkhaiError> {
    let key_path = data_dir.join(KEY_FILE);
    storage::reject_symlink_path(&key_path)?;
    let reserved = destination
        .file_name()
        .and_then(|name| name.to_str())
        .is_none_or(|name| {
            name.eq_ignore_ascii_case(KEY_FILE)
                || name.eq_ignore_ascii_case(".arkhai_identity.key.lock")
        });
    ensure(
        !reserved,
        "backup_path_invalid",
        "Choose a different backup filename.",
    )?;
    let prior = export_vault_identity(data_dir)?;
    let conflict = || {
        ArkhaiError::coded(
            "identity_conflict",
            "Arkhai identity changed. Refresh and try again.",
        )
    };
    if prior.as_ref().map(|e| e.principal.as_str()) != expected_prior {
        return Err(conflict());
    }
    let (signer, seed) = ScmEd25519Signer::generate()?;
    let public = signer.public_identity();
    let new_entry = VaultIdentityEntry {
        kind: VAULT_IDENTITY_KIND.into(),
        principal: public.principal.clone(),
        seed_base64url: seed.as_str().to_owned(),
    };
    if let Some(entry) = prior {
        let mut name = destination
            .file_stem()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ArkhaiError::coded("backup_path_invalid", "Invalid filename."))?
            .to_os_string();
        name.push("-previous.cloakvault");
        let prior_path = destination.with_file_name(name);
        save_verified_backup(&prior_path, &entry, passphrase)?;
    }
    save_verified_backup(destination, &new_entry, passphrase)?;

    storage::with_file_lock(&key_path, || {
        storage::reject_symlink_path(&key_path)?;
        let live = load_public_identity(data_dir)?.map(|id| id.principal);
        if live.as_deref() != expected_prior {
            return Err(conflict());
        }
        storage::write_owner_only_atomically(&key_path, seed.as_bytes())?;
        Ok(public)
    })
}

pub fn retire_identity(data_dir: &Path) -> Result<bool, ArkhaiError> {
    let path = data_dir.join(KEY_FILE);
    if path
        .symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(false);
    }
    storage::with_file_lock(&path, || {
        let Some(file) = storage::open_verified_regular_file(
            &path,
            storage::FileAccess::WriteForRemoval,
            "SCM buyer key",
        )?
        else {
            return Ok(false);
        };
        #[cfg(unix)]
        ensure(
            std::os::unix::fs::MetadataExt::mode(&file.metadata()?) & 0o077 == 0,
            "identity_invalid",
            "Buyer key must be owner-only.",
        )?;
        storage::remove_verified_file(&path, file)?;
        Ok(true)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3RequestBinding {
    pub method: String,
    pub operation: String,
    pub resource: Option<String>,
    pub request_id: String,
}

pub struct V3SignRequest<'a> {
    pub role: &'a str,
    pub method: &'a str,
    pub operation: &'a str,
    pub resource: Option<&'a str>,
    pub query: &'a str,
    pub audience: &'a [ScmPrincipal],
    pub body: &'a [u8],
    pub request_id: &'a str,
    pub origin: u64,
    pub created: u64,
    pub account: Option<&'a str>,
}

pub fn encode_query(items: &[(&str, &str)]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(items.iter().copied())
        .finish();
    format!(
        "?{}",
        encoded
            .replace('+', "%20")
            .replace('*', "%2A")
            .replace("%7E", "~")
    )
}

pub fn content_digest_sha256(body: &[u8]) -> String {
    format!("sha-256=:{}:", STANDARD.encode(Sha256::digest(body)))
}

fn valid_request_value(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.bytes().all(|b| (b' '..=b'~').contains(&b))
}

pub fn build_public_request(
    method: &str,
    operation: &str,
) -> Result<(Headers, V3RequestBinding), ArkhaiError> {
    if !valid_request_value(operation) {
        return Err(invalid());
    }
    let request_id = Uuid::new_v4().simple().to_string();
    let headers = vec![
        ("Market-Operation", operation.into()),
        ("Market-Request-ID", request_id.clone()),
    ];
    Ok((
        headers,
        V3RequestBinding {
            method: method.to_ascii_uppercase(),
            operation: operation.into(),
            resource: None,
            request_id,
        },
    ))
}

fn invalid() -> ArkhaiError {
    ArkhaiError::coded("signature_invalid", "SCM signature verification failed.")
}

// The same ordered components define both the coverage declaration and the signed bytes.
fn signature_base(
    fields: &Headers,
    profile: &str,
    key: &ScmPrincipal,
    created: u64,
) -> (String, String) {
    let mut covered = Vec::new();
    let mut base = String::new();
    for (i, (name, value)) in fields.iter().enumerate() {
        let req = if profile == RESPONSE_PROFILE && i >= 2 {
            ";req"
        } else {
            ""
        };
        let component = format!("\"{}\"{req}", name.to_ascii_lowercase());
        base.push_str(&format!("{component}: {value}\n"));
        covered.push(component);
    }
    let params = format!(
        "({});created={created};keyid=\"{}\";tag=\"{profile}\"",
        covered.join(" "),
        key.principal_text()
    );
    base.push_str(&format!("\"@signature-params\": {params}"));
    (params, base)
}

fn signed(signer: &ScmEd25519Signer, mut fields: Headers, profile: &str, created: u64) -> Headers {
    let (params, base) = signature_base(&fields, profile, signer.principal(), created);
    let sig = STANDARD.encode(signer.sign(base.as_bytes()));
    let mut headers = if profile == REQUEST_PROFILE {
        fields.split_off(2)
    } else {
        vec![fields.swap_remove(1)]
    };
    headers.push(("Signature-Input", format!("{SIGNATURE_LABEL}={params}")));
    headers.push(("Signature", format!("{SIGNATURE_LABEL}=:{sig}:")));
    headers
}

fn request_fields(method: &str, query: &str) -> Result<Headers, ArkhaiError> {
    if !query.is_empty() && !query.starts_with('?') {
        return Err(invalid());
    }
    Ok(vec![
        ("@method", method.into()),
        ("@query", if query.is_empty() { "?" } else { query }.into()),
    ])
}

pub fn sign_v3_request(
    signer: &ScmEd25519Signer,
    r: V3SignRequest<'_>,
) -> Result<(Headers, V3RequestBinding), ArkhaiError> {
    if ![r.role, r.operation, r.request_id]
        .into_iter()
        .all(valid_request_value)
    {
        return Err(invalid());
    }
    let method = r.method.to_ascii_uppercase();
    let mut fields = request_fields(&method, r.query)?;
    for p in r.audience {
        p.validate()?;
    }
    let audience = r
        .audience
        .iter()
        .map(ScmPrincipal::principal_text)
        .collect::<Vec<_>>()
        .join(", ");
    fields.extend([
        ("Market-Role", r.role.into()),
        ("Market-Operation", r.operation.into()),
    ]);
    if let Some(v) = r.resource {
        fields.push(("Market-Resource", v.into()));
    }
    fields.extend([
        ("Market-Audience", audience),
        ("Market-Request-ID", r.request_id.into()),
    ]);
    fields.push(("Market-Request-Origin", r.origin.to_string()));
    if let Some(v) = r.account {
        fields.push(("Market-Account", v.into()));
    }
    fields.push(("Content-Digest", content_digest_sha256(r.body)));
    let binding = V3RequestBinding {
        method,
        operation: r.operation.into(),
        resource: r.resource.map(str::to_owned),
        request_id: r.request_id.into(),
    };
    Ok((signed(signer, fields, REQUEST_PROFILE, r.created), binding))
}

fn response_fields(status: u16, body: &[u8], b: &V3RequestBinding) -> Headers {
    let mut fields = vec![
        ("@status", status.to_string()),
        ("Content-Digest", content_digest_sha256(body)),
        ("@method", b.method.clone()),
        ("Market-Operation", b.operation.clone()),
    ];
    if let Some(v) = &b.resource {
        fields.push(("Market-Resource", v.clone()));
    }
    fields.push(("Market-Request-ID", b.request_id.clone()));
    fields
}

pub fn sign_v3_response(
    signer: &ScmEd25519Signer,
    status: u16,
    body: &[u8],
    binding: &V3RequestBinding,
    created: u64,
) -> Result<Headers, ArkhaiError> {
    Ok(signed(
        signer,
        response_fields(status, body, binding),
        RESPONSE_PROFILE,
        created,
    ))
}

pub fn verify_principal_signature(principal: &ScmPrincipal, message: &[u8], sig: &[u8]) -> bool {
    if principal.validate().is_err() {
        return false;
    }
    match principal.scheme {
        ScmScheme::Ed25519 => URL_SAFE_NO_PAD
            .decode(&principal.identifier)
            .is_ok_and(|pk| {
                sig.len() == 64
                    && signature::UnparsedPublicKey::new(&signature::ED25519, &pk)
                        .verify(message, sig)
                        .is_ok()
            }),
        ScmScheme::Eip191 => {
            recover_address_from_digest(&personal_message_digest(message), sig, false)
                .is_ok_and(|addr| addr == principal.identifier)
        }
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Result<Option<&'a str>, ArkhaiError> {
    let mut matches = headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name));
    let value = matches.next().map(|(_, v)| v.as_str());
    if matches.next().is_some() {
        return Err(invalid());
    }
    Ok(value)
}

fn verify(
    headers: &[(String, String)],
    fields: &Headers,
    profile: &str,
) -> Result<(ScmPrincipal, i64), ArkhaiError> {
    let required = |k: &str| header(headers, k)?.ok_or_else(invalid);
    let suffix = format!(";tag=\"{profile}\"");
    let mut inputs = required("signature-input")?
        .split(',')
        .map(str::trim)
        .filter(|s| s.ends_with(&suffix));
    let (label, input) = inputs
        .next()
        .and_then(|s| s.split_once('='))
        .ok_or_else(invalid)?;
    if inputs.next().is_some() || label.is_empty() {
        return Err(invalid());
    }
    let (_, params) = input.split_once(";created=").ok_or_else(invalid)?;
    let (timestamp, key) = params.split_once(";keyid=\"").ok_or_else(invalid)?;
    let created = timestamp.parse::<u64>().map_err(|_| invalid())?;
    let principal = ScmPrincipal::parse(key.split_once('"').ok_or_else(invalid)?.0)?;
    let (canonical, base) = signature_base(fields, profile, &principal, created);
    let prefix = format!("{label}=");
    let mut signatures = required("signature")?
        .split(',')
        .filter_map(|v| v.trim().strip_prefix(&prefix));
    let encoded = signatures
        .next()
        .and_then(|v| v.strip_prefix(':')?.strip_suffix(':'))
        .ok_or_else(invalid)?;
    let sig = STANDARD.decode(encoded).map_err(|_| invalid())?;
    if input != canonical
        || signatures.next().is_some()
        || !verify_principal_signature(&principal, base.as_bytes(), &sig)
    {
        return Err(invalid());
    }
    Ok((principal, created.try_into().map_err(|_| invalid())?))
}

pub fn verify_v3_response(
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
    binding: &V3RequestBinding,
    expected: &[ScmPrincipal],
    now: i64,
    max_skew: i64,
) -> Result<ScmPrincipal, ArkhaiError> {
    let fields = response_fields(status, body, binding);
    if header(headers, "content-digest")? != Some(fields[1].1.as_str()) {
        return Err(invalid());
    }
    let (principal, created) = verify(headers, &fields, RESPONSE_PROFILE)?;
    if !expected.contains(&principal)
        || now.abs_diff(created) > u64::try_from(max_skew).map_err(|_| invalid())?
    {
        return Err(invalid());
    }
    Ok(principal)
}

pub fn verify_v3_request(
    method: &str,
    query: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<ScmPrincipal, ArkhaiError> {
    let mut fields = request_fields(method, query)?;
    for name in [
        "Market-Role",
        "Market-Operation",
        "Market-Resource",
        "Market-Audience",
        "Market-Request-ID",
        "Market-Request-Origin",
        "Market-Account",
        "Content-Digest",
    ] {
        match header(headers, name)? {
            Some(v) => fields.push((name, v.into())),
            None if matches!(name, "Market-Resource" | "Market-Account") => (),
            None => return Err(invalid()),
        }
    }
    if header(headers, "content-digest")? != Some(content_digest_sha256(body).as_str()) {
        return Err(invalid());
    }
    Ok(verify(headers, &fields, REQUEST_PROFILE)?.0)
}
