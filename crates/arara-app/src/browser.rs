//! Uma janela do navegador: compõe a interface (webview `arara://ui`) e a
//! aba ativa na mesma superfície OpenGL, encaminha entrada e mantém o modelo
//! de abas (`arara-core`) sincronizado com as webviews do Servo.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::Receiver;

use std::sync::Mutex;

use arara_core::{Command, Profile, Session, Settings, Shortcut, Tab, TabId, TabStrip, WindowSnapshot};
use arara_net::{OmniboxInput, SearchEngine};
use arara_privacy::Shield;
use arara_storage::Store;
use euclid::{Point2D, Rect, Scale, Size2D};
use servo::DevicePoint;
use servo::{
    Cursor, InputEvent, LoadStatus, MouseButton, MouseButtonAction, MouseButtonEvent, MouseLeftViewportEvent,
    MouseMoveEvent, OffscreenRenderingContext, RenderingContext, Servo, WebView, WebViewBuilder, WebViewId,
    WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
};
use url::Url;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseScrollDelta};
use winit::keyboard::ModifiersState;
use winit::window::{CursorIcon, Window};

use crate::delegate::{ContentDelegate, EngineEvent, EventQueue, UiDelegate};
use crate::keys;
use crate::popup::{Popup, Viewport};
use crate::ui::{UiAction, UiMessage, UiState, UiTab};

/// Altura base da interface (abas + barra), em pixels CSS.
pub const TOOLBAR_CSS_HEIGHT: f32 = 84.0;
const NEW_TAB_URL: &str = "arara://newtab/";
const ZOOM_STEP: f32 = 1.1;

pub struct BrowserConfig {
    /// Servidor WebDriver ligado (`--webdriver`).
    pub webdriver: Option<crate::webdriver::WebDriverState>,
    pub profile: Profile,
    pub private: bool,
    pub initial_urls: Vec<Url>,
    pub restore_session: bool,
    /// Captura de tela agendada: caminho e instante.
    pub screenshot: Option<(std::path::PathBuf, std::time::Instant, bool)>,
}

/// Resultados de trabalho feito em segundo plano.
/// Aplica ao bloqueador as escolhas do usuário (interruptores, sites
/// desligados, categorias do AraraShield e listas próprias).
pub fn apply_shield_settings(shield: &mut Shield, s: &Settings) {
    shield.set_enabled(s.shield_enabled);
    shield.set_disabled_sites(s.shield_disabled_sites.iter().cloned());
    let domains = shield.domains_mut();
    domains.set_categories(arara_privacy::arara_shield::Categories {
        advertising: s.shield_ads,
        tracking: s.shield_tracking,
        gambling: s.shield_gambling,
        adult: s.shield_family,
    });
    domains.set_user_lists(s.shield_allow.iter().cloned(), s.shield_deny.iter().cloned());
}

/// Script de localizar na página (ver `ui/find.js`).
const FIND_JS: &str = include_str!("../ui/find.js");
const DOWNLOAD_JS: &str = include_str!("../ui/download.js");

pub enum Background {
    /// Novo bloqueador (listas completas carregadas ou atualizadas).
    Shield(Shield),
}

/// Estado compartilhado criado na inicialização.
pub struct Shared {
    pub store: Store,
    pub shield: Rc<RefCell<Shield>>,
    pub engines: Vec<SearchEngine>,
    pub settings: Arc<Mutex<Settings>>,
    pub settings_path: Option<std::path::PathBuf>,
    pub blocked_total: Arc<AtomicU64>,
    /// `None` na janela privativa (nada vai para o disco).
    pub crashes: Option<arara_core::CrashStore>,
    pub devtools: Arc<crate::devtools::DevtoolsState>,
    pub downloads: arara_download::Manager,
    /// Ligado pelo gerenciador quando algum download muda.
    pub downloads_changed: Arc<std::sync::atomic::AtomicBool>,
    pub inspector: Arc<crate::inspector::Inspector>,
    /// Rascunho e estado do relatório "Site não funciona" (`arara://report`).
    pub report: crate::report::Shared,
}

// A ordem dos campos é a ordem de destruição e importa: primeiro as webviews,
// depois o Servo (cujo `Drop` faz o desligamento ordenado, inclusive da
// thread de WebGL), depois os contextos GL e por último a janela. Na ordem
// inversa, a thread de WebGL do Servo entra em pânico ao sair (surfman).
pub struct Browser {
    webviews: HashMap<TabId, WebView>,
    ui_webview: WebView,
    popup_webview: WebView,
    popup: Option<Popup>,
    content_delegate: Rc<ContentDelegate>,
    servo: Servo,
    ui_ctx: Rc<OffscreenRenderingContext>,
    content_ctx: Rc<OffscreenRenderingContext>,
    popup_ctx: Rc<OffscreenRenderingContext>,
    window_ctx: Rc<WindowRenderingContext>,
    window: Rc<Window>,
    ui_ready: bool,
    popup_ready: bool,
    /// Altura atual da interface em pixels CSS (cresce com a lista de sugestões).
    ui_css_height: f32,

    tabs: TabStrip,
    by_webview: HashMap<WebViewId, TabId>,
    /// Abas restauradas que ainda não têm webview (carregadas ao ativar).
    pending_load: HashSet<TabId>,
    /// Início da carga de cada aba (métricas de desempenho).
    load_started: HashMap<TabId, std::time::Instant>,
    /// Navegações iniciadas pela omnibox (contam como "digitadas" no histórico).
    typed: HashSet<TabId>,

    events: EventQueue,
    ui_messages: Receiver<UiMessage>,
    background: Receiver<Background>,

    profile: Profile,
    store: Store,
    shield: Rc<RefCell<Shield>>,
    engines: Vec<SearchEngine>,
    settings: Arc<Mutex<Settings>>,
    settings_path: Option<std::path::PathBuf>,
    crashes: Option<arara_core::CrashStore>,
    devtools: Arc<crate::devtools::DevtoolsState>,
    downloads: arara_download::Manager,
    downloads_changed: Arc<std::sync::atomic::AtomicBool>,
    private: bool,

    modifiers: ModifiersState,
    cursor: PhysicalPosition<f64>,
    pointer_in_ui: bool,
    ui_focused: bool,
    ui_dirty: bool,
    session_dirty: bool,
    quit_requested: bool,
    screenshot: Option<(std::path::PathBuf, std::time::Instant, bool)>,
    webdriver: Option<crate::webdriver::WebDriverState>,
    inspector: Arc<crate::inspector::Inspector>,
    report: crate::report::Shared,
}

