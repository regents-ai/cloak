use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(not(windows))]
use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload};
#[cfg(not(windows))]
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
#[cfg(not(windows))]
use pbkdf2::pbkdf2_hmac;
#[cfg(not(windows))]
use rand::RngCore;
use serde::{Deserialize, Serialize};
#[cfg(not(windows))]
use sha2::Sha512;
use thiserror::Error;
use uuid::Uuid;
#[cfg(not(windows))]
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("Cloak couldn't read or save a file. Check free space, then try again.")]
    Io(#[from] io::Error),
    #[error("Cloak couldn't lock or unlock a saved secret. Try again.")]
    Crypto(String),
    #[error("Cloak couldn't keep a file private to your account. Try again.")]
    Permissions(String),
}

/// Returns the user's home directory across Windows, macOS, and Linux.
pub fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.trim().is_empty()
        {
            return Some(PathBuf::from(profile));
        }
        if let (Ok(drive), Ok(path)) = (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
            let combined = format!("{drive}{path}");
            if !combined.trim().is_empty() {
                return Some(PathBuf::from(combined));
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

/// Default owner-only application support directory for Cloak state, audit logs, and ledgers.
pub fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
            && !local_app_data.trim().is_empty()
        {
            return PathBuf::from(local_app_data).join("Regents").join("Cloak");
        }
        user_home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".cloak")
    }
    #[cfg(target_os = "macos")]
    {
        user_home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("Application Support")
            .join("Regents Cloak")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("regents-cloak");
        }
        user_home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("share")
            .join("regents-cloak")
    }
}

/// Default owner-only user configuration directory (`$XDG_CONFIG_HOME/regents-cloak` on Linux).
pub fn default_config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(app_data) = std::env::var("APPDATA")
            && !app_data.trim().is_empty()
        {
            return PathBuf::from(app_data).join("Regents").join("Cloak");
        }
        default_data_dir()
    }
    #[cfg(target_os = "macos")]
    {
        default_data_dir()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("regents-cloak");
        }
        user_home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("regents-cloak")
    }
}

/// Default owner-only runtime socket directory (`$XDG_RUNTIME_DIR/regents-cloak` on Linux,
/// falling back to `<data_dir>/run` when `XDG_RUNTIME_DIR` is unset).
pub fn default_runtime_dir() -> PathBuf {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg_runtime) = std::env::var("XDG_RUNTIME_DIR")
            && !xdg_runtime.trim().is_empty()
        {
            return PathBuf::from(xdg_runtime).join("regents-cloak");
        }
        default_data_dir().join("run")
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        default_data_dir().join("run")
    }
}

/// Creates `dir` (and parents) and applies owner-only permissions:
/// - Unix: `0o700`
/// - Windows: protected owner-only DACL via `SetNamedSecurityInfoW` granting `GENERIC_ALL`
///   exclusively to the current user SID (with inheritance stripped).
pub fn make_owner_only_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    {
        windows_impl::set_owner_only_dacl(dir, true)?;
    }
    Ok(())
}

/// The per-boot directory is private to the owner and readable by the Windows
/// Host Compute Service. Both entries inherit onto the two staged boot files.
#[cfg(windows)]
pub(crate) fn set_hyperv_boot_directory_permissions(dir: &Path) -> io::Result<()> {
    windows_impl::set_private_dacl(dir, true, true)
}

/// Applies owner-only permissions to an existing file (`0o600` on Unix, protected owner-only
/// DACL on Windows).
pub fn set_owner_only_file_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(windows)]
    {
        windows_impl::set_owner_only_dacl(path, false)?;
    }
    Ok(())
}

/// Atomically writes `data` to `path` with owner-only permissions (`0o600` on Unix,
/// owner-only DACL on Windows) using a same-directory temp file + `sync_all()` + atomic replace.
pub fn write_owner_only_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    make_owner_only_dir(parent)?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cloak-data");
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));

    let write_result = (|| -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        set_owner_only_file_permissions(&tmp_path)?;
        atomic_replace(&tmp_path, path)?;
        // Re-assert owner-only ACL on destination (defense-in-depth on Windows NTFS).
        #[cfg(windows)]
        {
            let _ = set_owner_only_file_permissions(path);
        }
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_result
}

/// Appends a single UTF-8/binary line plus trailing `\n` to an owner-only file.
pub fn append_owner_only_line(path: &Path, line: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    make_owner_only_dir(parent)?;

    let existed = path.exists();
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(line)?;
    if !line.ends_with(b"\n") {
        file.write_all(b"\n")?;
    }
    file.flush()?;
    drop(file);
    if !existed {
        set_owner_only_file_permissions(path)?;
    }
    Ok(())
}

fn atomic_replace(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::rename(src, dst)
    }
    #[cfg(windows)]
    {
        windows_impl::move_file_replace(src, dst)
    }
}

/// Honest reporting of the cryptographic backing protecting `SecretStore` at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretBacking {
    /// Windows DPAPI (`CryptProtectData`, current-user scope).
    WindowsDpapi,
    /// Freedesktop Secret Service (`org.freedesktop.secrets`, e.g. GNOME Keyring / KWallet).
    SecretService,
    /// Explicit passphrase-derived master key (PBKDF2-HMAC-SHA512 + ChaCha20-Poly1305).
    PassphraseDerived,
    /// Owner-only (`0o600`) local 256-bit key file (`CLKSEC01`).
    LocalKeyFile,
}

