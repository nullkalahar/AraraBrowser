//! Sandbox dos processos de conteúdo (renderers).
//!
//! No Arara, rede, disco, GPU e fontes ficam no processo do navegador; o
//! processo de conteúdo só executa HTML/CSS/JS e conversa por IPC. Por isso
//! ele pode perder, de forma irreversível, o acesso à rede, à escrita em
//! disco e à criação de processos.
//!
//! | SO      | Mecanismo                          | Estado            |
//! |---------|------------------------------------|-------------------|
//! | macOS   | Seatbelt (`sandbox_init`)          | estágio 2 (abaixo) |
//! | Linux   | user+net namespaces + seccomp-bpf  | estágio 2 (namespaces quando o kernel permite) |
//! | Windows | job object + mitigações            | estágio 1 (AppContainer exige patch no Servo) |
//!
//! macOS, estágio 2 (padrão): `deny default` com uma lista explícita do que o
//! motor precisa: leitura das bibliotecas do sistema e do próprio executável,
//! o IPC do Servo (portas Mach `org.rust-lang.ipc-channel.*` e memória
//! compartilhada) e o serviço de fontes. Rede, escrita, exec, fork e qualquer
//! outro serviço do sistema ficam negados. O estágio 1 (`allow default` com
//! negações) continua disponível para diagnóstico com `ARARA_SANDBOX_STAGE=1`.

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

/// Perfil Seatbelt de estágio 2: nega tudo e libera só o necessário.
/// `@EXE_DIR@` é trocado pela pasta do executável (já escapada).
pub const MACOS_CONTENT_PROFILE_STAGE2: &str = r#"
(version 1)
(deny default)

; O próprio processo.
(allow process-info* (target self))
(allow signal (target self))
(allow sysctl-read)

; Leitura: sistema, dyld e o executável (e recursos ao lado dele).
(allow file-read-metadata)
(allow file-read*
  (subpath "/System")
  (subpath "/usr/lib")
  (subpath "/usr/share")
  (subpath "/Library/Fonts")
  (subpath "/private/var/db/timezone")
  (subpath "/private/var/db/dyld")
  (literal "/private/etc/localtime")
  (literal "/dev/urandom")
  (literal "/dev/random")
  (literal "/dev/null")
  (subpath "@EXE_DIR@"))
(allow file-write-data (literal "/dev/null"))
(allow file-ioctl (literal "/dev/null"))

