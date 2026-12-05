//! Atualizador assinado.
//!
//! O servidor publica dois arquivos:
//! - `manifest.json`: a versão nova, o canal, o prazo de validade e, por
//!   plataforma, o endereço, o tamanho e o SHA-256 do pacote;
//! - `manifest.json.sig`: a assinatura Ed25519 dos bytes exatos do manifesto,
//!   em hexadecimal.
//!
//! O navegador só aceita o manifesto se:
//! 1. a assinatura confere com uma das chaves públicas embutidas no binário;
//! 2. o canal é o do navegador;
//! 3. o prazo (`expires`) não passou, para que um servidor comprometido ou
//!    um intermediário não congele o usuário numa versão velha;
//! 4. a versão é maior que a atual, para impedir downgrade.
//!
//! O pacote baixado precisa ter o tamanho e o SHA-256 do manifesto antes de
//! ser oferecido ao usuário. A chave privada nunca fica no repositório; ver
//! `arara-update-tool`.

pub mod install;

use std::cmp::Ordering;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Chaves públicas de lançamento aceitas, em hexadecimal. Mais de uma
/// permite trocar de chave sem perder os usuários antigos.
///
/// A chave abaixo é de desenvolvimento, gerada com `arara-update-tool keygen`
/// e guardada fora do repositório. Para produção, gere a chave num computador
/// sem rede, guarde a privada offline e substitua esta lista.
pub const TRUSTED_KEYS: &[&str] = &[include_str!("../release-key.pub")];

/// Teto do tamanho do manifesto e do pacote (defesa contra respostas infinitas).
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_PACKAGE_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateError {
    BadSignature,
    BadManifest(String),
    WrongChannel { expected: String, found: String },
    Expired,
    NotNewer,
    NoPackageForPlatform(String),
    SizeMismatch { expected: u64, found: u64 },
    HashMismatch,
    Network(String),
    Io(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::BadSignature => write!(f, "assinatura do manifesto inválida"),
            UpdateError::BadManifest(e) => write!(f, "manifesto inválido: {e}"),
            UpdateError::WrongChannel { expected, found } => {
                write!(f, "manifesto do canal {found}, esperado {expected}")
            },
            UpdateError::Expired => write!(f, "manifesto expirado"),
            UpdateError::NotNewer => write!(f, "nenhuma versão mais nova"),
            UpdateError::NoPackageForPlatform(p) => write!(f, "sem pacote para {p}"),
            UpdateError::SizeMismatch { expected, found } => {
                write!(f, "tamanho do pacote {found}, esperado {expected}")
            },
            UpdateError::HashMismatch => write!(f, "SHA-256 do pacote não confere"),
            UpdateError::Network(e) => write!(f, "rede: {e}"),
            UpdateError::Io(e) => write!(f, "disco: {e}"),
        }
    }
}

impl std::error::Error for UpdateError {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub url: String,
    pub size: u64,
    /// SHA-256 em hexadecimal minúsculo.
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub channel: String,
    /// Segundos Unix; depois disso o manifesto não vale.
    pub expires: i64,
    /// Notas da versão, exibidas ao usuário.
    #[serde(default)]
    pub notes: String,
    /// Chave: `"<os>-<arch>"`, por exemplo `macos-aarch64`.
    pub packages: std::collections::BTreeMap<String, Package>,
}

/// Plataforma deste binário, no formato das chaves de `packages`.
pub fn current_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Compara versões `MAJOR.MINOR.PATCH` (sufixos de pré-lançamento contam
/// como menores que a versão final, como no SemVer).
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    fn parse(v: &str) -> Option<([u64; 3], Option<&str>)> {
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (v, None),
        };
        let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
        let n = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some((n, pre))
    }
    let (na, pa) = parse(a)?;
    let (nb, pb) = parse(b)?;
    Some(na.cmp(&nb).then_with(|| match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => compare_prerelease(x, y),
    }))
}

/// Pré-lançamento como no SemVer: identificadores separados por ponto;
/// numéricos comparam como números e vêm antes dos alfanuméricos.
fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut xs = a.split('.');
    let mut ys = b.split('.');
    loop {
        match (xs.next(), ys.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(m), Ok(n)) => m.cmp(&n),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            },
        }
    }
}