impl SecretBacking {
    pub const fn label(self) -> &'static str {
        match self {
            Self::WindowsDpapi => "Windows DPAPI",
            Self::SecretService => "Linux Secret Service",
            Self::PassphraseDerived => "Passphrase-derived key",
            Self::LocalKeyFile => "Owner-only key file (0600)",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::WindowsDpapi => {
                "Protected by Windows DPAPI bound to the current Windows user account."
            }
            Self::SecretService => {
                "Master key stored in your Linux desktop keyring (org.freedesktop.secrets)."
            }
            Self::PassphraseDerived => {
                "Master key derived on demand from your recovery passphrase (PBKDF2-HMAC-SHA512)."
            }
            Self::LocalKeyFile => {
                "Encrypted with an owner-only (0600) local key file on disk (no OS keyring active)."
            }
        }
    }

    pub const fn is_os_managed(self) -> bool {
        matches!(self, Self::WindowsDpapi | Self::SecretService)
    }
}

#[cfg(not(windows))]
enum UnixSecretMode {
    /// Prefer Freedesktop Secret Service on Linux when compiled with `linux-keyring` and
    /// reachable over the session D-Bus; otherwise fall back to `0o600` local key file.
    Auto,
    /// Fail-closed mode requiring Freedesktop Secret Service (`CLKSEC02`).
    RequireSecretService,
    /// Explicit owner-only `0o600` local key file (`CLKSEC01`).
    LocalKeyFile,
    /// Explicit passphrase-derived master key (`CLKSEC03`, PBKDF2-HMAC-SHA512).
    Passphrase {
        passphrase: Zeroizing<String>,
        rounds: u32,
    },
}

/// Cross-platform OS-bound secret encryption for sensitive material at rest.
///
/// - On **Windows**: uses native DPAPI (`CryptProtectData` / `CryptUnprotectData`,
///   current-user scope, `CRYPTPROTECT_UI_FORBIDDEN`) bound to the current Windows user account.
/// - On **Linux**: supports Freedesktop Secret Service (`CLKSEC02` via `oo7` when built with
///   the `linux-keyring` feature and reachable), passphrase-derived keys (`CLKSEC03`), and
///   owner-only (`0o600`) local key file fallback (`CLKSEC01`), with transparent read migration
///   from `CLKSEC01` and honest [`SecretBacking`] reporting.
/// - On **macOS / other Unix**: uses owner-only (`0o600`) local master key (`CLKSEC01`) or
///   explicit passphrase-derived key (`CLKSEC03`) with `ChaCha20-Poly1305` and AAD binding.
pub struct SecretStore {
    #[cfg_attr(windows, allow(dead_code))]
    key_dir: PathBuf,
    #[cfg(not(windows))]
    mode: UnixSecretMode,
}

impl SecretStore {
    pub const DEFAULT_PASSPHRASE_ROUNDS: u32 = 600_000;
    pub const MIN_PASSPHRASE_ROUNDS: u32 = 100_000;
    pub const MAX_PASSPHRASE_ROUNDS: u32 = 5_000_000;
    pub const MIN_PASSPHRASE_LENGTH: usize = 12;

    pub fn new(key_dir: impl Into<PathBuf>) -> Self {
        Self {
            key_dir: key_dir.into(),
            #[cfg(not(windows))]
            mode: UnixSecretMode::Auto,
        }
    }

    pub fn default_store() -> Self {
        Self::new(default_data_dir())
    }

    /// Creates a `SecretStore` explicitly backed by the owner-only (`0o600`) local key file
    /// on Unix (on Windows, DPAPI is always used).
    pub fn with_local_key_file(key_dir: impl Into<PathBuf>) -> Self {
        Self {
            key_dir: key_dir.into(),
            #[cfg(not(windows))]
            mode: UnixSecretMode::LocalKeyFile,
        }
    }

    /// Creates a `SecretStore` that requires Freedesktop Secret Service (`org.freedesktop.secrets`)
    /// and fails closed if unavailable (on Windows, DPAPI is used).
    pub fn with_required_secret_service(key_dir: impl Into<PathBuf>) -> Self {
        Self {
            key_dir: key_dir.into(),
            #[cfg(not(windows))]
            mode: UnixSecretMode::RequireSecretService,
        }
    }

    /// Creates a `SecretStore` backed by a passphrase-derived master key (`PBKDF2-HMAC-SHA512`,
    /// 600,000 rounds) on Unix/headless Linux. Rejects passphrases shorter than 12 characters.
    pub fn with_passphrase(
        key_dir: impl Into<PathBuf>,
        passphrase: impl Into<String>,
    ) -> Result<Self, StorageError> {
        Self::with_passphrase_rounds(key_dir, passphrase, Self::DEFAULT_PASSPHRASE_ROUNDS)
    }

    /// Creates a passphrase-backed `SecretStore` with an explicit PBKDF2 round count
    /// (clamped to `[100_000, 5_000_000]`).
    pub fn with_passphrase_rounds(
        key_dir: impl Into<PathBuf>,
        passphrase: impl Into<String>,
        rounds: u32,
    ) -> Result<Self, StorageError> {
        let pass = passphrase.into();
        if pass.trim().chars().count() < Self::MIN_PASSPHRASE_LENGTH {
            return Err(StorageError::Crypto(format!(
                "passphrase must be at least {} characters",
                Self::MIN_PASSPHRASE_LENGTH
            )));
        }
        if !(Self::MIN_PASSPHRASE_ROUNDS..=Self::MAX_PASSPHRASE_ROUNDS).contains(&rounds) {
            return Err(StorageError::Crypto(
                "PBKDF2 round count out of allowed range".to_string(),
            ));
        }
        #[cfg(windows)]
        {
            let _ = (pass, rounds);
            Ok(Self {
                key_dir: key_dir.into(),
            })
        }
        #[cfg(not(windows))]
        {
            Ok(Self {
                key_dir: key_dir.into(),
                mode: UnixSecretMode::Passphrase {
                    passphrase: Zeroizing::new(pass),
                    rounds,
                },
            })
        }
    }