impl Browser {
    pub fn new(
        window: Rc<Window>,
        servo: Servo,
        window_ctx: Rc<WindowRenderingContext>,
        config: BrowserConfig,
        shared: Shared,
        ui_messages: Receiver<UiMessage>,
        background: Receiver<Background>,
    ) -> Self {
        let Shared {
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
        } = shared;
        let size = window.inner_size();
        let hidpi = window.scale_factor() as f32;
        let ui_h = (TOOLBAR_CSS_HEIGHT * hidpi).round() as u32;
        let ui_ctx = Rc::new(window_ctx.offscreen_context(PhysicalSize::new(size.width.max(1), ui_h.max(1))));
        let content_ctx = Rc::new(window_ctx.offscreen_context(PhysicalSize::new(
            size.width.max(1),
            size.height.saturating_sub(ui_h).max(1),
        )));

        let events: EventQueue = Rc::new(RefCell::new(VecDeque::new()));

        let ui_delegate = Rc::new(UiDelegate {
            window: window.clone(),
            events: events.clone(),
            popup: false,
        });
        let ui_webview = WebViewBuilder::new(&servo, ui_ctx.clone())
            .url(Url::parse("arara://ui/toolbar.html").expect("URL fixa"))
            .hidpi_scale_factor(Scale::new(hidpi))
            .delegate(ui_delegate)
            .build();
        ui_webview.show();

        // Webview dos pop-ups (<select>, menus, diálogos): criada uma vez e
        // redimensionada a cada uso, para abrir sem atraso.
        let popup_ctx = Rc::new(window_ctx.offscreen_context(PhysicalSize::new(320, 240)));
        let popup_delegate = Rc::new(UiDelegate {
            window: window.clone(),
            events: events.clone(),
            popup: true,
        });
        let popup_webview = WebViewBuilder::new(&servo, popup_ctx.clone())
            .url(Url::parse("arara://ui/popup.html").expect("URL fixa"))
            .hidpi_scale_factor(Scale::new(hidpi))
            .delegate(popup_delegate)
            .build();

        let content_delegate = Rc::new(ContentDelegate {
            window: window.clone(),
            events: events.clone(),
            shield: shield.clone(),
            content_ctx: content_ctx.clone(),
            hidpi,
            blocked_total,
            settings: settings.clone(),
            me: RefCell::new(Weak::new()),
            inspector: inspector.clone(),
        });
        *content_delegate.me.borrow_mut() = Rc::downgrade(&content_delegate);

        let mut browser = Browser {
            window,
            servo,
            window_ctx,
            ui_ctx,
            content_ctx,
            ui_webview,
            ui_ready: false,
            popup_ctx,
            popup_webview,
            popup_ready: false,
            popup: None,
            ui_css_height: TOOLBAR_CSS_HEIGHT,
            tabs: TabStrip::new(),
            webviews: HashMap::new(),
            by_webview: HashMap::new(),
            pending_load: HashSet::new(),
            load_started: HashMap::new(),
            typed: HashSet::new(),
            content_delegate,
            crashes,
            devtools,
            downloads,
            downloads_changed,
            events,
            ui_messages,
            background,
            profile: config.profile,
            store,
            shield,
            engines,
            settings,
            settings_path,
            private: config.private,
            modifiers: ModifiersState::empty(),
            cursor: PhysicalPosition::new(0.0, 0.0),
            pointer_in_ui: false,
            ui_focused: false,
            ui_dirty: true,
            session_dirty: false,
            quit_requested: false,
            screenshot: config.screenshot,
            webdriver: config.webdriver,
            inspector,
            report,
        };
        browser.apply_settings();
        browser.open_initial_tabs(config.initial_urls, config.restore_session);
        browser
    }

    pub fn servo(&self) -> &Servo {
        &self.servo
    }

    pub fn quit_requested(&self) -> bool {
        self.quit_requested
    }

