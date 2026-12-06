//! Arara Browser — ponto de entrada.
//!
//! Uso: `arara [--private] [--no-restore] [--single-process] [--profile NOME] [URL...]`
//!
//! Outras opções: `--first-run` (mostra `arara://welcome` mesmo com
//! automação), `--import ARQUIVO` (importa favoritos ao abrir; testes e
//! administradores), `--devtools`, `--webdriver [PORTA]`, `--script`,
//! `--screenshot`, `--download-dir`.

// No Windows, o build de lançamento é um app gráfico: abrir o Arara não cria
// uma janela de console. Os logs continuam saindo quando a saída é
// redirecionada (CI, `arara.exe > log.txt`).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod automation;
mod browser;
mod crash_upload;
mod delegate;
mod devtools;
mod i18n;
mod inspector;
mod keys;
mod popup;
mod protocol;
mod report;
mod ui;
mod updates;
mod webdriver;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc;

use std::sync::Mutex;

use arara_core::{Profile, Settings};
use arara_net::SearchEngine;
use arara_privacy::Shield;
use arara_storage::Store;
use servo::protocol_handler::ProtocolRegistry;
use servo::{EventLoopWaker, Opts, RenderingContext, ServoBuilder, WindowRenderingContext};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Window, WindowId};

use crate::browser::{Browser, BrowserConfig};
use crate::protocol::{AraraProtocol, UiChannel};

#[derive(Debug, Default)]
struct Args {
    private: bool,
    no_restore: bool,
    single_process: bool,
    profile: Option<String>,
    /// Salva uma captura da janela após `screenshot_delay` segundos e sai (testes/CI).
    screenshot: Option<PathBuf>,
    screenshot_delay: u64,
    /// Roteiro de automação (testes de ponta a ponta).
    script: Option<PathBuf>,
    /// Liga o servidor de ferramentas de desenvolvedor nesta execução.
    devtools: bool,
    /// Pasta de downloads só nesta execução (testes).
    download_dir: Option<PathBuf>,
    /// Servidor WebDriver nesta porta (só 127.0.0.1).
    webdriver: Option<u16>,
    /// Mostra a página de primeira execução mesmo já tendo mostrado (testes).
    first_run: bool,
    /// Importa favoritos deste arquivo ao abrir.
    import: Option<PathBuf>,
    urls: Vec<String>,
}

impl Args {
    /// Execução controlada por teste/automação: sem página de boas-vindas
    /// automática e sem instância única.
    fn automated(&self) -> bool {
        self.script.is_some() || self.screenshot.is_some() || self.webdriver.is_some()
    }
}

fn parse_args(raw: impl Iterator<Item = String>) -> Args {
    let mut args = Args::default();
    let mut raw = raw.peekable();
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "--private" => args.private = true,
            "--devtools" => args.devtools = true,
            "--webdriver" => {
                let port = raw.peek().and_then(|p| p.parse::<u16>().ok());
                if port.is_some() {
                    raw.next();
                }
                args.webdriver = Some(port.unwrap_or(webdriver::DEFAULT_PORT));
            },
            "--download-dir" => args.download_dir = raw.next().map(PathBuf::from),
            "--first-run" => args.first_run = true,
            "--import" => args.import = raw.next().map(PathBuf::from),
            "--no-restore" => args.no_restore = true,
            "--single-process" => args.single_process = true,
            "--profile" => args.profile = raw.next(),
            "--screenshot" => args.screenshot = raw.next().map(PathBuf::from),
            "--script" => args.script = raw.next().map(PathBuf::from),
            "--screenshot-delay" => {
                args.screenshot_delay = raw.next().and_then(|s| s.parse().ok()).unwrap_or(6)
            },
            s if s.starts_with("--") => eprintln!("opção desconhecida ignorada: {s}"),
            _ => args.urls.push(arg),
        }
    }
    args
}