; IPC do Servo (ipc-channel usa portas Mach registradas no bootstrap) e
; memória compartilhada.
(allow mach-lookup (global-name-regex #"^org\.rust-lang\.ipc-channel\."))
(allow ipc-posix-shm-read* ipc-posix-shm-write-data)

; Fontes do sistema (CoreText).
(allow mach-lookup (global-name "com.apple.fonts"))
(allow user-preference-read (preference-domain "com.apple.CoreText"))
"#;

/// Escapa um caminho para um literal de string SBPL.
fn sbpl_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Perfil de estágio 2 pronto para a pasta do executável `exe_dir`.
pub fn macos_stage2_profile(exe_dir: &std::path::Path) -> String {
    let dir = exe_dir.canonicalize().unwrap_or_else(|_| exe_dir.to_path_buf());
    MACOS_CONTENT_PROFILE_STAGE2.replace("@EXE_DIR@", &sbpl_string(&dir.to_string_lossy()))
}

/// Aplica a sandbox ao processo atual. É irreversível.
pub fn enter_content_sandbox() -> Result<(), SandboxError> {
    if std::env::var_os("ARARA_SANDBOX_STAGE").is_some_and(|v| v == "1") {
        return imp::enter(MACOS_CONTENT_PROFILE);
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .ok_or_else(|| SandboxError::Rejected("pasta do executável desconhecida".into()))?;
    if cfg!(target_os = "macos") {
        imp::enter(&macos_stage2_profile(&exe_dir))
    } else {
        imp::enter(MACOS_CONTENT_PROFILE)
    }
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

    /// Estágio 2: namespaces de usuário e de rede novos. O processo fica sem
    /// nenhuma interface de rede (nem loopback) e sem privilégios sobre o
    /// sistema. Exige processo com uma única thread e user namespaces sem
    /// privilégio habilitados no kernel; se não der, segue só com o seccomp.
    fn enter_namespaces() -> bool {
        // SAFETY: `unshare` só altera os namespaces deste processo; sem ponteiros.
        let rc = unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) };
        if rc != 0 {
            eprintln!(
                "Arara: aviso: namespaces indisponíveis ({}); seguindo só com seccomp",
                std::io::Error::last_os_error()
            );
        }
        rc == 0
    }

    pub fn enter(_profile: &str) -> Result<(), SandboxError> {
        enter_namespaces();
        let deny = deny_filter()?;
        let enosys = enosys_filter()?;
        // TSYNC: vale para todas as threads já existentes do processo.
        seccompiler::apply_filter_all_threads(&deny).map_err(err)?;
        seccompiler::apply_filter_all_threads(&enosys).map_err(err)?;
        Ok(())
    }
}

/// Windows, estágio 1. O Servo cria o processo de conteúdo com um
/// `Command` comum, então AppContainer e token restrito (que precisam ser
/// definidos na criação) exigem um patch no Servo. O processo se restringe
/// sozinho ao começar:
/// - job object com limite de 1 processo ativo (não cria processos filhos) e
///   restrições de interface (área de transferência, átomos globais, desktop);
/// - políticas de mitigação: sem pontos de extensão legados (AppInit DLLs,
///   hooks), sem DLLs de compartilhamentos remotos ou com rótulo baixo, DLLs
///   preferindo System32, verificação estrita de handles.
///
/// O nível de integridade não é rebaixado para Low: o IPC do Servo no Windows
/// (`ipc-channel`) abre o processo pai com `PROCESS_DUP_HANDLE`, o que um
/// processo Low não consegue fazer num pai Medium.
#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_UILIMIT_DESKTOP,
        JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS,
        JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_BASIC_UI_RESTRICTIONS,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_MITIGATION_POLICY, ProcessExtensionPointDisablePolicy,
        ProcessImageLoadPolicy, ProcessStrictHandleCheckPolicy, SetProcessMitigationPolicy,
    };

    use super::SandboxError;

    fn last_error(what: &str) -> SandboxError {
        // SAFETY: só lê o último erro da thread atual.
        SandboxError::Rejected(format!("{what}: erro {}", unsafe { GetLastError() }))
    }

    fn job() -> Result<(), SandboxError> {
        // SAFETY: argumentos nulos pedem um job anônimo com segurança padrão.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(last_error("CreateJobObjectW"));
        }
        // SAFETY: estrutura de dados simples; zero é um valor válido.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        };
        // SAFETY: `job` é um handle válido; os ponteiros apontam para estruturas
        // locais do tamanho informado, que vivem durante as chamadas. O handle
        // do job fica aberto até o fim do processo, de propósito.
        unsafe {
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
            {
                return Err(last_error("limites do job"));
            }
            if SetInformationJobObject(
                job,
                JobObjectBasicUIRestrictions,
                &ui as *const _ as *const c_void,
                size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            ) == 0
            {
                return Err(last_error("restrições de interface do job"));
            }
            if AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
                return Err(last_error("AssignProcessToJobObject"));
            }
        }
        Ok(())
    }

    fn mitigation(policy: PROCESS_MITIGATION_POLICY, flags: u32, what: &str) -> Result<(), SandboxError> {
        // As estruturas dessas políticas são um único campo `Flags: u32`.
        // SAFETY: ponteiro para um u32 local, com o tamanho correto.
        let ok = unsafe {
            SetProcessMitigationPolicy(policy, &flags as *const u32 as *const c_void, size_of::<u32>())
        };
        if ok == 0 {
            return Err(last_error(what));
        }
        Ok(())
    }

    pub fn enter(_profile: &str) -> Result<(), SandboxError> {
        job()?;
        // DisableExtensionPoints.
        mitigation(ProcessExtensionPointDisablePolicy, 0b1, "pontos de extensão")?;
        // NoRemoteImages | NoLowMandatoryLabelImages | PreferSystem32Images.
        mitigation(ProcessImageLoadPolicy, 0b111, "carga de DLLs")?;
        // RaiseExceptionOnInvalidHandleReference | HandleExceptionsPermanentlyEnabled.
        mitigation(ProcessStrictHandleCheckPolicy, 0b11, "verificação de handles")?;
        Ok(())
    }
}

#[cfg(not(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))
)))]
mod imp {
    use super::SandboxError;

    pub fn enter(_profile: &str) -> Result<(), SandboxError> {
        Err(SandboxError::Unsupported)
    }
}