    fn hidpi(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    /// Altura da barra fixa (sem a lista de sugestões), em pixels físicos.
    fn toolbar_px(&self) -> u32 {
        (TOOLBAR_CSS_HEIGHT * self.hidpi()).round() as u32
    }

    fn ui_px(&self) -> u32 {
        (self.ui_css_height * self.hidpi()).round() as u32
    }

    // ------------------------------------------------------------------
    // Abas
    // ------------------------------------------------------------------

    fn open_initial_tabs(&mut self, urls: Vec<Url>, restore: bool) {
        if restore && !self.private {
            match Session::load(&self.profile.session_file()) {
                Ok(Some(session)) => {
                    if session.crashed() {
                        tracing::warn!("a sessão anterior terminou de forma inesperada; restaurando abas");
                    }
                    if let Some(window) = session.windows.first()
                        && !window.tabs.is_empty()
                    {
                        self.tabs = window.restore();
                        self.pending_load = self.tabs.tabs().iter().map(|t| t.id).collect();
                    }
                },
                Ok(None) => {},
                Err(e) => tracing::error!("não foi possível ler a sessão: {e}"),
            }
        }
        for url in urls {
            self.open_tab(Some(url), true);
        }
        if self.tabs.is_empty() {
            self.open_tab(None, true);
        }
        if let Some(id) = self.tabs.active_id() {
            self.activate(id);
        }
        // Marca a sessão como "em uso" para detectar crash no próximo início.
        self.save_session(false);
    }

    /// Marca a interface como pronta; na primeira vez, registra a métrica de início.
    fn set_ui_ready(&mut self) {
        if !self.ui_ready
            && let Some(start) = crate::STARTED.get()
        {
            tracing::info!(target: "arara::metrics", "interface_pronta_ms={}", start.elapsed().as_millis());
        }
        self.ui_ready = true;
    }

    fn new_webview(&mut self, tab: TabId, url: Url) -> WebView {
        // O `Started` da primeira carga pode chegar antes do registro da webview.
        self.load_started.insert(tab, std::time::Instant::now());
        let webview = WebViewBuilder::new(&self.servo, self.content_ctx.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(self.hidpi()))
            .delegate(self.content_delegate.clone())
            .build();
        self.register_webview(tab, webview.clone());
        webview
    }

    fn register_webview(&mut self, tab: TabId, webview: WebView) {
        self.by_webview.insert(webview.id(), tab);
        self.webviews.insert(tab, webview);
        self.pending_load.remove(&tab);
    }

    fn open_tab(&mut self, url: Option<Url>, activate: bool) -> TabId {
        let tab = Tab::new(url.clone());
        let id = match self.tabs.active_id() {
            Some(current) => self.tabs.open_after(tab, current, activate),
            None => self.tabs.open(tab, activate),
        };
        let target = url.unwrap_or_else(|| Url::parse(NEW_TAB_URL).expect("URL fixa"));
        self.new_webview(id, target);
        if activate {
            self.activate(id);
        }
        self.mark_changed();
        id
    }

    fn activate(&mut self, id: TabId) {
        if self.tabs.active_id() != Some(id) {
            self.dismiss_popup();
        }
        if !self.tabs.activate(id) {
            return;
        }
        // Abas restauradas só criam a webview quando ativadas.
        if self.pending_load.contains(&id) {
            let url = self
                .tabs
                .get(id)
                .and_then(|t| t.url.clone())
                .unwrap_or_else(|| Url::parse(NEW_TAB_URL).expect("URL fixa"));
            self.new_webview(id, url);
        }
        for (tab, webview) in &self.webviews {
            if *tab == id {
                webview.show();
                webview.set_focused(!self.ui_focused);
            } else {
                webview.hide();
                webview.set_focused(false);
            }
        }
        let is_new_tab = self
            .tabs
            .get(id)
            .and_then(|t| t.url.as_ref())
            .is_none_or(is_new_tab_url);
        if is_new_tab {
            self.focus_location();
        }
        self.update_window_title();
        self.mark_changed();
        self.window.request_redraw();
    }

    fn close_tab(&mut self, id: TabId) {
        if let Some(webview) = self.webviews.remove(&id) {
            self.by_webview.remove(&webview.id());
        }
        self.pending_load.remove(&id);
        self.typed.remove(&id);
        let next = self.tabs.close(id);
        match next {
            Some(next) => self.activate(next),
            None => {
                if self.tabs.is_empty() {
                    // Fechar a última aba encerra a janela, como no Chrome.
                    self.quit_requested = true;
                }
            },
        }
        self.mark_changed();
    }

    fn active_webview(&self) -> Option<&WebView> {
        self.tabs.active_id().and_then(|id| self.webviews.get(&id))
    }

    fn mark_changed(&mut self) {
        self.ui_dirty = true;
        self.session_dirty = true;
    }

    // ------------------------------------------------------------------
    // Navegação
    // ------------------------------------------------------------------

    fn navigate_input(&mut self, input: &str) {
        let Some(result) = arara_net::classify(input, &self.engines) else {
            return;
        };
        let url = result.url().clone();
        let id = match self.tabs.active_id() {
            Some(id) => id,
            None => self.open_tab(None, true),
        };
        if matches!(result, OmniboxInput::Url(_)) {
            self.typed.insert(id);
        }
        self.load_in_tab(id, url);
        self.focus_content();
    }

    fn load_in_tab(&mut self, id: TabId, url: Url) {
        self.load_started.insert(id, std::time::Instant::now());
        self.tabs.update(id, |t| {
            t.url = Some(url.clone());
            t.blocked_requests = 0;
        });
        match self.webviews.get(&id) {
            Some(webview) => webview.load(url),
            None => {
                self.new_webview(id, url);
            },
        }
        self.mark_changed();
    }

    /// Abre a barra de localizar na interface (Cmd/Ctrl+F).
    fn open_find(&mut self) {
        self.ui_focused = true;
        if let Some(webview) = self.active_webview() {
            webview.set_focused(false);
        }
        self.ui_webview.set_focused(true);
        if self.ui_ready {
            self.ui_webview
                .evaluate_javascript("window.arara && arara.openFind()", |_| {});
        }
    }

    /// Executa a busca na aba ativa e devolve "atual/total" à barra.
    /// `query` `None` limpa os destaques.
    fn find_in_page(&mut self, query: Option<String>, dir: i32) {
        let Some(webview) = self.active_webview() else {
            return;
        };
        let query = query.map_or_else(
            || "null".to_owned(),
            |q| serde_json::to_string(&q).unwrap_or_default(),
        );
        let script = format!("({FIND_JS})({query}, {})", dir.signum());
        // O callback roda com o avaliador de JS do Servo emprestado: chamar
        // `evaluate_javascript` de novo ali entra em pânico. Só enfileiramos.
        let events = self.events.clone();
        let window = self.window.clone();
        webview.evaluate_javascript(script, move |result| {
            let text = match result {
                Ok(servo::JSValue::String(s)) => s,
                Ok(_) => "0/0".to_owned(),
                Err(e) => {
                    tracing::debug!("localizar: {e:?}");
                    "0/0".to_owned()
                },
            };
            events.borrow_mut().push_back(EngineEvent::FindResult(text));
            window.request_redraw();
        });
    }

    fn focus_location(&mut self) {
        self.ui_focused = true;
        if let Some(webview) = self.active_webview() {
            webview.set_focused(false);
        }
        self.ui_webview.set_focused(true);
        if self.ui_ready {
            self.ui_webview
                .evaluate_javascript("window.arara && arara.focusLocation()", |_| {});
        }
    }

    fn focus_content(&mut self) {
        self.ui_focused = false;
        self.ui_webview.set_focused(false);
        if let Some(webview) = self.active_webview() {
            webview.set_focused(true);
        }
    }

    pub fn execute(&mut self, command: Command) {
        let active = self.tabs.active_id();
        match command {
            Command::NewTab => {
                self.open_tab(None, true);
            },
            Command::NewWindow | Command::NewPrivateWindow => {
                let mut cmd = std::process::Command::new(std::env::current_exe().unwrap_or_default());
                if command == Command::NewPrivateWindow {
                    cmd.arg("--private");
                } else {
                    cmd.arg("--no-restore");
                }
                if let Err(e) = cmd.spawn() {
                    tracing::error!("não foi possível abrir nova janela: {e}");
                }
            },
            Command::CloseTab => {
                if let Some(id) = active {
                    self.close_tab(id);
                }
            },
            Command::ReopenClosedTab => {
                if let Some(id) = self.tabs.reopen_closed() {
                    let url = self
                        .tabs
                        .get(id)
                        .and_then(|t| t.url.clone())
                        .unwrap_or_else(|| Url::parse(NEW_TAB_URL).expect("URL fixa"));
                    self.new_webview(id, url);
                    self.activate(id);
                }
            },
            Command::NextTab => {
                if let Some(id) = self.tabs.cycle(1) {
                    self.activate(id);
                }
            },
            Command::PreviousTab => {
                if let Some(id) = self.tabs.cycle(-1) {
                    self.activate(id);
                }
            },
            Command::SelectTab { index } => {
                if let Some(id) = self.tabs.tabs().get(index).map(|t| t.id) {
                    self.activate(id);
                }
            },
            Command::SelectLastTab => {
                if let Some(id) = self.tabs.tabs().last().map(|t| t.id) {
                    self.activate(id);
                }
            },
            Command::FocusLocation => self.focus_location(),
            Command::Back => {
                if let Some(w) = self.active_webview() {
                    w.go_back(1);
                }
            },
            Command::Forward => {
                if let Some(w) = self.active_webview() {
                    w.go_forward(1);
                }
            },
            Command::Reload | Command::HardReload => {
                if let Some(w) = self.active_webview() {
                    w.reload();
                }
            },
            Command::Stop => {
                // O Servo 0.8 não expõe "parar carregamento"; voltar ao
                // estado anterior seria pior. Apenas atualiza a UI.
                self.ui_dirty = true;
            },
            Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => {
                if let Some(w) = self.active_webview() {
                    let zoom = match command {
                        Command::ZoomIn => w.page_zoom() * ZOOM_STEP,
                        Command::ZoomOut => w.page_zoom() / ZOOM_STEP,
                        _ => 1.0,
                    };
                    w.set_page_zoom(zoom.clamp(0.25, 5.0));
                }
            },
            Command::Bookmark => self.toggle_bookmark(),
            Command::ShowHistory => {
                self.open_tab(Url::parse("arara://history/").ok(), true);
            },
            Command::ShowSettings => {
                self.open_tab(Url::parse("arara://settings/").ok(), true);
            },
            Command::ShowBookmarks => {
                self.open_tab(Url::parse("arara://bookmarks/").ok(), true);
            },
            Command::ShowAbout => {
                self.open_tab(Url::parse("arara://about/").ok(), true);
            },
            Command::ReportSite => {
                let draft = self.tabs.active().and_then(|tab| {
                    let url = tab.url.clone()?;
                    let console_errors = self
                        .webviews
                        .get(&tab.id)
                        .map(|w| self.inspector.errors(w.id()))
                        .unwrap_or_default();
                    Some(crate::report::Draft { url, console_errors })
                });
                if let Ok(mut state) = self.report.lock() {
                    state.draft = draft;
                    state.status = crate::report::Status::Idle;
                }
                self.open_tab(Url::parse("arara://report/").ok(), true);
            },
            Command::ShowDownloads => {
                self.open_tab(Url::parse("arara://downloads/").ok(), true);
            },
            Command::Find => self.open_find(),
            Command::ToggleDevTools => {
                // Inspetor embutido da aba atual. Também libera, por alguns
                // minutos, a conexão do depurador remoto (`arara://devtools`).
                self.devtools.arm();
                let inspecting_inspector = self
                    .active_webview()
                    .and_then(WebView::url)
                    .is_some_and(|u| u.scheme() == "arara" && u.host_str() == Some("inspect"));
                if !inspecting_inspector && let Some(webview) = self.active_webview().cloned() {
                    let url = webview.url().map(|u| u.to_string()).unwrap_or_default();
                    self.inspector.set_target(webview.id(), url);
                    self.inspect_snapshot();
                }
                self.open_tab(Url::parse("arara://inspect/").ok(), true);
            },
            Command::InspectRefresh => {
                self.inspect_snapshot();
                if let Some(node) = self.inspector.selected() {
                    self.inspect_style(node);
                }
            },
            Command::InspectStyle { node } => {
                self.inspector.select(node);
                self.inspect_style(node);
            },
            Command::Print => {
                tracing::info!("comando ainda não suportado pelo motor: {command:?}");
            },
            Command::Quit => self.quit_requested = true,
        }
        self.window.request_redraw();
    }

    fn start_download(&mut self, webview: servo::WebViewId, url: String, name: Option<String>) {
        let referrer = self
            .by_webview
            .get(&webview)
            .and_then(|id| self.tabs.get(*id))
            .and_then(|t| t.url.as_ref())
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .map(|u| u.to_string());
        // Cookies do site, como numa navegação normal de topo.
        let cookies = Url::parse(&url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .map(|u| {
                self.servo
                    .site_data_manager()
                    .cookies_for_url(u, servo::CookieSource::HTTP)
                    .iter()
                    .map(|c| format!("{}={}", c.name(), c.value()))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .filter(|c| !c.is_empty());
        self.downloads.start(arara_download::Request {
            url,
            referrer,
            cookies,
            user_agent: Some(servo::prefs::get().user_agent.clone()),
            suggested_name: name,
        });
        self.ui_dirty = true;
    }

    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.tabs.active() else { return };
        let Some(url) = tab.url.clone() else { return };
        if !matches!(url.scheme(), "http" | "https" | "file") {
            return;
        }
        let title = tab.display_title();
        if let Err(e) = self.store.toggle_bookmark(&url, &title) {
            tracing::error!("erro ao salvar favorito: {e}");
        }
        self.ui_dirty = true;
    }

    /// Aplica as configurações atuais (na inicialização e quando mudam).
    fn apply_settings(&mut self) {
        let s = match self.settings.lock() {
            Ok(s) => s.clone(),
            Err(_) => return,
        };
        // O buscador escolhido vai para o início da lista (é o padrão da omnibox).
        if let Some(pos) = self.engines.iter().position(|e| e.keyword == s.search_engine) {
            let engine = self.engines.remove(pos);
            self.engines.insert(0, engine);
        }
        apply_shield_settings(&mut self.shield.borrow_mut(), &s);
        self.ui_dirty = true;
    }

    fn persist_settings(&self, f: impl FnOnce(&mut Settings)) {
        let Ok(mut s) = self.settings.lock() else { return };
        f(&mut s);
        if let Some(path) = &self.settings_path
            && let Err(e) = s.save(path)
        {
            tracing::error!("não foi possível salvar as configurações: {e}");
        }
    }

    fn clear_browsing_data(&mut self, since: i64) {
        if since == 0 {
            // "Todo o período": também cookies e armazenamento dos sites.
            let manager = self.servo.site_data_manager();
            manager.clear_cookies(None);
            let sites: Vec<String> = manager
                .site_data(servo::StorageType::all())
                .iter()
                .map(|s| s.name().to_owned())
                .collect();
            let refs: Vec<&str> = sites.iter().map(String::as_str).collect();
            manager.clear_site_data(&refs, servo::StorageType::all());
        }
        if let Err(e) = self.store.clear_history_since(since) {
            tracing::error!("erro ao limpar histórico: {e}");
        }
        self.ui_dirty = true;
    }

    fn toggle_shield_for_active(&mut self) {
        let Some(url) = self.tabs.active().and_then(|t| t.url.clone()) else {
            return;
        };
        let disabled = {
            let mut shield = self.shield.borrow_mut();
            let on = shield.site_enabled(&url);
            shield.set_site_enabled(&url, !on);
            shield.disabled_sites()
        };
        self.persist_settings(|s| s.shield_disabled_sites = disabled);
        if let Some(w) = self.active_webview() {
            w.reload();
        }
        self.ui_dirty = true;
    }

    // ------------------------------------------------------------------
    // Eventos do motor e da UI
    // ------------------------------------------------------------------

    /// Processa tudo que os delegates e a UI enfileiraram.
    pub fn process_pending(&mut self) {
        while let Some(cmd) = self.webdriver.as_ref().and_then(|w| w.rx.try_recv().ok()) {
            self.webdriver_command(cmd);
        }
        loop {
            let event = self.events.borrow_mut().pop_front();
            match event {
                Some(event) => self.handle_engine_event(event),
                None => break,
            }
        }
        while let Ok(msg) = self.ui_messages.try_recv() {
            self.handle_ui_message(msg);
        }
        if self
            .downloads_changed
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            self.ui_dirty = true;
        }
        while let Ok(Background::Shield(mut shield)) = self.background.try_recv() {
            // Mantém as escolhas do usuário ao trocar o motor de filtros.
            if let Ok(s) = self.settings.lock() {
                apply_shield_settings(&mut shield, &s);
            }
            *self.shield.borrow_mut() = shield;
        }
        if self.ui_dirty && self.ui_ready {
            self.push_ui_state();
        }
        if self.session_dirty {
            self.save_session(false);
        }
    }

    fn handle_engine_event(&mut self, event: EngineEvent) {
        if let Some(wd) = self.webdriver.as_mut() {
            match &event {
                EngineEvent::LoadStatus(wv, LoadStatus::Complete) => wd.load_complete(*wv),
                EngineEvent::Closed(wv) => wd.webview_closed(*wv),
                _ => {},
            }
        }
        match event {
            EngineEvent::InputHandled(id) => {
                if let Some(wd) = self.webdriver.as_mut() {
                    wd.input_handled(id);
                }
            },
            EngineEvent::FindResult(text) => {
                let json = serde_json::to_string(&text).unwrap_or_else(|_| "\"0/0\"".into());
                self.ui_webview
                    .evaluate_javascript(format!("window.arara && arara.findResult({json})"), |_| {});
            },
            EngineEvent::UiLoaded => {
                self.set_ui_ready();
                self.ui_dirty = true;
                if self.ui_focused {
                    self.focus_location();
                }
            },
            EngineEvent::ShowControl(wv, control) => self.show_control(wv, control),
            EngineEvent::HideControl(id) => {
                tracing::debug!("motor pediu para esconder o controle");
                if self.popup.as_ref().is_some_and(|p| p.id() == Some(id)) {
                    self.popup = None;
                    self.popup_webview.hide();
                    self.window.request_redraw();
                }
            },
            EngineEvent::CursorChanged(cursor) => self.window.set_cursor(to_cursor_icon(cursor)),
            EngineEvent::NewWebView { opener, webview } => {
                let opener_tab = self.by_webview.get(&opener).copied();
                let tab = Tab::new(webview.url());
                let id = match opener_tab {
                    Some(o) => self.tabs.open_after(tab, o, true),
                    None => self.tabs.open(tab, true),
                };
                self.register_webview(id, webview);
                self.activate(id);
            },
            EngineEvent::UrlChanged(wv, url) => {
                if let Some(id) = self.by_webview.get(&wv).copied() {
                    self.tabs.update(id, |t| t.url = Some(url));
                    self.mark_changed();
                }
            },
            EngineEvent::TitleChanged(wv, title) => {
                if let Some(id) = self.by_webview.get(&wv).copied() {
                    let title = title.unwrap_or_default();
                    self.tabs.update(id, |t| t.title = title.clone());
                    if let Some(url) = self.tabs.get(id).and_then(|t| t.url.clone())
                        && !self.private
                        && !title.is_empty()
                    {
                        let _ = self.store.set_title(&url, &title);
                    }
                    self.update_window_title();
                    self.mark_changed();
                }
            },
            EngineEvent::LoadStatus(wv, status) => {
                let Some(id) = self.by_webview.get(&wv).copied() else {
                    return;
                };
                let loading = status != LoadStatus::Complete;
                if status == LoadStatus::Started {
                    self.tabs.update(id, |t| t.blocked_requests = 0);
                    self.load_started
                        .entry(id)
                        .or_insert_with(std::time::Instant::now);
                }
                self.tabs.update(id, |t| t.loading = loading);
                if status == LoadStatus::Complete {
                    if let Some(start) = self.load_started.remove(&id) {
                        let tab = self.tabs.get(id);
                        tracing::info!(
                            target: "arara::metrics",
                            "carga_ms={} bloqueados={} url={}",
                            start.elapsed().as_millis(),
                            tab.map_or(0, |t| t.blocked_requests),
                            tab.and_then(|t| t.url.as_ref()).map_or("", |u| u.as_str()),
                        );
                    }
                    self.record_visit(id);
                    if let Some(w) = self.webviews.get(&id) {
                        w.evaluate_javascript(DOWNLOAD_JS, |_| {});
                    }
                }
                self.mark_changed();
            },
            EngineEvent::HistoryChanged(wv) => {
                if let Some(id) = self.by_webview.get(&wv).copied()
                    && let Some(w) = self.webviews.get(&id)
                {
                    let (back, fwd) = (w.can_go_back(), w.can_go_forward());
                    self.tabs.update(id, |t| {
                        t.can_go_back = back;
                        t.can_go_forward = fwd;
                    });
                    self.mark_changed();
                }
            },
            EngineEvent::Download { webview, url, name } => self.start_download(webview, url, name),
            EngineEvent::Blocked(wv) => {
                if let Some(id) = self.by_webview.get(&wv).copied() {
                    self.tabs.update(id, |t| t.blocked_requests += 1);
                    self.ui_dirty = true;
                }
            },
            EngineEvent::Redirect(wv, url) => {
                if let Some(id) = self.by_webview.get(&wv).copied() {
                    self.load_in_tab(id, url);
                }
            },
            EngineEvent::Closed(wv) => {
                self.inspector.closed(wv);
                if let Some(id) = self.by_webview.get(&wv).copied() {
                    self.close_tab(id);
                }
            },
            EngineEvent::Crashed(wv, reason, backtrace) => {
                tracing::error!("a aba travou: {reason}");
                let id = self.by_webview.get(&wv).copied();
                if let Some(store) = &self.crashes {
                    let page = id.and_then(|id| self.tabs.get(id)).and_then(|t| t.url.clone());
                    let report = arara_core::CrashReport::new(
                        arara_core::CrashKind::Content,
                        reason,
                        backtrace,
                        page.as_ref(),
                    );
                    match store.write(&report) {
                        Ok(path) => tracing::info!("relatório de travamento: {}", path.display()),
                        Err(e) => tracing::warn!("não foi possível gravar o relatório: {e}"),
                    }
                }
                if let Some(id) = id {
                    self.tabs.update(id, |t| {
                        t.loading = false;
                        t.title = "Esta página travou".into();
                    });
                    self.mark_changed();
                }
            },
        }
    }

    fn record_visit(&mut self, id: TabId) {
        if self.private {
            return;
        }
        let Some(tab) = self.tabs.get(id) else { return };
        let Some(url) = tab.url.clone() else { return };
        let title = (!tab.title.is_empty()).then(|| tab.title.clone());
        let typed = self.typed.remove(&id);
        if let Err(e) = self.store.record_visit(&url, title.as_deref(), typed) {
            tracing::error!("erro ao gravar histórico: {e}");
        }
    }

    fn handle_ui_message(&mut self, msg: UiMessage) {
        match msg {
            UiMessage::Command(cmd) => self.execute(cmd),
            UiMessage::Ui(action) => match action {
                UiAction::UiReady => {
                    self.set_ui_ready();
                    self.ui_dirty = true;
                },
                UiAction::Navigate { input } => self.navigate_input(&input),
                UiAction::Activate { id } => self.activate(TabId(id)),
                UiAction::Close { id } => self.close_tab(TabId(id)),
                UiAction::Pin { id, pinned } => {
                    self.tabs.set_pinned(TabId(id), pinned);
                    self.mark_changed();
                },
                UiAction::UiHeight { px } => {
                    let px = px.clamp(TOOLBAR_CSS_HEIGHT, 600.0);
                    if (px - self.ui_css_height).abs() > 0.5 {
                        self.ui_css_height = px;
                        self.relayout();
                    }
                },
                UiAction::UiFocus => {
                    self.ui_focused = true;
                    if let Some(w) = self.active_webview() {
                        w.set_focused(false);
                    }
                },
                UiAction::FocusContent => self.focus_content(),
                UiAction::ShieldToggle => self.toggle_shield_for_active(),
                UiAction::PopupReady => self.popup_ready = true,
                UiAction::SettingsChanged => self.apply_settings(),
                UiAction::ClearBrowsingData { since } => self.clear_browsing_data(since),
                UiAction::ControlResponse { ok, choice, value } => {
                    let command = self
                        .popup
                        .take()
                        .and_then(|popup| popup.respond(ok, choice, value));
                    self.popup_webview.hide();
                    self.focus_content();
                    if let Some(command) = command {
                        self.execute(command);
                    }
                },
                UiAction::ShowMenu { right } => self.show_app_menu(right),
                UiAction::FindQuery { query, dir } => self.find_in_page(Some(query), dir),
                UiAction::FindClose => {
                    self.find_in_page(None, 1);
                    self.focus_content();
                },
            },
        }
        self.window.request_redraw();
    }

    fn viewport(&self) -> Viewport {
        let size = self.window.inner_size();
        let hidpi = self.hidpi();
        Viewport {
            width: size.width as f32 / hidpi,
            height: size.height as f32 / hidpi,
            content_top: TOOLBAR_CSS_HEIGHT,
            hidpi,
        }
    }

    fn show_control(&mut self, webview: WebViewId, control: servo::EmbedderControl) {
        // Só a aba ativa pode abrir pop-ups; os demais são respondidos por padrão.
        let is_active = self.by_webview.get(&webview).copied() == self.tabs.active_id();
        tracing::debug!(
            is_active,
            popup_ready = self.popup_ready,
            "controle pedido pela página"
        );
        if !is_active || !self.popup_ready {
            return;
        }
        self.dismiss_popup();
        let origin = self
            .tabs
            .active()
            .and_then(|t| t.url.as_ref())
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let popup = match Popup::for_control(control, self.viewport(), origin) {
            Ok(popup) => popup,
            Err(other) => {
                tracing::info!("controle ainda não suportado; usando resposta padrão");
                drop(other);
                return;
            },
        };
        self.open_popup(popup);
    }

    fn show_app_menu(&mut self, anchor_right: f32) {
        if !self.popup_ready {
            return;
        }
        self.dismiss_popup();
        use crate::i18n::t;
        let entries: &[(&str, Option<Command>)] = &[
            (t("menu.new_tab"), Some(Command::NewTab)),
            (t("menu.new_window"), Some(Command::NewWindow)),
            (t("menu.new_private"), Some(Command::NewPrivateWindow)),
            ("", None),
            (t("menu.history"), Some(Command::ShowHistory)),
            (t("menu.bookmarks"), Some(Command::ShowBookmarks)),
            (t("menu.downloads"), Some(Command::ShowDownloads)),
            (t("menu.reopen"), Some(Command::ReopenClosedTab)),
            ("", None),
            (t("menu.zoom_in"), Some(Command::ZoomIn)),
            (t("menu.zoom_out"), Some(Command::ZoomOut)),
            (t("menu.zoom_reset"), Some(Command::ZoomReset)),
            ("", None),
            (t("menu.report"), Some(Command::ReportSite)),
            (t("menu.settings"), Some(Command::ShowSettings)),
            (t("menu.about"), Some(Command::ShowAbout)),
            (t("menu.quit"), Some(Command::Quit)),
        ];
        let popup = Popup::app_menu(entries, anchor_right, self.viewport());
        self.open_popup(popup);
    }

    fn open_popup(&mut self, popup: Popup) {
        tracing::debug!(kind = popup.payload.kind, rect = ?popup.rect, "abrindo pop-up");
        let hidpi = self.hidpi();
        let size = PhysicalSize::new(
            (popup.rect.w * hidpi).round().max(1.0) as u32,
            (popup.rect.h * hidpi).round().max(1.0) as u32,
        );
        self.popup_webview.resize(size);
        match serde_json::to_string(&popup.payload) {
            Ok(json) => self
                .popup_webview
                .evaluate_javascript(format!("arara.show({json})"), |_| {}),
            Err(e) => tracing::error!("pop-up não serializável: {e}"),
        }
        self.popup_webview.show();
        // `<select>` e menus de contexto fecham se a página perder o foco;
        // nesses casos as teclas são repassadas ao pop-up via JS (ver keyboard_input).
        if popup.takes_focus() {
            self.popup_webview.set_focused(true);
            if let Some(w) = self.active_webview() {
                w.set_focused(false);
            }
        }
        self.popup = Some(popup);
        self.window.request_redraw();
    }

    fn dismiss_popup(&mut self) {
        if let Some(popup) = self.popup.take() {
            popup.respond(false, None, None);
            self.popup_webview.hide();
            self.window.request_redraw();
        }
    }

    /// Retângulo do pop-up em pixels físicos (origem no canto superior esquerdo).
    fn popup_rect_px(&self) -> Option<(f32, f32, f32, f32)> {
        let p = self.popup.as_ref()?;
        let s = self.hidpi();
        Some((p.rect.x * s, p.rect.y * s, p.rect.w * s, p.rect.h * s))
    }

    fn point_in_popup(&self, pos: PhysicalPosition<f64>) -> Option<DevicePoint> {
        let (x, y, w, h) = self.popup_rect_px()?;
        let (px, py) = (pos.x as f32, pos.y as f32);
        (px >= x && px < x + w && py >= y && py < y + h).then(|| DevicePoint::new(px - x, py - y))
    }

    fn push_ui_state(&mut self) {
        self.ui_dirty = false;
        let active = self.tabs.active();
        let url = active.and_then(|t| t.url.clone());
        let display_url = match &url {
            Some(u) if is_new_tab_url(u) => String::new(),
            Some(u) => u.to_string(),
            None => String::new(),
        };
        let bookmarked = url
            .as_ref()
            .and_then(|u| self.store.bookmark_for(u).ok().flatten())
            .is_some();
        let shield_on = {
            let shield = self.shield.borrow();
            shield.enabled() && url.as_ref().is_none_or(|u| shield.site_enabled(u))
        };
        let state = UiState {
            tabs: self
                .tabs
                .tabs()
                .iter()
                .map(|t| UiTab {
                    id: t.id.0,
                    title: t.display_title(),
                    active: Some(t.id) == self.tabs.active_id(),
                    loading: t.loading,
                    pinned: t.pinned,
                })
                .collect(),
            display_url,
            secure: url
                .as_ref()
                .is_some_and(|u| matches!(u.scheme(), "https" | "arara")),
            loading: active.is_some_and(|t| t.loading),
            can_back: active.is_some_and(|t| t.can_go_back),
            can_forward: active.is_some_and(|t| t.can_go_forward),
            bookmarked,
            shield_on,
            blocked: active.map(|t| t.blocked_requests).unwrap_or(0),
            private: self.private,
            downloads: 0,
            downloads_active: 0,
            downloads_progress: -1.0,
        };
        let mut state = state;
        {
            let items = self.downloads.list();
            let active: Vec<_> = items
                .iter()
                .filter(|i| i.state == arara_download::State::InProgress)
                .collect();
            state.downloads = items.len();
            state.downloads_active = active.len();
            let (got, total) = active.iter().fold((0u64, Some(0u64)), |(g, t), i| {
                (g + i.received, t.zip(i.total).map(|(a, b)| a + b))
            });
            state.downloads_progress = match total {
                Some(t) if t > 0 => got as f64 / t as f64,
                _ => -1.0,
            };
        }
        match serde_json::to_string(&state) {
            Ok(json) => self
                .ui_webview
                .evaluate_javascript(format!("window.arara && arara.render({json})"), |_| {}),
            Err(e) => tracing::error!("estado da UI não serializável: {e}"),
        }
    }

    fn update_window_title(&self) {
        let title = self.tabs.active().map(|t| t.display_title()).unwrap_or_default();
        let suffix = if self.private {
            crate::i18n::t("window.private")
        } else {
            "Arara"
        };
        if title.is_empty() {
            self.window.set_title(suffix);
        } else {
            self.window.set_title(&format!("{title} — {suffix}"));
        }
    }

    pub fn save_session(&mut self, clean_exit: bool) {
        self.session_dirty = false;
        if self.private || self.profile.ephemeral {
            return;
        }
        let size = self
            .window
            .inner_size()
            .to_logical::<u32>(self.window.scale_factor());
        let session = Session {
            windows: vec![WindowSnapshot::capture(
                &self.tabs,
                Some((size.width, size.height)),
            )],
            clean_exit,
            ..Default::default()
        };
        if let Err(e) = session.save(&self.profile.session_file()) {
            tracing::error!("não foi possível salvar a sessão: {e}");
        }
    }

    // ------------------------------------------------------------------
    // Layout e pintura
    // ------------------------------------------------------------------

    pub fn resized(&mut self, size: PhysicalSize<u32>) {
        let _ = self.window_ctx.make_current();
        self.window_ctx.resize(size);
        self.relayout();
    }

    pub fn scale_changed(&mut self) {
        let hidpi = Scale::new(self.hidpi());
        self.ui_webview.set_hidpi_scale_factor(hidpi);
        for webview in self.webviews.values() {
            webview.set_hidpi_scale_factor(hidpi);
        }
        self.resized(self.window.inner_size());
    }

    fn relayout(&mut self) {
        let size = self.window.inner_size();
        let width = size.width.max(1);
        let ui_h = self.ui_px().min(size.height.max(1)).max(1);
        let content_h = size.height.saturating_sub(self.toolbar_px()).max(1);
        self.ui_webview.resize(PhysicalSize::new(width, ui_h));
        for webview in self.webviews.values() {
            webview.resize(PhysicalSize::new(width, content_h));
        }
        self.window.request_redraw();
    }

    pub fn paint(&mut self) {
        let size = self.window.inner_size();
        let (w, h) = (size.width as i32, size.height as i32);
        let toolbar = self.toolbar_px() as i32;
        let ui_h = (self.ui_px() as i32).min(h);

        if let Some(webview) = self.active_webview() {
            webview.paint();
        }
        self.ui_webview.paint();

        if self.window_ctx.make_current().is_err() {
            return;
        }
        self.window_ctx.prepare_for_rendering();
        let gl = self.window_ctx.glow_gl_api();
        // Coordenadas OpenGL: origem no canto inferior esquerdo.
        if self.active_webview().is_some()
            && let Some(blit) = self.content_ctx.render_to_parent_callback()
        {
            blit(
                &gl,
                Rect::new(Point2D::new(0, 0), Size2D::new(w, (h - toolbar).max(1))),
            );
        }
        // A UI é desenhada por último: a lista de sugestões fica sobre o conteúdo.
        if let Some(blit) = self.ui_ctx.render_to_parent_callback() {
            blit(&gl, Rect::new(Point2D::new(0, h - ui_h), Size2D::new(w, ui_h)));
        }
        if let Some((px, py, pw, ph)) = self.popup_rect_px() {
            self.popup_webview.paint();
            let _ = self.window_ctx.make_current();
            if let Some(blit) = self.popup_ctx.render_to_parent_callback() {
                let (px, pw, ph) = (px.round() as i32, pw.round() as i32, ph.round() as i32);
                let gl_y = h - py.round() as i32 - ph;
                blit(&gl, Rect::new(Point2D::new(px, gl_y), Size2D::new(pw, ph)));
            }
        }
        self.take_scheduled_screenshot(w, h);
        self.window_ctx.present();
    }

    /// Salva a imagem da janela (já composta, antes do `present`) se a
    /// captura agendada venceu. Usado em testes automatizados e no CI.
    fn take_scheduled_screenshot(&mut self, w: i32, h: i32) {
        let due = self
            .screenshot
            .as_ref()
            .is_some_and(|(_, at, _)| std::time::Instant::now() >= *at);
        if !due {
            return;
        }
        let Some((path, _, quit_after)) = self.screenshot.take() else {
            return;
        };
        let rect = servo::DeviceIntRect::from_size(servo::DeviceIntSize::new(w, h));
        match self.window_ctx.read_to_image(rect) {
            Some(image) => match image.save(&path) {
                Ok(()) => tracing::info!("captura salva em {}", path.display()),
                Err(e) => tracing::error!("falha ao salvar captura: {e}"),
            },
            None => tracing::error!("não foi possível ler a imagem da janela"),
        }
        if quit_after {
            self.quit_requested = true;
        }
    }

    /// URLs que o sistema mandou abrir (outro processo `arara URL` ou, no
    /// macOS, o evento Apple): uma aba nova para cada, e a janela vem para frente.
    pub fn open_urls(&mut self, urls: Vec<String>) {
        let mut opened = false;
        for input in urls {
            if let Some(target) = arara_net::classify(&input, &self.engines).map(|r| r.url().clone()) {
                self.open_tab(Some(target), true);
                opened = true;
            }
        }
        if opened {
            self.window.set_minimized(false);
            self.window.focus_window();
            self.mark_changed();
        }
    }

    /// Executa um passo de roteiro de automação.
    pub fn run_step(&mut self, step: crate::automation::Step) {
        use crate::automation::Step;
        let to_px = |x: f64, y: f64, s: f64| PhysicalPosition::new(x * s, y * s);
        let s = self.window.scale_factor();
        match step {
            Step::Wait(_) => {},
            Step::Navigate(input) => {
                // `@/caminho` = arquivo relativo ao diretório atual (roteiros portáteis).
                let input = match input.strip_prefix("@/") {
                    Some(rel) => std::env::current_dir()
                        .ok()
                        .and_then(|d| Url::from_file_path(d.join(rel)).ok())
                        .map(|u| u.to_string())
                        .unwrap_or(input),
                    None => input,
                };
                self.navigate_input(&input)
            },
            Step::Move { x, y } => self.cursor_moved(to_px(x, y, s)),
            Step::Click { x, y } => {
                self.cursor_moved(to_px(x, y, s));
                self.mouse_input(ElementState::Pressed, winit::event::MouseButton::Left);
                self.mouse_input(ElementState::Released, winit::event::MouseButton::Left);
            },
            Step::Command(command) => self.execute(command),
            // Digitação sintética no campo com foco da interface: a mesma
            // sequência de eventos que o usuário produziria (input / keydown).
            Step::Type(text) => {
                let text = serde_json::to_string(&text).unwrap_or_default();
                self.ui_webview.evaluate_javascript(
                    format!(
                        "(e => {{ if (e && 'value' in e) {{ e.value += {text}; \
                         e.dispatchEvent(new Event('input')); }} }})(document.activeElement)"
                    ),
                    |_| {},
                );
            },
            Step::Key { key, shift } => {
                let key = serde_json::to_string(&key).unwrap_or_default();
                self.ui_webview.evaluate_javascript(
                    format!(
                        "document.activeElement && document.activeElement.dispatchEvent(\
                         new KeyboardEvent('keydown', {{ key: {key}, shiftKey: {shift}, bubbles: true, cancelable: true }}))"
                    ),
                    |_| {},
                );
            },
            Step::Screenshot(path) => {
                self.screenshot = Some((path, std::time::Instant::now(), false));
            },
            Step::Quit => self.quit_requested = true,
        }
        self.window.request_redraw();
    }

    /// Pede uma nova pintura se há captura agendada vencida.
    pub fn tick(&mut self) {
        if self
            .screenshot
            .as_ref()
            .is_some_and(|(_, at, _)| std::time::Instant::now() >= *at)
        {
            self.window.request_redraw();
        }
    }

    // ------------------------------------------------------------------
    // Entrada
    // ------------------------------------------------------------------

    /// Ponto do cursor relativo à webview sob ele.
    fn target_at(&self, pos: PhysicalPosition<f64>) -> (bool, DevicePoint) {
        let y = pos.y as f32;
        let in_ui = y < self.ui_px() as f32
            && (y < self.toolbar_px() as f32 || self.ui_css_height > TOOLBAR_CSS_HEIGHT);
        if in_ui {
            (true, DevicePoint::new(pos.x as f32, y))
        } else {
            (
                false,
                DevicePoint::new(pos.x as f32, y - self.toolbar_px() as f32),
            )
        }
    }

    pub fn cursor_moved(&mut self, pos: PhysicalPosition<f64>) {
        self.cursor = pos;
        if let Some(point) = self.point_in_popup(pos) {
            self.popup_webview
                .notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point.into())));
            return;
        }
        let (in_ui, point) = self.target_at(pos);
        if in_ui != self.pointer_in_ui {
            let left = if in_ui {
                self.active_webview().cloned()
            } else {
                Some(self.ui_webview.clone())
            };
            if let Some(w) = left {
                w.notify_input_event(InputEvent::MouseLeftViewport(MouseLeftViewportEvent::default()));
            }
            self.pointer_in_ui = in_ui;
        }
        let event = InputEvent::MouseMove(MouseMoveEvent::new(point.into()));
        if in_ui {
            self.ui_webview.notify_input_event(event);
        } else if let Some(w) = self.active_webview() {
            w.notify_input_event(event);
        }
    }

    pub fn mouse_input(&mut self, state: ElementState, button: winit::event::MouseButton) {
        if self.popup.is_some() {
            if let Some(point) = self.point_in_popup(self.cursor) {
                let action = match state {
                    ElementState::Pressed => MouseButtonAction::Down,
                    ElementState::Released => MouseButtonAction::Up,
                };
                self.popup_webview
                    .notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                        action,
                        MouseButton::Primary,
                        point.into(),
                    )));
                return;
            }
            let modal = self.popup.as_ref().is_some_and(Popup::is_modal);
            if modal {
                // Diálogos do site bloqueiam a página até serem respondidos.
                return;
            }
            if state == ElementState::Pressed {
                self.dismiss_popup();
            }
            return;
        }
        let (in_ui, point) = self.target_at(self.cursor);
        let button = match button {
            winit::event::MouseButton::Left => MouseButton::Primary,
            winit::event::MouseButton::Right => MouseButton::Secondary,
            winit::event::MouseButton::Middle => MouseButton::Auxiliary,
            winit::event::MouseButton::Back => {
                if state == ElementState::Pressed {
                    self.execute(Command::Back);
                }
                return;
            },
            winit::event::MouseButton::Forward => {
                if state == ElementState::Pressed {
                    self.execute(Command::Forward);
                }
                return;
            },
            winit::event::MouseButton::Other(_) => return,
        };
        let action = match state {
            ElementState::Pressed => MouseButtonAction::Down,
            ElementState::Released => MouseButtonAction::Up,
        };
        if state == ElementState::Pressed {
            if in_ui {
                self.ui_focused = true;
                self.ui_webview.set_focused(true);
                if let Some(w) = self.active_webview() {
                    w.set_focused(false);
                }
            } else if self.ui_focused {
                // Clicar no conteúdo tira o foco da omnibox.
                self.ui_webview
                    .evaluate_javascript("document.activeElement && document.activeElement.blur()", |_| {});
                self.focus_content();
            }
        }
        let event = InputEvent::MouseButton(MouseButtonEvent::new(action, button, point.into()));
        if in_ui {
            self.ui_webview.notify_input_event(event);
        } else if let Some(w) = self.active_webview() {
            w.notify_input_event(event);
        }
    }

    pub fn mouse_wheel(&mut self, delta: MouseScrollDelta) {
        let (in_ui, point) = self.target_at(self.cursor);
        let (dx, dy, mode) = match delta {
            MouseScrollDelta::LineDelta(dx, dy) => {
                ((dx * 76.0) as f64, (dy * 76.0) as f64, WheelMode::DeltaLine)
            },
            MouseScrollDelta::PixelDelta(d) => (d.x, d.y, WheelMode::DeltaPixel),
        };
        let event = InputEvent::Wheel(WheelEvent::new(
            WheelDelta {
                x: dx,
                y: dy,
                z: 0.0,
                mode,
            },
            point.into(),
        ));
        if in_ui {
            self.ui_webview.notify_input_event(event);
        } else if let Some(w) = self.active_webview() {
            w.notify_input_event(event);
        }
    }

    pub fn modifiers_changed(&mut self, modifiers: ModifiersState) {
        self.modifiers = modifiers;
    }

    pub fn keyboard_input(&mut self, event: &KeyEvent) {
        if let Some(popup) = &self.popup {
            if popup.takes_focus() {
                let dom_event = InputEvent::Keyboard(keys::to_keyboard_event(event, self.modifiers));
                self.popup_webview.notify_input_event(dom_event);
            } else if event.state == ElementState::Pressed {
                let name = keys::shortcut_key_name(&event.logical_key);
                let key = match name.as_str() {
                    "arrowdown" => "ArrowDown",
                    "arrowup" => "ArrowUp",
                    "enter" => "Enter",
                    "escape" => "Escape",
                    _ => return,
                };
                self.popup_webview
                    .evaluate_javascript(format!("arara.key({key:?})"), |_| {});
            }
            return;
        }
        if event.state == ElementState::Pressed {
            let name = keys::shortcut_key_name(&event.logical_key);
            let shortcut = Shortcut {
                primary: keys::primary_modifier(self.modifiers),
                shift: self.modifiers.shift_key(),
                alt: self.modifiers.alt_key(),
                key: &name,
            };
            if let Some(command) = shortcut.command() {
                // Esc só para o carregamento se a página estiver carregando;
                // caso contrário ele pertence à página (fechar modais etc.).
                let loading = self.tabs.active().is_some_and(|t| t.loading);
                if command != Command::Stop || loading {
                    self.execute(command);
                    return;
                }
            }
            if keys::primary_modifier(self.modifiers) {
                let action = match name.as_str() {
                    "c" => Some(servo::ClipboardAction::Copy),
                    "x" => Some(servo::ClipboardAction::Cut),
                    "v" => Some(servo::ClipboardAction::Paste),
                    _ => None,
                };
                if let Some(action) = action {
                    let target = if self.ui_focused {
                        Some(self.ui_webview.clone())
                    } else {
                        self.active_webview().cloned()
                    };
                    if let Some(w) = target {
                        w.notify_input_event(InputEvent::EditingAction(action));
                    }
                    return;
                }
            }
        }
        let dom_event = InputEvent::Keyboard(keys::to_keyboard_event(event, self.modifiers));
        if self.ui_focused {
            self.ui_webview.notify_input_event(dom_event);
        } else if let Some(w) = self.active_webview() {
            w.notify_input_event(dom_event);
        }
    }
}