/// Verifica a assinatura (hex) dos bytes do manifesto com as chaves dadas.
pub fn verify_signature(manifest: &[u8], signature_hex: &str, keys: &[&str]) -> Result<(), UpdateError> {
    let sig_bytes = hex::decode(signature_hex.trim()).map_err(|_| UpdateError::BadSignature)?;
    let signature = Signature::from_slice(&sig_bytes).map_err(|_| UpdateError::BadSignature)?;
    let ok = keys.iter().any(|k| {
        let Ok(bytes) = hex::decode(k.trim()) else {
            return false;
        };
        let Ok(bytes) = <[u8; 32]>::try_from(bytes.as_slice()) else {
            return false;
        };
        VerifyingKey::from_bytes(&bytes).is_ok_and(|key| key.verify_strict(manifest, &signature).is_ok())
    });
    if ok {
        Ok(())
    } else {
        Err(UpdateError::BadSignature)
    }
}

/// Valida um manifesto baixado. Devolve o manifesto e o pacote desta plataforma.
pub fn check_manifest(
    manifest: &[u8],
    signature_hex: &str,
    keys: &[&str],
    current_version: &str,
    channel: &str,
    platform: &str,
    now: i64,
) -> Result<(Manifest, Package), UpdateError> {
    // A assinatura vem antes de qualquer interpretação do conteúdo.
    verify_signature(manifest, signature_hex, keys)?;
    let parsed: Manifest =
        serde_json::from_slice(manifest).map_err(|e| UpdateError::BadManifest(e.to_string()))?;
    if parsed.channel != channel {
        return Err(UpdateError::WrongChannel {
            expected: channel.into(),
            found: parsed.channel,
        });
    }
    if parsed.expires <= now {
        return Err(UpdateError::Expired);
    }
    match compare_versions(&parsed.version, current_version) {
        Some(Ordering::Greater) => {},
        Some(_) => return Err(UpdateError::NotNewer),
        None => return Err(UpdateError::BadManifest(format!("versão {:?}", parsed.version))),
    }
    let package = parsed
        .packages
        .get(platform)
        .cloned()
        .ok_or_else(|| UpdateError::NoPackageForPlatform(platform.into()))?;
    if !allowed_url(&package.url) {
        return Err(UpdateError::BadManifest("pacote fora de HTTPS".into()));
    }
    Ok((parsed, package))
}

/// Confere tamanho e SHA-256 de um pacote.
pub fn verify_package(data: &[u8], package: &Package) -> Result<(), UpdateError> {
    if data.len() as u64 != package.size {
        return Err(UpdateError::SizeMismatch {
            expected: package.size,
            found: data.len() as u64,
        });
    }
    let digest = hex::encode(Sha256::digest(data));
    if !digest.eq_ignore_ascii_case(package.sha256.trim()) {
        return Err(UpdateError::HashMismatch);
    }
    Ok(())
}

/// Atualização pronta para instalar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: String,
    pub notes: String,
    pub path: PathBuf,
}

/// Grava o pacote verificado em `dir` (gravação atômica). O nome do arquivo
/// vem do fim da URL, saneado.
pub fn stage(
    dir: &Path,
    manifest: &Manifest,
    package: &Package,
    data: &[u8],
) -> Result<StagedUpdate, UpdateError> {
    verify_package(data, package)?;
    let name: String = package
        .url
        .rsplit('/')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let name = if name.is_empty() || name.starts_with('.') {
        "arara-update.bin".to_owned()
    } else {
        name
    };
    let io = |e: std::io::Error| UpdateError::Io(e.to_string());
    std::fs::create_dir_all(dir).map_err(io)?;
    let path = dir.join(&name);
    let tmp = dir.join(format!("{name}.part"));
    std::fs::write(&tmp, data).map_err(io)?;
    std::fs::rename(&tmp, &path).map_err(io)?;
    Ok(StagedUpdate {
        version: manifest.version.clone(),
        notes: manifest.notes.clone(),
        path,
    })
}

fn agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build();
    ureq::Agent::new_with_config(config)
}

/// HTTPS; HTTP só para um servidor na própria máquina (testes locais). A
/// assinatura e o SHA-256 valem igual nos dois casos.
pub fn allowed_url(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://127.0.0.1:")
        || url.starts_with("http://localhost:")
}