/// Diretório raiz dos perfis. `ARARA_PROFILE_DIR` permite manter tudo fora
/// do disco do sistema (usado no desenvolvimento).
fn profiles_root() -> PathBuf {
    if let Ok(dir) = std::env::var("ARARA_PROFILE_DIR") {
        return PathBuf::from(dir);
    }
    let base = if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.unwrap_or_else(std::env::temp_dir)
        .join("Arara")
        .join("Profiles")
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("gerador aleatório do sistema indisponível");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Eventos que acordam o loop principal.
#[derive(Debug, Clone)]
enum Wake {
    /// O motor ou a UI têm trabalho pendente.
    Engine,
    /// Próximo passo de um roteiro de automação.
    Script(automation::Step),
    /// URLs mandadas pelo sistema (outra instância ou evento Apple).
    OpenUrls(Vec<String>),
}

#[derive(Clone)]
struct Waker(EventLoopProxy<Wake>);

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }
    fn wake(&self) {
        let _ = self.0.send_event(Wake::Engine);
    }
}

enum App {
    Starting { proxy: EventLoopProxy<Wake>, args: Args },
    Running(Box<Browser>),
    Done,
}

impl App {
    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<Browser, String> {
        let App::Starting { proxy, args } = self else {
            return Err("estado inválido".into());
        };

        // Perfil.
        let (profile, store_path) = if args.private {
            sweep_private_dirs();
            (Profile::ephemeral(private_dir(std::process::id())), None)
        } else {
            let root = profiles_root();
            let name = args.profile.clone().unwrap_or_else(|| "Default".into());
            let profile = Profile::open(&root, &name).map_err(|e| e.to_string())?;
            let db = profile.history_db();
            (profile, Some(db))
        };
        // Atualizações: verificadas em segundo plano (não na janela privativa).
        let update_status = updates::SharedStatus::default();
        if !args.private {
            updates::spawn_check(profile.dir.join("updates"), update_status.clone());
        }

        // Relatórios de travamento (não na janela privativa).
        let crashes = (!args.private).then(|| arara_core::CrashStore::new(profile.crashes_dir()));
        if let Some(store) = &crashes {
            arara_core::crash::install_panic_hook(store.clone());
        }
        let crash_upload_status = crash_upload::SharedStatus::default();
        let open_store = |path: &Option<PathBuf>| match path {
            Some(p) => Store::open(p),
            None => Store::in_memory(),
        };
        let store = open_store(&store_path).map_err(|e| e.to_string())?;
        let protocol_store = match &store_path {
            Some(p) => Some(Store::open(p).map_err(|e| e.to_string())?),
            None => None,
        };

        // Configurações.
        let settings_path = (!args.private).then(|| profile.settings_file());
        let mut settings = settings_path.as_deref().map(Settings::load).unwrap_or_default();
        updates::set_install_on_exit(settings.auto_install_updates);
        i18n::set(i18n::Lang::detect(settings.language.as_deref()));

        // Primeira execução: `arara://welcome` uma vez por perfil.
        let welcome = !args.private && (args.first_run || (!settings.welcome_shown && !args.automated()));
        if welcome {
            settings.welcome_shown = true;
            if let Some(path) = &settings_path
                && let Err(e) = settings.save(path)
            {
                tracing::error!("não foi possível salvar as configurações: {e}");
            }
        }
        if let Some(file) = &args.import {
            import_file(&store, file);
        }

        // Instância única: a primeira janela do perfil recebe as URLs abertas depois.
        if !args.private && !args.automated() && !arara_platform::instance::running(&profile.dir) {
            let proxy = Mutex::new(proxy.clone());
            match arara_platform::instance::listen(&profile.dir, move |urls| {
                if let Ok(p) = proxy.lock() {
                    let _ = p.send_event(Wake::OpenUrls(urls));
                }
            }) {
                Ok(listener) => {
                    if let Ok(mut slot) = INSTANCE.lock() {
                        *slot = Some(listener);
                    }
                },
                Err(e) => tracing::warn!("instância única indisponível: {e}"),
            }
        }

        // Proteção.
        let lists_dir = profile.dir.join("filter-lists");
        let shield_dir = profile.dir.join("shield-lists");
        let mut shield = Shield::builtin();
        browser::apply_shield_settings(&mut shield, &settings);
        tracing::info!(
            "proteção com {} regras + {} domínios AraraShield (ativa: {})",
            shield.rule_count(),
            shield.domains().rule_count(),
            shield.enabled()
        );
        let shield = Rc::new(RefCell::new(shield));
        let engines = SearchEngine::defaults();
        let restore_session = !args.no_restore && settings.restore_session;
        let inspector = std::sync::Arc::new(inspector::Inspector::default());
        let devtools = devtools::DevtoolsState::new(args.devtools || settings.devtools_enabled);
        let downloads_changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let downloads = {
            let dir = args
                .download_dir
                .clone()
                .or_else(|| settings.download_dir.clone().map(PathBuf::from))
                .unwrap_or_else(arara_download::default_dir);
            let changed = downloads_changed.clone();
            let proxy = proxy.clone();
            arara_download::Manager::new(dir, move || {
                changed.store(true, std::sync::atomic::Ordering::Relaxed);
                let _ = proxy.send_event(Wake::Engine);
            })
        };
        let settings = Arc::new(Mutex::new(settings));
        let blocked_total = Arc::new(AtomicU64::new(0));
        let report = report::Shared::default();

        // Listas completas: carregadas e atualizadas em segundo plano.
        let (bg_tx, bg_rx) = mpsc::channel();
        {
            let proxy = proxy.clone();
            let dir = lists_dir.clone();
            let shield_dir = shield_dir.clone();
            std::thread::Builder::new()
                .name("filter-lists".into())
                .spawn(move || {
                    let build = || {
                        Shield::new(Some(&dir))
                            .with_domains(arara_privacy::arara_shield::DomainShield::load_dir(&shield_dir))
                    };
                    let send = |shield: Shield| {
                        tracing::info!(
                            "bloqueador completo pronto: {} regras + {} domínios AraraShield",
                            shield.rule_count(),
                            shield.domains().rule_count()
                        );
                        let _ = bg_tx.send(browser::Background::Shield(shield));
                        let _ = proxy.send_event(Wake::Engine);
                    };
                    if dir.is_dir() || shield_dir.is_dir() {
                        send(build());
                    }
                    let lists = arara_privacy::lists::update_all(&dir);
                    let domains = arara_privacy::lists::update_shield_lists(&shield_dir);
                    if lists || domains {
                        send(build());
                    }
                })
                .map_err(|e| e.to_string())?;
        }

        // Canal UI → núcleo.
        let (ui_tx, ui_rx) = mpsc::channel();
        let wake_proxy = proxy.clone();
        let mut registry = ProtocolRegistry::with_internal_protocols();
        registry
            .register(
                "arara",
                AraraProtocol::new(
                    random_token(),
                    UiChannel {
                        sender: ui_tx,
                        wake: Box::new(move || {
                            let _ = wake_proxy.send_event(Wake::Engine);
                        }),
                    },
                    protocol_store,
                    engines.clone(),
                    blocked_total.clone(),
                    settings.clone(),
                    settings_path.clone(),
                    crashes.clone(),
                    update_status.clone(),
                    devtools.clone(),
                    downloads.clone(),
                    crash_upload_status.clone(),
                    inspector.clone(),
                    report.clone(),
                ),
            )
            .map_err(|e| format!("{e:?}"))?;

        // Janela e contexto de renderização.
        let display_handle = event_loop.display_handle().map_err(|e| e.to_string())?;
        let attributes = Window::default_attributes()
            .with_title("Arara")
            .with_window_icon(window_icon())
            .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(winit::dpi::LogicalSize::new(480.0, 320.0));
        let window = Rc::new(event_loop.create_window(attributes).map_err(|e| e.to_string())?);
        let window_handle = window.window_handle().map_err(|e| e.to_string())?;
        let window_ctx = Rc::new(
            WindowRenderingContext::new(display_handle, window_handle, window.inner_size())
                .map_err(|e| format!("{e:?}"))?,
        );
        let _ = window_ctx.make_current();

        // Motor.
        let opts = Opts {
            multiprocess: !args.single_process,
            config_dir: Some(profile.engine_data_dir()),
            temporary_storage: args.private,
            ..Opts::default()
        };
        let mut prefs = servo::arara_preferences();
        if devtools.enabled {
            prefs.devtools_server_enabled = true;
            prefs.devtools_server_listen_address = devtools::LISTEN_ADDRESS.into();
        }
        let webdriver_prefs = prefs.clone();
        let servo = ServoBuilder::default()
            .opts(opts)
            .preferences(prefs)
            .protocol_registry(registry)
            .event_loop_waker(Box::new(Waker(proxy.clone())))
            .build();
        servo.set_delegate(Rc::new(devtools::AraraServoDelegate {
            devtools: devtools.clone(),
        }));
        let webdriver = args
            .webdriver
            .map(|port| webdriver::start(port, Box::new(Waker(proxy.clone())), webdriver_prefs));

        let mut initial_urls: Vec<url::Url> = args
            .urls
            .iter()
            .filter_map(|u| arara_net::classify(u, &engines).map(|r| r.url().clone()))
            .collect();
        if welcome && let Ok(page) = url::Url::parse("arara://welcome/") {
            initial_urls.push(page);
        }
        if let Some(_path) = &args.screenshot {
            let delay = std::time::Duration::from_secs(args.screenshot_delay.max(1));
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                let _ = proxy.send_event(Wake::Engine);
            });
        }
        if let Some(path) = &args.script {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("roteiro {}: {e}", path.display()))?;
            let steps = automation::parse(&text)?;
            let proxy = proxy.clone();
            std::thread::spawn(move || {
                for step in steps {
                    match step {
                        automation::Step::Wait(secs) => {
                            std::thread::sleep(std::time::Duration::from_secs_f64(secs))
                        },
                        step => {
                            if proxy.send_event(Wake::Script(step)).is_err() {
                                return;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(150));
                        },
                    }
                }
            });
        }
        let config = BrowserConfig {
            webdriver,
            profile,
            private: args.private,
            initial_urls,
            restore_session,
            screenshot: args.screenshot.clone().map(|p| {
                (
                    p,
                    std::time::Instant::now() + std::time::Duration::from_secs(args.screenshot_delay.max(1)),
                    true,
                )
            }),
        };
        // Relatórios de travamento: só com consentimento (vale ao abrir o navegador).
        if let Some(store) = &crashes {
            let consent = settings.lock().map(|s| s.crash_upload).unwrap_or(false);
            crash_upload::spawn(store.clone(), consent, crash_upload_status.clone());
        }
        let shared = browser::Shared {
            store,
            shield,
            engines,
            settings,
            settings_path,
            blocked_total,
            crashes,
            devtools,
            downloads,
            downloads_changed,
            inspector,
            report,
        };
        Ok(Browser::new(
            window, servo, window_ctx, config, shared, ui_rx, bg_rx,
        ))
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let App::Starting { proxy, .. } = self else {
            return;
        };
        // O AppKit terminou de abrir: garante que o tratador de URLs é o nosso.
        register_open_url(proxy.clone());
        match self.start(event_loop) {
            Ok(browser) => *self = App::Running(Box::new(browser)),
            Err(e) => {
                eprintln!("Arara: falha ao iniciar: {e}");
                *self = App::Done;
                event_loop.exit();
            },
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Wake) {
        // URLs que chegam antes da janela existir abrem junto com ela.
        if let (App::Starting { args, .. }, Wake::OpenUrls(urls)) = (&mut *self, &event) {
            args.urls.extend(urls.iter().cloned());
            return;
        }
        if let App::Running(browser) = self {
            match event {
                Wake::Script(step) => browser.run_step(step),
                Wake::OpenUrls(urls) => browser.open_urls(urls),
                Wake::Engine => {},
            }
            browser.servo().spin_event_loop();
            browser.process_pending();
            browser.tick();
            if browser.quit_requested() {
                self.shutdown(event_loop);
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let App::Running(browser) = self else { return };
        browser.servo().spin_event_loop();
        match event {
            WindowEvent::CloseRequested => {
                self.shutdown(event_loop);
                return;
            },
            WindowEvent::RedrawRequested => browser.paint(),
            WindowEvent::Resized(size) => browser.resized(size),
            WindowEvent::ScaleFactorChanged { .. } => browser.scale_changed(),
            WindowEvent::CursorMoved { position, .. } => browser.cursor_moved(position),
            WindowEvent::MouseInput { state, button, .. } => browser.mouse_input(state, button),
            WindowEvent::MouseWheel { delta, .. } => browser.mouse_wheel(delta),
            WindowEvent::ModifiersChanged(m) => browser.modifiers_changed(m.state()),
            WindowEvent::KeyboardInput { event, .. } => browser.keyboard_input(&event),
            _ => {},
        }
        browser.process_pending();
        if browser.quit_requested() {
            self.shutdown(event_loop);
        }
    }
}

impl App {
    fn shutdown(&mut self, event_loop: &ActiveEventLoop) {
        if let App::Running(browser) = self {
            browser.save_session(true);
        }
        arara_core::crash::mark_shutdown();
        if let Ok(mut slot) = INSTANCE.lock() {
            slot.take();
        }
        *self = App::Done;
        event_loop.exit();
    }
}

/// Encerra o processo de conteúdo se o navegador morrer: sem isso, um
/// navegador derrubado (kill, crash) deixava renderers órfãos rodando.
fn watch_parent() {
    #[cfg(unix)]
    {
        let parent = std::os::unix::process::parent_id();
        let _ = std::thread::Builder::new()
            .name("parent-watch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if std::os::unix::process::parent_id() != parent {
                        std::process::exit(0);
                    }
                }
            });
    }
}

