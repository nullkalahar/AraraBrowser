//! Perfis de usuário: cada perfil tem um diretório próprio com histórico,
//! favoritos, sessão, cookies e configurações — totalmente separados.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("nome de perfil inválido: {0:?}")]
    InvalidName(String),
    #[error("erro de E/S no perfil: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub dir: PathBuf,
    /// Perfil efêmero (janela privativa): nada é gravado em disco por quem respeita esta flag.
    pub ephemeral: bool,
}

impl Profile {
    /// Abre (criando se preciso) o perfil `name` dentro de `root`.
    pub fn open(root: &Path, name: &str) -> Result<Self, ProfileError> {
        if !is_valid_name(name) {
            return Err(ProfileError::InvalidName(name.to_owned()));
        }
        let dir = root.join(name);
        fs::create_dir_all(&dir)?;
        Ok(Profile {
            name: name.to_owned(),
            dir,
            ephemeral: false,
        })
    }

    /// Perfil privativo: aponta para um diretório temporário apagado ao sair.
    pub fn ephemeral(tmp_dir: PathBuf) -> Self {
        Profile {
            name: "privativo".into(),
            dir: tmp_dir,
            ephemeral: true,
        }
    }

    /// Relatórios de travamento (ver `crash`).
    pub fn crashes_dir(&self) -> PathBuf {
        self.dir.join("crashes")
    }

    pub fn history_db(&self) -> PathBuf {
        self.dir.join("history.sqlite")
    }

    pub fn session_file(&self) -> PathBuf {
        self.dir.join("session.json")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    pub fn engine_data_dir(&self) -> PathBuf {
        self.dir.join("engine")
    }

    /// Lista os perfis existentes em `root`.
    pub fn list(root: &Path) -> Result<Vec<String>, ProfileError> {
        let mut names = Vec::new();
        match fs::read_dir(root) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        if let Some(name) = entry.file_name().to_str() {
                            if is_valid_name(name) {
                                names.push(name.to_owned());
                            }
                        }
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) => return Err(e.into()),
        }
        names.sort();
        Ok(names)
    }
}

/// Nomes de perfil viram nomes de diretório: só caracteres seguros, sem `..`.
fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal() {
        let root = tempfile::tempdir().unwrap();
        for bad in ["", "..", "../x", "a/b", ".oculto", "a\\b"] {
            assert!(Profile::open(root.path(), bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn creates_and_lists() {
        let root = tempfile::tempdir().unwrap();
        let p = Profile::open(root.path(), "Trabalho").unwrap();
        Profile::open(root.path(), "Pessoal").unwrap();
        assert!(p.dir.is_dir());
        assert_eq!(Profile::list(root.path()).unwrap(), vec!["Pessoal", "Trabalho"]);
        assert!(p.history_db().starts_with(&p.dir));
    }
}
