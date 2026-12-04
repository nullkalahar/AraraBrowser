//! Ferramenta de lançamento do atualizador.
//!
//! ```text
//! arara-update-tool keygen <saida-privada> <saida-publica>
//! arara-update-tool manifest <versao> <canal> <dias-de-validade> <plataforma>=<url>@<arquivo>... > manifest.json
//! arara-update-tool sign <chave-privada> <manifest.json>   # grava manifest.json.sig
//! arara-update-tool verify <manifest.json>                 # confere com as chaves embutidas
//! ```
//!
//! A chave privada nunca deve entrar no repositório nem num computador de CI
//! sem proteção (use um HSM ou um computador sem rede).

use std::collections::BTreeMap;
use std::process::ExitCode;

use arara_update::{Manifest, Package};

fn run(args: &[String]) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    match args.first().map(String::as_str) {
        Some("keygen") if args.len() == 3 => {
            let (secret, public) = arara_update::generate_keypair()?;
            std::fs::write(&args[1], format!("{secret}\n")).map_err(io)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&args[1], std::fs::Permissions::from_mode(0o600)).map_err(io)?;
            }
            std::fs::write(&args[2], public).map_err(io)?;
            eprintln!("chave pública: {}", args[2]);
            Ok(())
        },
        Some("manifest") if args.len() >= 5 => {
            let days: i64 = args[3].parse().map_err(|_| "dias inválidos")?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_secs() as i64;
            let mut packages = BTreeMap::new();
            for spec in &args[4..] {
                let (platform, rest) = spec.split_once('=').ok_or("use plataforma=url@arquivo")?;
                let (url, file) = rest.rsplit_once('@').ok_or("use plataforma=url@arquivo")?;
                let data = std::fs::read(file).map_err(io)?;
                packages.insert(
                    platform.to_owned(),
                    Package {
                        url: url.to_owned(),
                        size: data.len() as u64,
                        sha256: arara_update::sha256_hex(&data),
                    },
                );
            }
            let manifest = Manifest {
                version: args[1].clone(),
                channel: args[2].clone(),
                expires: now + days * 86_400,
                notes: String::new(),
                packages,
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?
            );
            Ok(())
        },
        Some("sign") if args.len() == 3 => {
            let secret = std::fs::read_to_string(&args[1]).map_err(io)?;
            let data = std::fs::read(&args[2]).map_err(io)?;
            let sig = arara_update::sign(&data, &secret)?;
            std::fs::write(format!("{}.sig", args[2]), sig).map_err(io)?;
            eprintln!("assinado: {}.sig", args[2]);
            Ok(())
        },
        Some("verify") if args.len() == 2 => {
            let data = std::fs::read(&args[1]).map_err(io)?;
            let sig = std::fs::read_to_string(format!("{}.sig", args[1])).map_err(io)?;
            arara_update::verify_signature(&data, &sig, arara_update::TRUSTED_KEYS)
                .map_err(|e| e.to_string())?;
            eprintln!("assinatura válida");
            Ok(())
        },
        _ => Err("uso: keygen | manifest | sign | verify (ver documentação no código)".into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("erro: {e}");
            ExitCode::FAILURE
        },
    }
}