/// Escuta da instância única; solta (e apaga `instance.json`) ao fechar.
static INSTANCE: Mutex<Option<arara_platform::instance::Listener>> = Mutex::new(None);

/// No macOS, links abertos pelo sistema chegam por evento Apple.
fn register_open_url(proxy: EventLoopProxy<Wake>) {
    let proxy = Mutex::new(proxy);
    arara_platform::on_open_url(move |url| {
        if let Ok(p) = proxy.lock() {
            let _ = p.send_event(Wake::OpenUrls(vec![url]));
        }
    });
}

/// `--import ARQUIVO`: importa favoritos de um arquivo exportado.
fn import_file(store: &Store, file: &std::path::Path) {
    let Some(source) = arara_storage::import::Source::from_file(file) else {
        eprintln!("Arara: arquivo de favoritos não reconhecido: {}", file.display());
        return;
    };
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match arara_storage::import::read(&source)
        .map_err(|e| e.to_string())
        .and_then(|data| {
            store
                .import(&i18n::tf("import.folder", &[&name]), &data)
                .map_err(|e| e.to_string())
        }) {
        Ok(stats) => println!(
            "Arara: importados {} favorito(s), {} pasta(s), {} página(s) do histórico de {}",
            stats.bookmarks,
            stats.folders,
            stats.history,
            file.display()
        ),
        Err(e) => eprintln!("Arara: falha ao importar {}: {e}", file.display()),
    }
}