fn is_new_tab_url(url: &Url) -> bool {
    url.scheme() == "arara" && url.host_str() == Some("newtab")
}

fn to_cursor_icon(cursor: Cursor) -> CursorIcon {
    match cursor {
        Cursor::Pointer => CursorIcon::Pointer,
        Cursor::Text | Cursor::VerticalText => CursorIcon::Text,
        Cursor::Wait => CursorIcon::Wait,
        Cursor::Progress => CursorIcon::Progress,
        Cursor::Help => CursorIcon::Help,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::Move | Cursor::AllScroll => CursorIcon::Move,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::NotAllowed | Cursor::NoDrop => CursorIcon::NotAllowed,
        Cursor::ColResize | Cursor::EResize | Cursor::WResize | Cursor::EwResize => CursorIcon::EwResize,
        Cursor::RowResize | Cursor::NResize | Cursor::SResize | Cursor::NsResize => CursorIcon::NsResize,
        _ => CursorIcon::Default,
    }
}

/// Comandos do WebDriver (ver `webdriver.rs`).
impl Browser {
    fn webview_by_id(&self, id: WebViewId) -> Option<WebView> {
        self.by_webview
            .get(&id)
            .and_then(|tab| self.webviews.get(tab))
            .cloned()
    }

    /// Janela em pixels independentes de dispositivo (posição e tamanho externos).
    fn window_rect(&self) -> servo::DeviceIndependentIntRect {
        let scale = self.window.scale_factor();
        let pos = self
            .window
            .outer_position()
            .unwrap_or_default()
            .to_logical::<i32>(scale);
        let size = self.window.outer_size().to_logical::<i32>(scale);
        servo::DeviceIndependentIntRect::from_origin_and_size(
            euclid::Point2D::new(pos.x, pos.y),
            euclid::Size2D::new(size.width, size.height),
        )
    }

