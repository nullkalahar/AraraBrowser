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

; Som (ADR 0023): o GStreamer do Servo toca no processo de conteúdo e o
; osxaudiosink fala com o servidor de áudio do sistema. O microfone continua
; protegido pela permissão do macOS (TCC), que este processo não pede.
(allow mach-lookup
  (global-name "com.apple.audio.audiohald")
  (global-name "com.apple.audio.AudioComponentRegistrar"))
(allow user-preference-read (preference-domain "com.apple.coreaudio"))
"#;

/// Pasta do socket do servidor de som (PulseAudio ou PipeWire com
/// pipewire-pulse) que a sandbox de arquivos do Linux deixa visível, para o
/// GStreamer tocar áudio no processo de conteúdo (ADR 0023). Vem de
/// `PULSE_SERVER=unix:<socket>` ou de `$XDG_RUNTIME_DIR/pulse`. Só pastas
/// absolutas; `None` se não houver servidor de som.
pub fn sound_socket_dir(
    pulse_server: Option<&std::ffi::OsStr>,
    xdg_runtime_dir: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    if let Some(server) = pulse_server.and_then(|s| s.to_str())
        && let Some(sock) = server.strip_prefix("unix:")
    {
        let dir = Path::new(sock).parent()?;
        return dir.is_absolute().then(|| dir.to_path_buf());
    }
    let run = PathBuf::from(xdg_runtime_dir?);
    run.is_absolute().then(|| run.join("pulse"))
}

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
/// Caminho do socket de IPC do processo de conteúdo (Linux: o token do
/// Servo é esse caminho). A sandbox de arquivos mantém a pasta dele visível.
static IPC_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Como `enter_content_sandbox`, informando o token de IPC do Servo.
pub fn enter_content_sandbox_with_ipc(token: &str) -> Result<(), SandboxError> {
    if cfg!(target_os = "linux") && token.starts_with('/') {
        let _ = IPC_PATH.set(std::path::PathBuf::from(token));
    }
    enter_content_sandbox()
}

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

    /// Estágio 2: namespaces de usuário, de rede e de montagem novos.
    /// - rede: nenhuma interface (nem loopback);
    /// - arquivos: a raiz vira um tmpfs com só o necessário, em somente
    ///   leitura (`/usr`, bibliotecas, fontes, fuso horário, a pasta do
    ///   executável, `/proc`, `/dev/null` e afins) mais a pasta do socket de
    ///   IPC. A pasta pessoal e o resto do disco deixam de existir para o
    ///   processo. `ARARA_SANDBOX_FS=0` desliga só esta parte.
    ///
    /// Exige processo com uma única thread e user namespaces sem privilégio
    /// habilitados no kernel; se não der, segue só com o seccomp.
    fn enter_namespaces() -> bool {
        // SAFETY: chamadas sem ponteiros.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        let fs = std::env::var_os("ARARA_SANDBOX_FS").is_none_or(|v| v != "0");
        let flags = libc::CLONE_NEWUSER | libc::CLONE_NEWNET | if fs { libc::CLONE_NEWNS } else { 0 };
        // SAFETY: `unshare` só altera os namespaces deste processo; sem ponteiros.
        let rc = unsafe { libc::unshare(flags) };
        if rc != 0 {
            eprintln!(
                "Arara: aviso: namespaces indisponíveis ({}); seguindo só com seccomp",
                std::io::Error::last_os_error()
            );
            return false;
        }
        if fs && let Err(e) = fs::isolate(uid, gid) {
            eprintln!("Arara: aviso: isolamento de arquivos indisponível ({e}); seguindo sem ele");
        }
        true
    }

    mod fs {
        use std::ffi::CString;
        use std::io;
        use std::os::unix::ffi::OsStrExt;
        use std::path::{Path, PathBuf};

        /// Pastas de sistema visíveis (somente leitura), se existirem.
        const RO_DIRS: &[&str] = &[
            "/usr",
            "/lib",
            "/lib64",
            "/lib32",
            "/libx32",
            "/etc/fonts",
            "/var/cache/fontconfig",
            "/opt",
        ];
        /// Arquivos de sistema visíveis (somente leitura).
        const RO_FILES: &[&str] = &["/etc/ld.so.cache", "/etc/localtime"];
        /// Dispositivos sem estado.
        const DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/random", "/dev/urandom"];

        fn cpath(p: &Path) -> io::Result<CString> {
            CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other)
        }

        fn check(rc: libc::c_int, what: &str, p: &Path) -> io::Result<()> {
            if rc == 0 {
                Ok(())
            } else {
                let e = io::Error::last_os_error();
                Err(io::Error::new(e.kind(), format!("{what} {}: {e}", p.display())))
            }
        }

        fn mount(
            src: Option<&Path>,
            dst: &Path,
            fstype: Option<&str>,
            flags: libc::c_ulong,
            data: Option<&str>,
        ) -> io::Result<()> {
            let src_c = src.map(cpath).transpose()?;
            let dst_c = cpath(dst)?;
            let fstype_c = fstype.map(CString::new).transpose().map_err(io::Error::other)?;
            let data_c = data.map(CString::new).transpose().map_err(io::Error::other)?;
            let ptr = |c: &Option<CString>| c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            // SAFETY: todos os ponteiros vêm de CStrings vivas até o fim da chamada (ou são nulos).
            let rc = unsafe {
                libc::mount(
                    ptr(&src_c),
                    dst_c.as_ptr(),
                    ptr(&fstype_c),
                    flags,
                    ptr(&data_c).cast(),
                )
            };
            check(rc, "mount", dst)
        }

        /// Ponto de montagem em `root` para `p` (pasta ou arquivo vazio).
        fn target(root: &Path, p: &Path, dir: bool) -> io::Result<PathBuf> {
            let t = root.join(p.strip_prefix("/").unwrap_or(p));
            if dir {
                std::fs::create_dir_all(&t)?;
            } else {
                if let Some(parent) = t.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::File::create(&t)?;
            }
            Ok(t)
        }

        /// Bind em `dst`; com `ro`, remonta em somente leitura preservando as
        /// flags travadas da montagem original (exigência do user namespace).
        fn bind(src: &Path, dst: &Path, ro: bool) -> io::Result<()> {
            mount(Some(src), dst, None, libc::MS_BIND | libc::MS_REC, None)?;
            if !ro {
                return Ok(());
            }
            let c = cpath(dst)?;
            // SAFETY: `st` é preenchida por `statvfs`; `c` vive até o fim da chamada.
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            check(unsafe { libc::statvfs(c.as_ptr(), &mut st) }, "statvfs", dst)?;
            let mut flags = libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY;
            for (st_flag, ms_flag) in [
                (libc::ST_NOSUID, libc::MS_NOSUID),
                (libc::ST_NODEV, libc::MS_NODEV),
                (libc::ST_NOEXEC, libc::MS_NOEXEC),
                (libc::ST_NOATIME, libc::MS_NOATIME),
                (libc::ST_NODIRATIME, libc::MS_NODIRATIME),
                (libc::ST_RELATIME, libc::MS_RELATIME),
            ] {
                if st.f_flag & st_flag != 0 {
                    flags |= ms_flag;
                }
            }
            mount(None, dst, None, flags, None)
        }

        pub fn isolate(uid: libc::uid_t, gid: libc::gid_t) -> io::Result<()> {
            // Mantém a identidade (necessário para criar arquivos no tmpfs).
            match std::fs::write("/proc/self/setgroups", "deny") {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {},
            }
            std::fs::write("/proc/self/uid_map", format!("{uid} {uid} 1"))?;
            std::fs::write("/proc/self/gid_map", format!("{gid} {gid} 1"))?;
            // Nada do que montarmos aqui vaza para o sistema.
            mount(None, Path::new("/"), None, libc::MS_REC | libc::MS_PRIVATE, None)?;

            // A pasta do socket de IPC costuma ficar em /tmp, que vamos cobrir:
            // guarda um descritor dela antes.
            let ipc_dir = super::super::IPC_PATH
                .get()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf);
            let ipc_fd = match &ipc_dir {
                Some(d) => {
                    let c = cpath(d)?;
                    // SAFETY: `c` vive até o fim da chamada.
                    let fd =
                        unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
                    if fd < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Some(fd)
                },
                None => None,
            };
            // Som (ADR 0023): a pasta do socket do PulseAudio/PipeWire. Pode
            // estar em /tmp também, então o descritor vem antes da montagem.
            let sound = super::super::sound_socket_dir(
                std::env::var_os("PULSE_SERVER").as_deref(),
                std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
            )
            .filter(|d| d.is_dir())
            .and_then(|d| {
                let c = cpath(&d).ok()?;
                // SAFETY: `c` vive até o fim da chamada.
                let fd =
                    unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
                (fd >= 0).then_some((d, fd))
            });
            let exe_dir = std::env::current_exe()?
                .parent()
                .map(Path::to_path_buf)
                .ok_or_else(|| io::Error::other("pasta do executável desconhecida"))?;

            let base = Path::new("/tmp");
            mount(
                Some(Path::new("tmpfs")),
                base,
                Some("tmpfs"),
                libc::MS_NOSUID | libc::MS_NODEV,
                Some("mode=0700,size=1m"),
            )?;
            // A nova raiz é o próprio tmpfs: `pivot_root` exige que ela seja um
            // ponto de montagem (uma subpasta dele dá EINVAL).
            let root = base.to_path_buf();

            for d in RO_DIRS.iter().map(Path::new).filter(|d| d.is_dir()) {
                bind(d, &target(&root, d, true)?, true)?;
            }
            for f in RO_FILES.iter().map(Path::new).filter(|f| f.is_file()) {
                bind(f, &target(&root, f, false)?, true)?;
            }
            for d in DEVICES.iter().map(Path::new).filter(|d| d.exists()) {
                bind(d, &target(&root, d, false)?, false)?;
            }
            bind(
                Path::new("/proc"),
                &target(&root, Path::new("/proc"), true)?,
                true,
            )?;
            if !exe_dir.starts_with("/usr") && !exe_dir.starts_with("/opt") {
                bind(&exe_dir, &target(&root, &exe_dir, true)?, true)?;
            }
            // Só leitura: conectar a um socket Unix não precisa de escrita.
            if let Some((dir, fd)) = sound {
                let src = PathBuf::from(format!("/proc/self/fd/{fd}"));
                bind(&src, &target(&root, &dir, true)?, true)?;
                // SAFETY: fecha o descritor que abrimos acima.
                unsafe { libc::close(fd) };
            }
            if let (Some(dir), Some(fd)) = (&ipc_dir, ipc_fd) {
                let src = PathBuf::from(format!("/proc/self/fd/{fd}"));
                bind(&src, &target(&root, dir, true)?, false)?;
                // SAFETY: fecha o descritor que abrimos acima.
                unsafe { libc::close(fd) };
            }
            std::fs::create_dir_all(root.join("tmp"))?;

            // Troca a raiz e solta a antiga.
            let root_c = cpath(&root)?;
            let dot = c".";
            // SAFETY: ponteiros de CStr válidos; chamadas só afetam este processo.
            unsafe {
                check(libc::chdir(root_c.as_ptr()), "chdir", &root)?;
                check(
                    libc::syscall(libc::SYS_pivot_root, dot.as_ptr(), dot.as_ptr()) as libc::c_int,
                    "pivot_root",
                    &root,
                )?;
                check(libc::umount2(dot.as_ptr(), libc::MNT_DETACH), "umount", &root)?;
                check(libc::chdir(c"/".as_ptr()), "chdir", Path::new("/"))?;
            }
            Ok(())
        }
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

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::ffi::OsStr;
    #[cfg(unix)]
    use std::path::PathBuf;

    use super::*;

    // Caminhos Unix: no Windows "/run/..." não é absoluto (e não há PulseAudio).
    #[cfg(unix)]
    #[test]
    fn sound_socket_from_pulse_server() {
        assert_eq!(
            sound_socket_dir(Some(OsStr::new("unix:/run/user/1000/pulse/native")), None),
            Some(PathBuf::from("/run/user/1000/pulse"))
        );
        // Servidor de rede ou caminho relativo: nada fica visível.
        assert_eq!(
            sound_socket_dir(Some(OsStr::new("unix:pulse/native")), None),
            None
        );
    }

    // Caminhos Unix: no Windows "/run/..." não é absoluto (e não há PulseAudio).
    #[cfg(unix)]
    #[test]
    fn sound_socket_from_runtime_dir() {
        assert_eq!(
            sound_socket_dir(None, Some(OsStr::new("/run/user/1000"))),
            Some(PathBuf::from("/run/user/1000/pulse"))
        );
        assert_eq!(
            sound_socket_dir(Some(OsStr::new("tcp:localhost")), Some(OsStr::new("/run/user/7"))),
            Some(PathBuf::from("/run/user/7/pulse"))
        );
        assert_eq!(sound_socket_dir(None, Some(OsStr::new("relativo"))), None);
        assert_eq!(sound_socket_dir(None, None), None);
    }

    #[test]
    fn macos_stage2_allows_audio_but_not_more() {
        let p = macos_stage2_profile(std::path::Path::new("/Applications/Arara.app/Contents/MacOS"));
        assert!(p.contains("com.apple.audio.audiohald"));
        assert!(p.contains("(deny default)"));
        assert!(
            !p.contains("network-outbound"),
            "rede continua negada pelo deny default"
        );
    }
}