/// Início do processo, para as métricas de desempenho (`arara::metrics`).
pub static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn main() {
    STARTED.get_or_init(std::time::Instant::now);
    // Processos de conteúdo (renderers) são este mesmo binário relançado pelo Servo.
    let mut raw = std::env::args().skip(1);
    if let Some(first) = raw.next() {
        if first == "--version" {
            // A versão é uma palavra solta: o instalador procura por ela.
            let commit: String = option_env!("ARARA_COMMIT")
                .unwrap_or("local")
                .chars()
                .take(12)
                .collect();
            println!(
                "arara {} ({}, {commit})",
                env!("CARGO_PKG_VERSION"),
                updates::CHANNEL
            );
            return;
        }
        if first == "--apply-update" {
            let rest: Vec<String> = raw.collect();
            std::process::exit(updates::run_installer(&rest));
        }
        if first == "--content-process" {
            let token = raw.next().expect("token do processo de conteúdo ausente");
            // Antes de executar qualquer conteúdo da web: entra na sandbox.
            match arara_sandbox::enter_content_sandbox_with_ipc(&token) {
                Ok(()) => {},
                Err(arara_sandbox::SandboxError::Unsupported) => {
                    eprintln!("Arara: aviso: processo de conteúdo sem sandbox nesta plataforma");
                },
                Err(e) => {
                    // Falha fechada: nunca rodar conteúdo da web sem a sandbox prevista.
                    eprintln!("Arara: {e}");
                    std::process::exit(1);
                },
            }
            // Depois da sandbox: no Linux, os namespaces exigem uma só thread.
            watch_parent();
            servo::run_content_process(token);
            return;
        }
    }

    tracing_subscriber_init();
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("provedor criptográfico já instalado");

    let mut args = parse_args(std::env::args().skip(1));
    if args.screenshot_delay == 0 {
        args.screenshot_delay = 6;
    }
    // Já há uma janela deste perfil: ela abre as URLs e este processo sai.
    if !args.private && !args.automated() && !args.urls.is_empty() {
        let dir = profiles_root().join(args.profile.as_deref().unwrap_or("Default"));
        match arara_platform::instance::forward(&dir, &args.urls) {
            Ok(true) => return,
            Ok(false) => {},
            Err(e) => tracing::warn!("não foi possível falar com a janela aberta: {e}"),
        }
    }
    let event_loop = EventLoop::<Wake>::with_user_event()
        .build()
        .expect("falha ao criar o loop de eventos");
    let proxy = event_loop.create_proxy();
    register_open_url(proxy.clone());
    let private = args.private;
    let mut app = App::Starting { proxy, args };
    let result = event_loop.run_app(&mut app);
    // O motor precisa ter encerrado antes de apagar os dados da janela privativa.
    drop(app);
    if private {
        let dir = private_dir(std::process::id());
        if let Err(e) = std::fs::remove_dir_all(&dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "Arara: não foi possível apagar os dados privativos em {}: {e}",
                dir.display()
            );
        }
    }
    // Atualização pronta: instala depois que este processo terminar.
    if !private && result.is_ok() {
        updates::install_on_exit();
    }
    if let Err(e) = result {
        eprintln!("Arara: erro no loop de eventos: {e}");
        std::process::exit(1);
    }
}