    fn webdriver_command(&mut self, cmd: servo::WebDriverCommandMsg) {
        use servo::{WebDriverCommandMsg as M, WebDriverLoadStatus};
        match cmd {
            // Resolvidos pelo motor.
            M::ScriptCommand(..) | M::IsBrowsingContextOpen(..) | M::FocusBrowsingContext(..) => {
                self.servo.execute_webdriver_command(cmd);
            },
            M::GetWindowRect(_, tx) => {
                let _ = tx.send(self.window_rect());
            },
            M::MaximizeWebView(_, tx) => {
                self.window.set_maximized(true);
                let _ = tx.send(self.window_rect());
            },
            M::SetWindowRect(_, rect, tx) => {
                self.window.set_maximized(false);
                self.window
                    .set_outer_position(winit::dpi::LogicalPosition::new(rect.min.x, rect.min.y));
                let _ = self
                    .window
                    .request_inner_size(winit::dpi::LogicalSize::new(rect.width(), rect.height()));
                let _ = tx.send(self.window_rect());
            },
            M::GetViewportSize(_, tx) => {
                let size = self
                    .window
                    .inner_size()
                    .to_logical::<f32>(self.window.scale_factor());
                let height = (size.height - self.ui_css_height).max(0.0);
                let _ = tx.send(euclid::Size2D::new(size.width, height));
            },
            M::LoadUrl(id, url, tx) => match self.webview_by_id(id) {
                Some(webview) => {
                    if let Some(wd) = self.webdriver.as_mut() {
                        wd.wait_load(id, tx);
                    }
                    webview.load(url);
                },
                None => {
                    let _ = tx.send(WebDriverLoadStatus::NavigationStop);
                },
            },
            M::Refresh(id, tx) => match self.webview_by_id(id) {
                Some(webview) => {
                    if let Some(wd) = self.webdriver.as_mut() {
                        wd.wait_load(id, tx);
                    }
                    webview.reload();
                },
                None => {
                    let _ = tx.send(WebDriverLoadStatus::NavigationStop);
                },
            },
            M::GoBack(id, tx) | M::GoForward(id, tx) if self.webview_by_id(id).is_none() => {
                let _ = tx.send(WebDriverLoadStatus::NavigationStop);
            },
            M::GoBack(id, tx) => {
                let webview = self.webview_by_id(id).expect("verificado acima");
                if webview.can_go_back() {
                    if let Some(wd) = self.webdriver.as_mut() {
                        wd.wait_load(id, tx);
                    }
                    webview.go_back(1);
                } else {
                    let _ = tx.send(WebDriverLoadStatus::Complete);
                }
            },
            M::GoForward(id, tx) => {
                let webview = self.webview_by_id(id).expect("verificado acima");
                if webview.can_go_forward() {
                    if let Some(wd) = self.webdriver.as_mut() {
                        wd.wait_load(id, tx);
                    }
                    webview.go_forward(1);
                } else {
                    let _ = tx.send(WebDriverLoadStatus::Complete);
                }
            },
            M::InputEvent(id, event, done) => match self.webview_by_id(id) {
                Some(webview) => {
                    let event_id = webview.notify_input_event(event);
                    if let (Some(done), Some(wd)) = (done, self.webdriver.as_mut()) {
                        wd.wait_input(event_id, done);
                    }
                },
                None => {
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                },
            },
            M::TakeScreenshot(id, rect, tx) => match self.webview_by_id(id) {
                Some(webview) => {
                    let rect = rect.map(|r| servo::WebViewRect::Page(r.to_box2d()));
                    webview.take_screenshot(rect, move |result| {
                        let _ = tx.send(result);
                    });
                    self.window.request_redraw();
                },
                None => {
                    let _ = tx.send(Err(servo::ScreenshotCaptureError::WebViewDoesNotExist));
                },
            },
            M::NewWindow(_hint, tx, load) => {
                let tab = self.open_tab(Url::parse("about:blank").ok(), false);
                if let Some(webview) = self.webviews.get(&tab).cloned() {
                    let _ = tx.send(webview.id());
                    if let (Some(load), Some(wd)) = (load, self.webdriver.as_mut()) {
                        wd.wait_load(webview.id(), load);
                    }
                }
            },
            M::CloseWebView(id, tx) => {
                if let Some(tab) = self.by_webview.get(&id).copied() {
                    self.close_tab(tab);
                }
                if let Some(wd) = self.webdriver.as_mut() {
                    wd.webview_closed(id);
                }
                let _ = tx.send(());
            },
            M::SelectWebViewForInteraction(id) => {
                if let Some(tab) = self.by_webview.get(&id).copied() {
                    self.activate(tab);
                }
            },
            M::GetWebViewSelectedForInteraction(tx) => {
                let _ = tx.send(self.active_webview().map(WebView::id));
            },
            M::GetAllWebViews(tx) => {
                let _ = tx.send(self.webviews.values().map(WebView::id).collect());
            },
            M::IsWebViewOpen(id, tx) => {
                let _ = tx.send(self.by_webview.contains_key(&id));
            },
            // Diálogos ainda não expostos ao WebDriver.
            M::CurrentUserPrompt(_, tx) => {
                let _ = tx.send(None);
            },
            M::HandleUserPrompt(_, _, tx) | M::GetAlertText(_, tx) => {
                let _ = tx.send(Err(()));
            },
            M::SendAlertText(..) => {},
            M::Shutdown => self.quit_requested = true,
            M::ResetAllCookies(tx) => {
                self.servo
                    .site_data_manager()
                    .clear_cookies(Some(Box::new(move || {
                        let _ = tx.send(());
                    })));
            },
        }
    }
}