    /// Reports whether Freedesktop Secret Service (`org.freedesktop.secrets`) is reachable in
    /// the current Linux session. Always `false` on Windows, macOS, or builds without `linux-keyring`.
    pub fn is_secret_service_available() -> bool {
        #[cfg(all(target_os = "linux", feature = "linux-keyring"))]
        {
            linux_keyring_impl::probe_available()
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-keyring")))]
        {
            false
        }
    }

    /// Honestly reports which cryptographic backing this `SecretStore` uses for new writes.
    pub fn backing(&self) -> SecretBacking {
        #[cfg(windows)]
        {
            SecretBacking::WindowsDpapi
        }
        #[cfg(not(windows))]
        {
            match &self.mode {
                UnixSecretMode::LocalKeyFile => SecretBacking::LocalKeyFile,
                UnixSecretMode::Passphrase { .. } => SecretBacking::PassphraseDerived,
                UnixSecretMode::RequireSecretService => SecretBacking::SecretService,
                UnixSecretMode::Auto => {
                    if Self::is_secret_service_available() {
                        SecretBacking::SecretService
                    } else {
                        SecretBacking::LocalKeyFile
                    }
                }
            }
        }
    }

    pub fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        #[cfg(windows)]
        {
            windows_impl::dpapi_protect(plaintext, entropy)
        }
        #[cfg(not(windows))]
        {
            self.unix_protect(plaintext, entropy)
        }
    }