/// Pasta temporária da janela privativa do processo `pid`.
/// Ícone da janela (barra de título e de tarefas no Windows e no X11; o
/// macOS usa o do pacote). Mesmo desenho de `packaging/icons/arara.svg`.
fn window_icon() -> Option<winit::window::Icon> {
    let decoder = png::Decoder::new(std::io::Cursor::new(
        &include_bytes!("../../../packaging/icons/arara-64.png")[..],
    ));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    winit::window::Icon::from_rgba(buf, info.width, info.height).ok()
}

fn private_dir(pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("arara-privativo-{pid}"))
}

/// Apaga pastas privativas deixadas por sessões que terminaram sem limpar
/// (travamento, kill). Só toca nas de processos que já não existem.
fn sweep_private_dirs() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix("arara-privativo-"))
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != std::process::id() && !process_alive(pid) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn process_alive(pid: u32) -> bool {
    if cfg!(unix) {
        std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    } else {
        // Sem como verificar com segurança: na dúvida, não apaga.
        true
    }
}

fn tracing_subscriber_init() {
    let filter = std::env::var("ARARA_LOG").unwrap_or_else(|_| "warn,arara=info".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icone_da_janela_carrega() {
        assert!(
            window_icon().is_some(),
            "packaging/icons/arara-64.png precisa ser RGBA de 8 bits"
        );
    }

    #[test]
    fn parses_args() {
        let a = parse_args(
            ["--private", "--profile", "Trabalho", "exemplo.com", "--x"]
                .into_iter()
                .map(String::from),
        );
        assert!(a.private);
        assert_eq!(a.profile.as_deref(), Some("Trabalho"));
        assert_eq!(a.urls, vec!["exemplo.com"]);
    }

    #[test]
    fn parses_webdriver_port() {
        let args = |v: &[&str]| parse_args(v.iter().map(|s| s.to_string()));
        assert_eq!(args(&[]).webdriver, None);
        assert_eq!(args(&["--webdriver"]).webdriver, Some(webdriver::DEFAULT_PORT));
        let a = args(&["--webdriver", "9515", "exemplo.com"]);
        assert_eq!(a.webdriver, Some(9515));
        assert_eq!(a.urls, vec!["exemplo.com"]);
        // Um endereço depois da opção não é confundido com a porta.
        let a = args(&["--webdriver", "exemplo.com"]);
        assert_eq!(a.webdriver, Some(webdriver::DEFAULT_PORT));
        assert_eq!(a.urls, vec!["exemplo.com"]);
    }

    #[test]
    fn tokens_are_random_hex() {
        let (a, b) = (random_token(), random_token());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