/// Inspetor embutido (ver `inspector.rs`).
impl Browser {
    /// Lê a árvore do DOM da aba inspecionada e guarda no inspetor.
    fn inspect_snapshot(&mut self) {
        let Some(target) = self.inspector.target() else {
            return;
        };
        let Some(webview) = self.webview_by_id(target) else {
            return;
        };
        let inspector = self.inspector.clone();
        webview.evaluate_javascript(crate::inspector::DOM_SNAPSHOT_JS, move |result| {
            let json = match result {
                Ok(servo::JSValue::String(json)) => json,
                Ok(_) => "null".to_owned(),
                Err(e) => {
                    tracing::debug!("inspetor: não foi possível ler o DOM: {e:?}");
                    "null".to_owned()
                },
            };
            inspector.set_dom(json);
        });
    }

    /// Lê o estilo computado do elemento `node` da aba inspecionada.
    fn inspect_style(&mut self, node: u32) {
        let Some(webview) = self.inspector.target().and_then(|t| self.webview_by_id(t)) else {
            return;
        };
        let inspector = self.inspector.clone();
        webview.evaluate_javascript(crate::inspector::style_js(node), move |result| {
            let json = match result {
                Ok(servo::JSValue::String(json)) => json,
                _ => "null".to_owned(),
            };
            inspector.set_style(json);
        });
    }
}