    pub fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        #[cfg(windows)]
        {
            windows_impl::dpapi_unprotect(ciphertext, entropy)
        }
        #[cfg(not(windows))]
        {
            self.unix_unprotect(ciphertext, entropy)
        }
    }

    #[cfg(not(windows))]
    const UNIX_MAGIC_LOCAL: &'static [u8; 8] = b"CLKSEC01";
    #[cfg(not(windows))]
    const UNIX_MAGIC_SECRET_SERVICE: &'static [u8; 8] = b"CLKSEC02";
    #[cfg(not(windows))]
    const UNIX_MAGIC_PASSPHRASE: &'static [u8; 8] = b"CLKSEC03";

    #[cfg(not(windows))]
    fn unix_key_path(&self) -> PathBuf {
        self.key_dir.join(".cloak-secret-key")
    }

    #[cfg(not(windows))]
    fn load_or_create_unix_key(&self) -> Result<[u8; 32], StorageError> {
        let path = self.unix_key_path();
        if path.exists() {
            let bytes = fs::read(&path)?;
            if bytes.len() != 32 {
                return Err(StorageError::Crypto(
                    "local secret master key has invalid length".to_string(),
                ));
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        write_owner_only_atomically(&path, &key)?;
        Ok(key)
    }

    #[cfg(not(windows))]
    fn load_or_create_secret_service_key(&self) -> Result<[u8; 32], StorageError> {
        #[cfg(all(target_os = "linux", feature = "linux-keyring"))]
        {
            linux_keyring_impl::load_or_create_master_key(&self.key_dir)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-keyring")))]
        {
            Err(StorageError::Crypto(
                "Freedesktop Secret Service (org.freedesktop.secrets) is unavailable in this session; choose a passphrase or owner-only local key file explicitly."
                    .to_string(),
            ))
        }
    }

    #[cfg(not(windows))]
    fn seal_with_key(
        magic: &[u8; 8],
        key: &mut [u8; 32],
        plaintext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, StorageError> {
        let cipher = ChaCha20Poly1305::new_from_slice(key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        key.zeroize();

        let mut nonce_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let sealed = cipher
            .encrypt(nonce, Payload { msg: plaintext, aad })
            .map_err(|_| StorageError::Crypto("encryption failed".to_string()))?;

        let mut out = Vec::with_capacity(magic.len() + 12 + sealed.len());
        out.extend_from_slice(magic);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    #[cfg(not(windows))]
    fn open_with_key(
        key: &mut [u8; 32],
        nonce_bytes: &[u8],
        body: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, StorageError> {
        let cipher = ChaCha20Poly1305::new_from_slice(key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        key.zeroize();

        let nonce = Nonce::from_slice(nonce_bytes);
        cipher
            .decrypt(nonce, Payload { msg: body, aad })
            .map_err(|_| StorageError::Crypto("authentication failed".to_string()))
    }

    #[cfg(not(windows))]
    fn derive_passphrase_key(passphrase: &str, salt: &[u8; 32], rounds: u32) -> [u8; 32] {
        let mut key = [0u8; 32];
        pbkdf2_hmac::<Sha512>(passphrase.as_bytes(), salt, rounds, &mut key);
        key
    }

    #[cfg(not(windows))]
    fn passphrase_aad(entropy: &[u8], rounds: u32, salt: &[u8; 32]) -> Vec<u8> {
        let mut aad = Vec::with_capacity(entropy.len() + 10 + 4 + 32);
        aad.extend_from_slice(entropy);
        aad.extend_from_slice(b"|CLKSEC03|");
        aad.extend_from_slice(&rounds.to_be_bytes());
        aad.extend_from_slice(salt);
        aad
    }

    #[cfg(not(windows))]
    fn unix_protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        match &self.mode {
            UnixSecretMode::LocalKeyFile => {
                let mut key = self.load_or_create_unix_key()?;
                Self::seal_with_key(Self::UNIX_MAGIC_LOCAL, &mut key, plaintext, entropy)
            }
            UnixSecretMode::RequireSecretService => {
                let mut key = self.load_or_create_secret_service_key()?;
                Self::seal_with_key(Self::UNIX_MAGIC_SECRET_SERVICE, &mut key, plaintext, entropy)
            }
            UnixSecretMode::Auto => {
                if Self::is_secret_service_available()
                    && let Ok(mut key) = self.load_or_create_secret_service_key()
                {
                    return Self::seal_with_key(
                        Self::UNIX_MAGIC_SECRET_SERVICE,
                        &mut key,
                        plaintext,
                        entropy,
                    );
                }
                let mut key = self.load_or_create_unix_key()?;
                Self::seal_with_key(Self::UNIX_MAGIC_LOCAL, &mut key, plaintext, entropy)
            }
            UnixSecretMode::Passphrase { passphrase, rounds } => {
                let mut salt = [0u8; 32];
                OsRng.fill_bytes(&mut salt);
                let mut key = Self::derive_passphrase_key(passphrase.as_str(), &salt, *rounds);
                let cipher = ChaCha20Poly1305::new_from_slice(&key)
                    .map_err(|e| StorageError::Crypto(e.to_string()))?;
                key.zeroize();

                let mut nonce_bytes = [0u8; 12];
                OsRng.fill_bytes(&mut nonce_bytes);
                let nonce = Nonce::from_slice(&nonce_bytes);
                let aad = Self::passphrase_aad(entropy, *rounds, &salt);
                let sealed = cipher
                    .encrypt(
                        nonce,
                        Payload {
                            msg: plaintext,
                            aad: &aad,
                        },
                    )
                    .map_err(|_| StorageError::Crypto("encryption failed".to_string()))?;

                let mut out = Vec::with_capacity(8 + 4 + 32 + 12 + sealed.len());
                out.extend_from_slice(Self::UNIX_MAGIC_PASSPHRASE);
                out.extend_from_slice(&rounds.to_be_bytes());
                out.extend_from_slice(&salt);
                out.extend_from_slice(&nonce_bytes);
                out.extend_from_slice(&sealed);
                Ok(out)
            }
        }
    }

    #[cfg(not(windows))]
    fn unix_unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        if ciphertext.len() < 8 {
            return Err(StorageError::Crypto(
                "invalid secret envelope header".to_string(),
            ));
        }
        let magic = &ciphertext[..8];
        if magic == Self::UNIX_MAGIC_LOCAL {
            let header_len = 8 + 12;
            if ciphertext.len() < header_len + 16 {
                return Err(StorageError::Crypto(
                    "invalid secret envelope header".to_string(),
                ));
            }
            // Transparent read migration: allow opening existing CLKSEC01 envelopes using the
            // local key file even when new writes target Secret Service.
            let mut key = self.load_or_create_unix_key()?;
            Self::open_with_key(&mut key, &ciphertext[8..header_len], &ciphertext[header_len..], entropy)
        } else if magic == Self::UNIX_MAGIC_SECRET_SERVICE {
            let header_len = 8 + 12;
            if ciphertext.len() < header_len + 16 {
                return Err(StorageError::Crypto(
                    "invalid secret envelope header".to_string(),
                ));
            }
            let mut key = self.load_or_create_secret_service_key()?;
            Self::open_with_key(&mut key, &ciphertext[8..header_len], &ciphertext[header_len..], entropy)
        } else if magic == Self::UNIX_MAGIC_PASSPHRASE {
            let header_len = 8 + 4 + 32 + 12;
            if ciphertext.len() < header_len + 16 {
                return Err(StorageError::Crypto(
                    "invalid secret envelope header".to_string(),
                ));
            }
            let UnixSecretMode::Passphrase { passphrase, .. } = &self.mode else {
                return Err(StorageError::Crypto(
                    "passphrase required to unlock CLKSEC03 secret envelope".to_string(),
                ));
            };
            let rounds = u32::from_be_bytes([
                ciphertext[8],
                ciphertext[9],
                ciphertext[10],
                ciphertext[11],
            ]);
            if !(Self::MIN_PASSPHRASE_ROUNDS..=Self::MAX_PASSPHRASE_ROUNDS).contains(&rounds) {
                return Err(StorageError::Crypto(
                    "invalid PBKDF2 round count in secret envelope".to_string(),
                ));
            }
            let mut salt = [0u8; 32];
            salt.copy_from_slice(&ciphertext[12..44]);
            let nonce_bytes = &ciphertext[44..56];
            let body = &ciphertext[56..];
            let mut key = Self::derive_passphrase_key(passphrase.as_str(), &salt, rounds);
            let aad = Self::passphrase_aad(entropy, rounds, &salt);
            Self::open_with_key(&mut key, nonce_bytes, body, &aad)
        } else {
            Err(StorageError::Crypto(
                "invalid secret envelope header".to_string(),
            ))
        }
    }
}

#[cfg(all(target_os = "linux", feature = "linux-keyring"))]
mod linux_keyring_impl {
    use std::path::Path;

    use chacha20poly1305::aead::OsRng;
    use rand::RngCore;
    use sha2::{Digest, Sha256};

    use super::StorageError;

    const APP_ID: &str = "sh.regents.cloak";

    fn store_id(key_dir: &Path) -> String {
        let canonical = key_dir
            .canonicalize()
            .unwrap_or_else(|_| key_dir.to_path_buf());
        let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
        hex::encode(digest)
    }

    fn run_async<T, F>(fut: F) -> Result<T, StorageError>
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T, StorageError>> + Send + 'static,
    {
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| StorageError::Crypto(format!("keyring runtime failed: {e}")))?;
            rt.block_on(fut)
        })
        .join()
        .map_err(|_| StorageError::Crypto("keyring worker thread panicked".to_string()))?
    }

    pub fn probe_available() -> bool {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return false;
        }
        run_async(async {
            let keyring = oo7::Keyring::new()
                .await
                .map_err(|e| StorageError::Crypto(e.to_string()))?;
            keyring
                .unlock()
                .await
                .map_err(|e| StorageError::Crypto(e.to_string()))?;
            Ok(true)
        })
        .unwrap_or(false)
    }

    pub fn load_or_create_master_key(key_dir: &Path) -> Result<[u8; 32], StorageError> {
        let id = store_id(key_dir);
        run_async(async move {
            let keyring = oo7::Keyring::new()
                .await
                .map_err(|e| StorageError::Crypto(format!("Secret Service unavailable: {e}")))?;
            keyring
                .unlock()
                .await
                .map_err(|e| StorageError::Crypto(format!("Secret Service unlock failed: {e}")))?;

            let attrs = vec![
                ("application".to_string(), APP_ID.to_string()),
                ("purpose".to_string(), "master-key".to_string()),
                ("store_id".to_string(), id),
            ];
            let items = keyring
                .search_items(&attrs)
                .await
                .map_err(|e| StorageError::Crypto(format!("Secret Service lookup failed: {e}")))?;
            for item in items {
                let secret = item.secret().await.map_err(|e| {
                    StorageError::Crypto(format!("Secret Service read failed: {e}"))
                })?;
                if secret.as_bytes().len() == 32 {
                    let mut key = [0u8; 32];
                    key.copy_from_slice(secret.as_bytes());
                    return Ok(key);
                }
            }

            let mut key = [0u8; 32];
            OsRng.fill_bytes(&mut key);
            keyring
                .create_item(
                    "Regents Cloak Master Key",
                    &attrs,
                    &key[..],
                    true,
                )
                .await
                .map_err(|e| StorageError::Crypto(format!("Secret Service write failed: {e}")))?;
            Ok(key)
        })
    }
}

#[cfg(windows)]
pub(crate) use windows_impl::{current_user_sid_string, runs_as_this_account};

#[cfg(windows)]
mod windows_impl {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_SUCCESS, GENERIC_ALL, HANDLE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidA, EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SET_ACCESS,
        SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows_sys::Win32::Security::{
        ACL, CONTAINER_INHERIT_ACE, CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetTokenInformation,
        NO_INHERITANCE, OBJECT_INHERIT_ACE, PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY,
        SECURITY_MAX_SID_SIZE, TOKEN_USER, TokenUser, WinLocalSystemSid,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        MoveFileExW,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use zeroize::Zeroize;

    use super::StorageError;

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn move_file_replace(src: &Path, dst: &Path) -> io::Result<()> {
        let src_w = to_wide_null(src.as_os_str());
        let dst_w = to_wide_null(dst.as_os_str());
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn set_owner_only_dacl(path: &Path, is_dir: bool) -> io::Result<()> {
        set_private_dacl(path, is_dir, false)
    }

    // TokenUser returns a pointer into its caller-owned, pointer-aligned buffer.
    struct ProcessUser(Vec<usize>);

    impl ProcessUser {
        fn sid(&self) -> windows_sys::Win32::Security::PSID {
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }
    }

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    /// The account `process` runs as.
    fn process_user(process: HANDLE) -> io::Result<ProcessUser> {
        unsafe {
            let mut token: HANDLE = ptr::null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let _guard = HandleGuard(token);

            let mut needed: u32 = 0;
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
            if needed == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut buf = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
            if GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(ProcessUser(buf))
        }
    }

    /// Whether the process `pid` runs as the same account as this one.
    pub(crate) fn runs_as_this_account(pid: u32) -> io::Result<bool> {
        let this = process_user(unsafe { GetCurrentProcess() })?;
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _guard = HandleGuard(process);
        let that = process_user(process)?;
        Ok(unsafe { EqualSid(this.sid(), that.sid()) } != 0)
    }

    pub(crate) fn current_user_sid_string() -> io::Result<String> {
        let user = process_user(unsafe { GetCurrentProcess() })?;
        unsafe {
            let mut text = ptr::null_mut();
            if ConvertSidToStringSidA(user.sid(), &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            // Windows returns an allocated, NUL-terminated ASCII SID.
            let sid = std::ffi::CStr::from_ptr(text.cast())
                .to_string_lossy()
                .into_owned();
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    pub(super) fn set_private_dacl(path: &Path, is_dir: bool, hyperv_boot: bool) -> io::Result<()> {
        let user = process_user(unsafe { GetCurrentProcess() })?;
        let user_sid = user.sid();
        unsafe {
            let ea = EXPLICIT_ACCESS_W {
                grfAccessPermissions: GENERIC_ALL,
                grfAccessMode: SET_ACCESS,
                grfInheritance: if is_dir {
                    OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
                } else {
                    NO_INHERITANCE
                },
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: ptr::null_mut(),
                    MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_USER,
                    ptstrName: user_sid.cast(),
                },
            };

            let mut entries = [ea; 2];
            let mut entry_count = 1;
            let mut system_sid = [0u32; SECURITY_MAX_SID_SIZE as usize / size_of::<u32>()];
            if hyperv_boot {
                let mut size = SECURITY_MAX_SID_SIZE;
                let sid = system_sid.as_mut_ptr().cast();
                if CreateWellKnownSid(WinLocalSystemSid, ptr::null_mut(), sid, &mut size) == 0 {
                    return Err(io::Error::last_os_error());
                }
                if EqualSid(user_sid, sid) == 0 {
                    entries[1] = EXPLICIT_ACCESS_W {
                        grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                        Trustee: TRUSTEE_W {
                            ptstrName: sid.cast(),
                            ..ea.Trustee
                        },
                        ..ea
                    };
                    entry_count = 2;
                }
            }
            let mut dacl: *mut ACL = ptr::null_mut();
            let acl_status = SetEntriesInAclW(entry_count, entries.as_ptr(), ptr::null(), &mut dacl);
            if acl_status != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(acl_status as i32));
            }
            struct LocalFreeGuard(*mut ACL);
            impl Drop for LocalFreeGuard {
                fn drop(&mut self) {
                    if !self.0.is_null() {
                        unsafe {
                            LocalFree(self.0.cast());
                        }
                    }
                }
            }
            let _acl_guard = LocalFreeGuard(dacl);

            let wide_path = to_wide_null(path.as_os_str());
            let sec_status = SetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            );
            if sec_status != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(sec_status as i32));
            }
            Ok(())
        }
    }

    pub fn dpapi_protect(plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        let len_u32 = u32::try_from(plaintext.len())
            .map_err(|_| StorageError::Crypto("plaintext exceeds DPAPI limit".to_string()))?;
        let ent_len_u32 = u32::try_from(entropy.len())
            .map_err(|_| StorageError::Crypto("entropy exceeds DPAPI limit".to_string()))?;

        let mut in_copy = plaintext.to_vec();
        let mut ent_copy = entropy.to_vec();
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: len_u32,
            pbData: if in_copy.is_empty() {
                ptr::null_mut()
            } else {
                in_copy.as_mut_ptr()
            },
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: ent_len_u32,
            pbData: if ent_copy.is_empty() {
                ptr::null_mut()
            } else {
                ent_copy.as_mut_ptr()
            },
        };
        let entropy_ptr = if ent_copy.is_empty() {
            ptr::null()
        } else {
            &entropy_blob as *const _
        };
        let mut data_out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptProtectData(
                &data_in,
                ptr::null(),
                entropy_ptr,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        };
        in_copy.zeroize();
        ent_copy.zeroize();

        if ok == 0 {
            return Err(StorageError::Crypto(format!(
                "DPAPI CryptProtectData failed: {}",
                io::Error::last_os_error()
            )));
        }

        let out = unsafe {
            let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
            let vec = slice.to_vec();
            LocalFree(data_out.pbData.cast());
            vec
        };
        Ok(out)
    }

    pub fn dpapi_unprotect(ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        let len_u32 = u32::try_from(ciphertext.len())
            .map_err(|_| StorageError::Crypto("ciphertext exceeds DPAPI limit".to_string()))?;
        let ent_len_u32 = u32::try_from(entropy.len())
            .map_err(|_| StorageError::Crypto("entropy exceeds DPAPI limit".to_string()))?;

        let mut in_copy = ciphertext.to_vec();
        let mut ent_copy = entropy.to_vec();
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: len_u32,
            pbData: if in_copy.is_empty() {
                ptr::null_mut()
            } else {
                in_copy.as_mut_ptr()
            },
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: ent_len_u32,
            pbData: if ent_copy.is_empty() {
                ptr::null_mut()
            } else {
                ent_copy.as_mut_ptr()
            },
        };
        let entropy_ptr = if ent_copy.is_empty() {
            ptr::null()
        } else {
            &entropy_blob as *const _
        };
        let mut data_out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptUnprotectData(
                &data_in,
                ptr::null_mut(),
                entropy_ptr,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        };
        ent_copy.zeroize();

        if ok == 0 {
            return Err(StorageError::Crypto(format!(
                "DPAPI CryptUnprotectData failed: {}",
                io::Error::last_os_error()
            )));
        }

        let out = unsafe {
            let slice = std::slice::from_raw_parts_mut(data_out.pbData, data_out.cbData as usize);
            let vec = slice.to_vec();
            slice.zeroize();
            LocalFree(data_out.pbData.cast());
            vec
        };
        Ok(out)
    }

    pub struct WinJobHandle(pub HANDLE);

    // SAFETY: Windows Job Object kernel handles are kernel-synchronized and may be moved or
    // dropped on any thread; all operations are performed exclusively through Win32 syscalls.
    unsafe impl Send for WinJobHandle {}
    unsafe impl Sync for WinJobHandle {}

    impl Drop for WinJobHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
                self.0 = ptr::null_mut();
            }
        }
    }

    pub const WORKER_JOB_LIMIT_FLAGS: u32 = {
        use windows_sys::Win32::System::JobObjects::{
            JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
    };

    pub const WORKER_JOB_UI_RESTRICTIONS: u32 = {
        use windows_sys::Win32::System::JobObjects::{
            JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
            JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS,
            JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
            JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        };
        JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_EXITWINDOWS
            | JOB_OBJECT_UILIMIT_GLOBALATOMS
            | JOB_OBJECT_UILIMIT_HANDLES
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
    };

    pub fn create_kill_on_close_job() -> io::Result<WinJobHandle> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOBOBJECT_BASIC_UI_RESTRICTIONS,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        };

        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = WinJobHandle(job);

        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        // Explicitly omit BREAKAWAY_OK / SILENT_BREAKAWAY_OK so workers cannot escape the job.
        info.BasicLimitInformation.LimitFlags = WORKER_JOB_LIMIT_FLAGS;
        let ok = unsafe {
            SetInformationJobObject(
                handle.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        // Prevent headless worker processes (llama-server, tor, cloak-sender, cloak-near,
        // cloak-wallet, cloak-handoff) from reading/writing the clipboard, accessing outside
        // USER32 window handles, switching desktops, modifying system parameters, or shutting down.
        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: WORKER_JOB_UI_RESTRICTIONS,
        };
        let ui_ok = unsafe {
            SetInformationJobObject(
                handle.0,
                JobObjectBasicUIRestrictions,
                (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            )
        };
        if ui_ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(handle)
    }

    #[cfg(test)]
    pub fn query_job_restrictions(job: &WinJobHandle) -> io::Result<(u32, u32)> {
        use windows_sys::Win32::System::JobObjects::{
            JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation,
            QueryInformationJobObject,
        };

        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            QueryInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut ui: JOBOBJECT_BASIC_UI_RESTRICTIONS = unsafe { std::mem::zeroed() };
        let ui_ok = unsafe {
            QueryInformationJobObject(
                job.0,
                JobObjectBasicUIRestrictions,
                (&mut ui as *mut JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
                ptr::null_mut(),
            )
        };
        if ui_ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((info.BasicLimitInformation.LimitFlags, ui.UIRestrictionsClass))
    }

    pub fn assign_pid_to_job(job: &WinJobHandle, pid: u32) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };

        let proc_handle = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if proc_handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ok = unsafe { AssignProcessToJobObject(job.0, proc_handle) };
        let err = io::Error::last_os_error();
        unsafe {
            CloseHandle(proc_handle);
        }
        if ok == 0 {
            return Err(err);
        }
        Ok(())
    }
}