/// Baixa via HTTPS com teto de tamanho. Requer o provedor rustls instalado.
pub fn fetch(url: &str, max: u64) -> Result<Vec<u8>, UpdateError> {
    if !allowed_url(url) {
        return Err(UpdateError::Network("somente HTTPS".into()));
    }
    let response = agent()
        .get(url)
        .call()
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    let mut data = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(max + 1)
        .read_to_end(&mut data)
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    if data.len() as u64 > max {
        return Err(UpdateError::Network("resposta grande demais".into()));
    }
    Ok(data)
}

/// Verificação completa: manifesto, assinatura, pacote e gravação em `dir`.
/// `Ok(None)` quando já está na versão mais nova.
pub fn check_and_stage(
    manifest_url: &str,
    current_version: &str,
    channel: &str,
    dir: &Path,
) -> Result<Option<StagedUpdate>, UpdateError> {
    let manifest = fetch(manifest_url, MAX_MANIFEST_BYTES)?;
    let signature = fetch(&format!("{manifest_url}.sig"), 1024)?;
    let signature = String::from_utf8(signature).map_err(|_| UpdateError::BadSignature)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (manifest, package) = match check_manifest(
        &manifest,
        &signature,
        TRUSTED_KEYS,
        current_version,
        channel,
        &current_platform(),
        now,
    ) {
        Ok(found) => found,
        Err(UpdateError::NotNewer) => return Ok(None),
        Err(e) => return Err(e),
    };
    if package.size > MAX_PACKAGE_BYTES {
        return Err(UpdateError::BadManifest("pacote grande demais".into()));
    }
    let data = fetch(&package.url, package.size)?;
    stage(dir, &manifest, &package, &data).map(Some)
}

/// Gera um par de chaves: (privada, pública), em hexadecimal.
pub fn generate_keypair() -> Result<(String, String), String> {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|e| e.to_string())?;
    let key = ed25519_dalek::SigningKey::from_bytes(&secret);
    Ok((
        hex::encode(key.to_bytes()),
        hex::encode(key.verifying_key().to_bytes()),
    ))
}

/// Assina bytes com a chave privada (hex). Usado pela ferramenta de lançamento.
pub fn sign(data: &[u8], secret_hex: &str) -> Result<String, String> {
    use ed25519_dalek::Signer;
    let bytes = hex::decode(secret_hex.trim()).map_err(|e| e.to_string())?;
    let secret =
        <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| "chave privada deve ter 32 bytes".to_owned())?;
    Ok(hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&secret)
            .sign(data)
            .to_bytes(),
    ))
}

