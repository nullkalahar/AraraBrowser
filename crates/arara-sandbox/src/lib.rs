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
//! | Linux   | seccomp-bpf                        | estágio 1 (sem namespaces ainda) |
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

/// Linux, estágio 1 (equivalente ao do macOS): filtro seccomp-bpf com
/// permissão por padrão e negação explícita de rede, escrita em disco,
/// execução e criação de processos. Unix sockets continuam (o IPC do Servo
/// usa `socketpair`/`sendmsg`); threads continuam (`clone` com `CLONE_THREAD`).
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod imp {
    use std::collections::BTreeMap;

    use seccompiler::{
        BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
        SeccompRule, TargetArch,
    };

    use super::SandboxError;

    #[cfg(target_arch = "x86_64")]
    const ARCH: TargetArch = TargetArch::x86_64;
    #[cfg(target_arch = "aarch64")]
    const ARCH: TargetArch = TargetArch::aarch64;

    fn err(e: impl std::fmt::Display) -> SandboxError {
        SandboxError::Rejected(e.to_string())
    }

    /// Regra: `(arg & mask) == value`.
    fn masked(arg: u8, len: SeccompCmpArgLen, mask: u64, value: u64) -> Result<SeccompRule, SandboxError> {
        let cond = SeccompCondition::new(arg, len, SeccompCmpOp::MaskedEq(mask), value).map_err(err)?;
        SeccompRule::new(vec![cond]).map_err(err)
    }

    /// Regras que casam qualquer flag de escrita em `open*` (argumento `arg`).
    fn write_flags(arg: u8) -> Result<Vec<SeccompRule>, SandboxError> {
        [
            libc::O_WRONLY,
            libc::O_RDWR,
            libc::O_CREAT,
            libc::O_TRUNC,
            libc::O_APPEND,
        ]
        .into_iter()
        .map(|f| masked(arg, SeccompCmpArgLen::Dword, f as u64, f as u64))
        .collect()
    }

    /// Filtro principal: o que casa recebe EPERM.
    fn deny_filter() -> Result<BpfProgram, SandboxError> {
        let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
        // Sem executar programas nem criar processos.
        for sys in [libc::SYS_execve, libc::SYS_execveat] {
            rules.insert(sys, vec![]);
        }
        #[cfg(target_arch = "x86_64")]
        for sys in [libc::SYS_fork, libc::SYS_vfork] {
            rules.insert(sys, vec![]);
        }
        // `clone` sem CLONE_THREAD cria processo; com ele, thread (permitida).
        let thread = libc::CLONE_THREAD as u64;
        rules.insert(
            libc::SYS_clone,
            vec![masked(0, SeccompCmpArgLen::Qword, thread, 0)?],
        );
        // Rede: só Unix sockets (domínio AF_UNIX).
        let cond = SeccompCondition::new(0, SeccompCmpArgLen::Dword, SeccompCmpOp::Ne, libc::AF_UNIX as u64)
            .map_err(err)?;
        rules.insert(libc::SYS_socket, vec![SeccompRule::new(vec![cond]).map_err(err)?]);
        // Sem escrita em disco: abrir para escrita e alterar caminhos.
        rules.insert(libc::SYS_openat, write_flags(2)?);
        #[cfg(target_arch = "x86_64")]
        {
            rules.insert(libc::SYS_open, write_flags(1)?);
            for sys in [
                libc::SYS_creat,
                libc::SYS_unlink,
                libc::SYS_rename,
                libc::SYS_mkdir,
                libc::SYS_rmdir,
                libc::SYS_link,
                libc::SYS_symlink,
                libc::SYS_chmod,
            ] {
                rules.insert(sys, vec![]);
            }
        }
        for sys in [
            libc::SYS_unlinkat,
            libc::SYS_renameat,
            libc::SYS_renameat2,
            libc::SYS_mkdirat,
            libc::SYS_linkat,
            libc::SYS_symlinkat,
            libc::SYS_fchmodat,
            libc::SYS_truncate,
        ] {
            rules.insert(sys, vec![]);
        }
        let filter = SeccompFilter::new(
            rules,
            SeccompAction::Allow,
            SeccompAction::Errno(libc::EPERM as u32),
            ARCH,
        )
        .map_err(err)?;
        filter.try_into().map_err(err)
    }

    /// Chamadas novas que a libc testa e, com ENOSYS, troca pela antiga que
    /// o filtro principal sabe inspecionar (`clone3` → `clone`, `openat2` → `openat`).
    /// Com EPERM, a glibc não faria o fallback e nenhuma thread seria criada.
    fn enosys_filter() -> Result<BpfProgram, SandboxError> {
        let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
        rules.insert(libc::SYS_clone3, vec![]);
        rules.insert(libc::SYS_openat2, vec![]);
        let filter = SeccompFilter::new(
            rules,
            SeccompAction::Allow,
            SeccompAction::Errno(libc::ENOSYS as u32),
            ARCH,
        )
        .map_err(err)?;
        filter.try_into().map_err(err)
    }

    pub fn enter(_profile: &str) -> Result<(), SandboxError> {
        let deny = deny_filter()?;
        let enosys = enosys_filter()?;
        // TSYNC: vale para todas as threads já existentes do processo.
        seccompiler::apply_filter_all_threads(&deny).map_err(err)?;
        seccompiler::apply_filter_all_threads(&enosys).map_err(err)?;
        Ok(())
    }
}

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))
)))]
mod imp {
    use super::SandboxError;

    pub fn enter(_profile: &str) -> Result<(), SandboxError> {
        Err(SandboxError::Unsupported)
    }
}