/// A process's program and arguments, as `Command` holds them.
pub fn command_line(cmd: &std::process::Command) -> Vec<String> {
    std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|word| word.to_string_lossy().into_owned())
        .collect()
}

/// Honest summary of the active OS child-worker containment primitives enforced
/// on managed helpers (`llama-server`, `tor`, `cloak-sender`, `cloak-near`, `cloak-wallet`).
pub const fn worker_sandbox_posture_summary() -> &'static str {
    #[cfg(windows)]
    {
        "Win32 Job Object (KILL_ON_JOB_CLOSE + DIE_ON_UNHANDLED_EXCEPTION + 8 UI/clipboard isolation limits) + AppContainer offline media worker"
    }
    #[cfg(target_os = "linux")]
    {
        "PR_SET_PDEATHSIG(SIGKILL) + PR_SET_NO_NEW_PRIVS + process-group teardown (+ bubblewrap/Landlock where enabled)"
    }
    #[cfg(all(not(windows), not(target_os = "linux")))]
    {
        "Explicit process supervision + kill-on-drop"
    }
}

/// Configures a child `Command` on Linux so the kernel immediately delivers `SIGKILL`
/// (`PR_SET_PDEATHSIG`) if the parent dies, drops future privilege escalation (`PR_SET_NO_NEW_PRIVS`),
/// and places the child in its own process group (`setpgid(0, 0)`) so [`ProcessJobObject`] can
/// cleanly tear down any grandchildren on drop.
///
/// No-op on Windows (handled by hardened Win32 Job Objects) and macOS.
pub fn configure_child_death_signal(cmd: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;

        let parent_pid = unsafe { libc::getpid() };
        // SAFETY: `setpgid`, `prctl`, `getppid`, and `_exit` are async-signal-safe syscalls.
        unsafe {
            cmd.pre_exec(move || {
                let _ = libc::setpgid(0, 0);
                // Prevent spawned workers from ever gaining privileges via setuid or file capabilities.
                if libc::prctl(
                    libc::PR_SET_NO_NEW_PRIVS,
                    1 as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                ) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                if libc::prctl(
                    libc::PR_SET_PDEATHSIG,
                    libc::SIGKILL as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                ) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                // Guard the classic fork-before-prctl race: if our parent already exited before
                // PR_SET_PDEATHSIG was installed, terminate immediately instead of leaking.
                if libc::getppid() != parent_pid {
                    libc::_exit(128 + libc::SIGKILL);
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cmd;
    }
}

/// Cross-platform child-process lifetime guard.
///
/// - On **Windows**: wraps a Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
///   so managed daemons (`tor.exe`, `llama-server.exe`, `cloak-sender.exe`) terminate immediately
///   if the parent exits or crashes.
/// - On **Linux**: tracks child PIDs and tears down each child's process group (`kill(-pid, SIGKILL)`)
///   plus direct PID on drop, pairing with [`configure_child_death_signal`] (`PR_SET_PDEATHSIG(SIGKILL)`)
///   so managed helpers cannot orphan on parent crash or teardown.
/// - On **macOS / other Unix**: acts as a lightweight handle while child lifecycles are bounded
///   by explicit kill-on-drop and controller signals.
pub struct ProcessJobObject {
    #[cfg(windows)]
    inner: windows_impl::WinJobHandle,
    #[cfg(target_os = "linux")]
    pids: std::sync::Mutex<Vec<u32>>,
}

impl std::fmt::Debug for ProcessJobObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessJobObject").finish()
    }
}

impl ProcessJobObject {
    /// Creates a new Job Object configured to kill assigned processes on close.
    pub fn new_kill_on_close() -> io::Result<Self> {
        #[cfg(windows)]
        {
            Ok(Self {
                inner: windows_impl::create_kill_on_close_job()?,
            })
        }
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                pids: std::sync::Mutex::new(Vec::new()),
            })
        }
        #[cfg(all(not(windows), not(target_os = "linux")))]
        {
            Ok(Self {})
        }
    }

    /// Assigns an existing child process ID to this Job Object.
    pub fn assign_pid(&self, pid: u32) -> io::Result<()> {
        #[cfg(windows)]
        {
            windows_impl::assign_pid_to_job(&self.inner, pid)
        }
        #[cfg(target_os = "linux")]
        {
            if pid <= 1 || pid > i32::MAX as u32 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("refusing to track unsafe PID {pid}"),
                ));
            }
            let mut guard = self.pids.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.contains(&pid) {
                guard.push(pid);
            }
            Ok(())
        }
        #[cfg(all(not(windows), not(target_os = "linux")))]
        {
            let _ = pid;
            Ok(())
        }
    }

    /// Immediately terminates all tracked child process groups (used on drop on Linux).
    pub fn terminate_all(&self) {
        #[cfg(target_os = "linux")]
        {
            let pids = {
                let mut guard = self.pids.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *guard)
            };
            for pid in pids {
                if pid > 1 && pid <= i32::MAX as u32 {
                    let raw = pid as libc::pid_t;
                    // SAFETY: raw > 1 so `-raw` targets strictly the child's process group.
                    unsafe {
                        let _ = libc::kill(-raw, libc::SIGKILL);
                        let _ = libc::kill(raw, libc::SIGKILL);
                    }
                }
            }
        }
    }

    /// Creates a Job Object and immediately assigns `pid` to it.
    pub fn attach_pid(pid: u32) -> io::Result<Self> {
        let job = Self::new_kill_on_close()?;
        job.assign_pid(pid)?;
        Ok(job)
    }
}

