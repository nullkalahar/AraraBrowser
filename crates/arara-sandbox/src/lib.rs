//! Sandbox dos processos de conteúdo (renderers).
//!
//! No Arara, rede, disco, GPU e fontes ficam no processo do navegador; o
//! processo de conteúdo só executa HTML/CSS/JS e conversa por IPC. Por isso
//! ele pode perder, de forma irreversível, o acesso à rede, à escrita em
//! disco e à criação de processos.
//!
//! | SO      | Mecanismo                          | Estado            |
//! |---------|------------------------------------|-------------------|
//! | macOS   | Seatbelt (`sandbox_init`)          | estágio 1 (abaixo) |
//! | Linux   | seccomp-bpf + namespaces           | a fazer           |
//! | Windows | AppContainer + restricted token    | a fazer           |
//!
//! Estágio 1 no macOS: tudo é negado por padrão para rede, escrita em disco,
//! execução e criação de processos; leitura e IPC continuam permitidos. O
//! estágio 2 inverte para `deny default` com lista explícita do que o motor
//! precisa (exige mapear os serviços Mach usados pelo Servo).

#[derive(Debug)]
pub enum SandboxError {
    /// O SO recusou o perfil (mensagem do sistema).
    Rejected(String),
    /// Não há sandbox implementada para esta plataforma.
    Unsupported,
}

impl std::fmt::Display for SandboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SandboxError::Rejected(msg) => write!(f, "perfil de sandbox recusado: {msg}"),
            SandboxError::Unsupported => write!(f, "sandbox não implementada nesta plataforma"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Perfil Seatbelt (SBPL) do processo de conteúdo.
pub const MACOS_CONTENT_PROFILE: &str = r#"
(version 1)
(allow default)
; Sem rede: toda requisição passa pelo processo do navegador.
(deny network-outbound)
(deny network-inbound)
(deny network-bind)
; Sem escrita em disco (exceto descartar em /dev/null).
(deny file-write* (require-not (literal "/dev/null")))
; Sem executar programas nem criar processos.
(deny process-exec*)
(deny process-fork)
"#;

/// Aplica a sandbox ao processo atual. É irreversível.
pub fn enter_content_sandbox() -> Result<(), SandboxError> {
    imp::enter(MACOS_CONTENT_PROFILE)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_int};

    use super::SandboxError;

    unsafe extern "C" {
        fn sandbox_init(profile: *const c_char, flags: u64, errorbuf: *mut *mut c_char) -> c_int;
        fn sandbox_free_error(errorbuf: *mut c_char);
    }

    pub fn enter(profile: &str) -> Result<(), SandboxError> {
        let profile = CString::new(profile).map_err(|e| SandboxError::Rejected(e.to_string()))?;
        let mut error: *mut c_char = std::ptr::null_mut();
        // SAFETY: `profile` é uma string C válida que vive até o fim da chamada;
        // `error` é um ponteiro de saída que o sistema preenche apenas em falha.
        let rc = unsafe { sandbox_init(profile.as_ptr(), 0, &mut error) };
        if rc == 0 {
            return Ok(());
        }
        let msg = if error.is_null() {
            format!("código {rc}")
        } else {
            // SAFETY: em falha, `error` aponta para uma string C alocada pelo
            // sistema, que liberamos logo após copiar.
            let text = unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned();
            unsafe { sandbox_free_error(error) };
            text
        };
        Err(SandboxError::Rejected(msg))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::SandboxError;

    pub fn enter(_profile: &str) -> Result<(), SandboxError> {
        Err(SandboxError::Unsupported)
    }
}