/// SHA-256 em hexadecimal.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_https_or_local_http() {
        assert!(super::allowed_url("https://dl.arara.test/x"));
        assert!(super::allowed_url("http://127.0.0.1:8787/updates/x"));
        assert!(!super::allowed_url("http://dl.arara.test/x"));
        assert!(!super::allowed_url("http://127.0.0.1.evil.test/x"));
        assert!(!super::allowed_url("ftp://127.0.0.1:21/x"));
    }

    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn fixture(version: &str, channel: &str, expires: i64, payload: &[u8]) -> (Vec<u8>, String, String) {
        let (secret, public) = generate_keypair().unwrap();
        let mut packages = std::collections::BTreeMap::new();
        packages.insert(
            "macos-aarch64".to_owned(),
            Package {
                url: "https://dl.test/Arara-9.9.9.dmg".into(),
                size: payload.len() as u64,
                sha256: sha256_hex(payload),
            },
        );
        let manifest = Manifest {
            version: version.into(),
            channel: channel.into(),
            expires,
            notes: "novidades".into(),
            packages,
        };
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let sig = sign(&bytes, &secret).unwrap();
        (bytes, sig, public)
    }

    fn check(bytes: &[u8], sig: &str, key: &str) -> Result<(Manifest, Package), UpdateError> {
        check_manifest(bytes, sig, &[key], "0.1.0", "stable", "macos-aarch64", NOW)
    }

    #[test]
    fn versions() {
        use Ordering::*;
        assert_eq!(compare_versions("0.2.0", "0.1.9"), Some(Greater));
        assert_eq!(compare_versions("1.0.0", "1.0.0"), Some(Equal));
        assert_eq!(compare_versions("1.0.0-beta.1", "1.0.0"), Some(Less));
        assert_eq!(compare_versions("1.10.0", "1.9.0"), Some(Greater));
        assert_eq!(compare_versions("1.0", "1.0.0"), None);
        assert_eq!(compare_versions("1.0.0.0", "1.0.0"), None);
        // Pré-lançamento: números como números, antes dos alfanuméricos.
        assert_eq!(compare_versions("1.0.0-beta.10", "1.0.0-beta.2"), Some(Greater));
        assert_eq!(compare_versions("1.0.0-alpha", "1.0.0-alpha.1"), Some(Less));
        assert_eq!(compare_versions("1.0.0-1", "1.0.0-alpha"), Some(Less));
        assert_eq!(compare_versions("1.0.0-rc.1", "1.0.0-beta.9"), Some(Greater));
    }

    #[test]
    fn accepts_valid_signed_newer_manifest() {
        let (bytes, sig, key) = fixture("0.2.0", "stable", NOW + 3600, b"pacote");
        let (m, p) = check(&bytes, &sig, &key).unwrap();
        assert_eq!(m.version, "0.2.0");
        assert_eq!(p.size, 6);
    }

    #[test]
    fn rejects_tampering_and_wrong_key() {
        let (mut bytes, sig, key) = fixture("0.2.0", "stable", NOW + 3600, b"pacote");
        let (_, _, other_key) = fixture("0.2.0", "stable", NOW + 3600, b"x");
        assert_eq!(
            check(&bytes, &sig, &other_key).unwrap_err(),
            UpdateError::BadSignature
        );
        assert_eq!(check(&bytes, "zz", &key).unwrap_err(), UpdateError::BadSignature);
        let last = bytes.len() - 2;
        bytes[last] ^= 1;
        assert_eq!(check(&bytes, &sig, &key).unwrap_err(), UpdateError::BadSignature);
    }

    #[test]
    fn rejects_downgrade_expiry_and_channel() {
        let (b, s, k) = fixture("0.1.0", "stable", NOW + 3600, b"p");
        assert_eq!(check(&b, &s, &k).unwrap_err(), UpdateError::NotNewer);
        let (b, s, k) = fixture("0.0.9", "stable", NOW + 3600, b"p");
        assert_eq!(check(&b, &s, &k).unwrap_err(), UpdateError::NotNewer);
        let (b, s, k) = fixture("0.2.0", "stable", NOW, b"p");
        assert_eq!(check(&b, &s, &k).unwrap_err(), UpdateError::Expired);
        let (b, s, k) = fixture("0.2.0", "beta", NOW + 3600, b"p");
        assert!(matches!(
            check(&b, &s, &k).unwrap_err(),
            UpdateError::WrongChannel { .. }
        ));
        let (b, s, k) = fixture("0.2.0", "stable", NOW + 3600, b"p");
        let err = check_manifest(&b, &s, &[&k], "0.1.0", "stable", "windows-x86_64", NOW).unwrap_err();
        assert!(matches!(err, UpdateError::NoPackageForPlatform(_)));
    }

    #[test]
    fn package_verification_and_staging() {
        let payload = b"conteudo do pacote";
        let (bytes, sig, key) = fixture("0.2.0", "stable", NOW + 3600, payload);
        let (m, p) = check(&bytes, &sig, &key).unwrap();
        assert!(matches!(
            verify_package(b"curto", &p),
            Err(UpdateError::SizeMismatch { .. })
        ));
        let mut evil = payload.to_vec();
        evil[0] ^= 1;
        assert_eq!(verify_package(&evil, &p), Err(UpdateError::HashMismatch));
        let dir = tempfile::tempdir().unwrap();
        let staged = stage(dir.path(), &m, &p, payload).unwrap();
        assert_eq!(staged.path, dir.path().join("Arara-9.9.9.dmg"));
        assert_eq!(std::fs::read(&staged.path).unwrap(), payload);
        assert!(stage(dir.path(), &m, &p, &evil).is_err());
    }

    #[test]
    fn embedded_key_is_valid() {
        for k in TRUSTED_KEYS {
            let bytes = <[u8; 32]>::try_from(hex::decode(k.trim()).unwrap().as_slice()).unwrap();
            assert!(VerifyingKey::from_bytes(&bytes).is_ok());
        }
    }
}