#[cfg(target_os = "linux")]
impl Drop for ProcessJobObject {
    fn drop(&mut self) {
        self.terminate_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_owner_only_write_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("config.json");
        write_owner_only_atomically(&target, br#"{"ok":true}"#).unwrap();
        assert_eq!(fs::read(&target).unwrap(), br#"{"ok":true}"#);

        // Overwrite atomically.
        write_owner_only_atomically(&target, br#"{"ok":2}"#).unwrap();
        assert_eq!(fs::read(&target).unwrap(), br#"{"ok":2}"#);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(target.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }

    #[test]
    fn secret_store_roundtrip_and_entropy_binding() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::new(dir.path());
        let secret = b"cloak-test-secret-material-1234";
        let entropy = b"regents-cloak-v1";

        let sealed = store.protect(secret, entropy).unwrap();
        assert_ne!(sealed, secret);
        assert_eq!(store.unprotect(&sealed, entropy).unwrap(), secret);
        assert!(store.unprotect(&sealed, b"wrong-entropy").is_err());
    }

    #[test]
    fn secret_backing_reports_honestly_and_supports_passphrase_and_migration() {
        let dir = tempfile::tempdir().unwrap();
        let entropy = b"cloak-backing-test";
        let payload = b"sensitive-key-material-0x1234";

        // Explicit local key file backing (`CLKSEC01` on Unix, DPAPI on Windows).
        let local_store = SecretStore::with_local_key_file(dir.path());
        #[cfg(windows)]
        assert_eq!(local_store.backing(), SecretBacking::WindowsDpapi);
        #[cfg(not(windows))]
        assert_eq!(local_store.backing(), SecretBacking::LocalKeyFile);

        let sealed_v1 = local_store.protect(payload, entropy).unwrap();
        #[cfg(not(windows))]
        assert!(sealed_v1.starts_with(b"CLKSEC01"));

        // Default auto store can transparently open existing `CLKSEC01` envelopes.
        let auto_store = SecretStore::new(dir.path());
        assert_eq!(auto_store.unprotect(&sealed_v1, entropy).unwrap(), payload);

        // Passphrase-derived backing rejects short passphrases and verifies wrong passphrases.
        assert!(SecretStore::with_passphrase(dir.path(), "short").is_err());

        let pass_store = SecretStore::with_passphrase_rounds(
            dir.path(),
            "correct-horse-battery-staple",
            SecretStore::MIN_PASSPHRASE_ROUNDS,
        )
        .unwrap();
        #[cfg(windows)]
        assert_eq!(pass_store.backing(), SecretBacking::WindowsDpapi);
        #[cfg(not(windows))]
        {
            assert_eq!(pass_store.backing(), SecretBacking::PassphraseDerived);
            assert!(!pass_store.backing().is_os_managed());
            let sealed_v3 = pass_store.protect(payload, entropy).unwrap();
            assert!(sealed_v3.starts_with(b"CLKSEC03"));
            assert_eq!(pass_store.unprotect(&sealed_v3, entropy).unwrap(), payload);
            assert!(pass_store.unprotect(&sealed_v3, b"wrong-aad").is_err());

            let wrong_pass = SecretStore::with_passphrase_rounds(
                dir.path(),
                "different-valid-passphrase-99",
                SecretStore::MIN_PASSPHRASE_ROUNDS,
            )
            .unwrap();
            assert!(wrong_pass.unprotect(&sealed_v3, entropy).is_err());
            assert!(local_store.unprotect(&sealed_v3, entropy).is_err());

            // Fail-closed SecretService store refuses to silently downgrade when unavailable.
            if !SecretStore::is_secret_service_available() {
                let strict = SecretStore::with_required_secret_service(dir.path());
                assert_eq!(strict.backing(), SecretBacking::SecretService);
                assert!(strict.protect(payload, entropy).is_err());
            }
        }
    }

    #[test]
    fn default_xdg_dirs_and_child_death_signal_helper() {
        assert!(!default_data_dir().as_os_str().is_empty());
        assert!(!default_config_dir().as_os_str().is_empty());
        assert!(!default_runtime_dir().as_os_str().is_empty());

        let mut cmd = Command::new("true");
        configure_child_death_signal(&mut cmd);
        let job = ProcessJobObject::new_kill_on_close().unwrap();
        job.terminate_all();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_process_job_object_kills_child_process_group_on_drop() {
        let mut cmd = Command::new("sleep");
        cmd.arg("60");
        configure_child_death_signal(&mut cmd);
        let mut child = cmd.spawn().expect("spawn sleep");
        let pid = child.id();
        {
            let job = ProcessJobObject::attach_pid(pid).expect("attach pid");
            assert!(job.assign_pid(0).is_err());
            assert!(job.assign_pid(1).is_err());
        } // drop kills process group with SIGKILL
        let status = child.wait().expect("reap killed child");
        assert!(!status.success());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_child_death_signal_enforces_no_new_privs() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "grep '^NoNewPrivs:' /proc/self/status"]);
        configure_child_death_signal(&mut cmd);
        let output = cmd.output().expect("run child to inspect NoNewPrivs");
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("NoNewPrivs:\t1"),
            "expected NoNewPrivs: 1 in /proc/self/status, got: {stdout:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_process_job_object_enforces_kill_on_close_and_ui_isolation() {
        let job = ProcessJobObject::new_kill_on_close().expect("create hardened job object");
        let (limits, ui) =
            windows_impl::query_job_restrictions(&job.inner).expect("query job restrictions");
        assert_eq!(
            limits & windows_impl::WORKER_JOB_LIMIT_FLAGS,
            windows_impl::WORKER_JOB_LIMIT_FLAGS,
            "expected KILL_ON_JOB_CLOSE and DIE_ON_UNHANDLED_EXCEPTION"
        );
        assert_eq!(
            ui & windows_impl::WORKER_JOB_UI_RESTRICTIONS,
            windows_impl::WORKER_JOB_UI_RESTRICTIONS,
            "expected all 8 UI/clipboard isolation limits"
        );
    }
}
