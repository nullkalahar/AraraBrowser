//! WebDriver (W3C) para automação: Selenium, WebdriverIO, Playwright via
//! WebDriver clássico.
//!
//! - Desligado por padrão; liga só com `--webdriver [PORTA]` (4444).
//! - O servidor é o do Servo (`servo-webdriver-server`), com patch para
//!   escutar só em 127.0.0.1 (`patches/README.md`).
//! - O servidor manda comandos por um canal; os de script e foco vão direto
//!   ao motor, os de janela, abas, navegação, entrada e captura são
//!   resolvidos pelo `Browser` (`Browser::webdriver_command`).
//! - Diálogos (`alert`/`confirm`/`prompt`) ainda não são expostos: o
//!   WebDriver vê "nenhum diálogo aberto".

use std::collections::HashMap;

use servo::crossbeam_channel::{Receiver, Sender, unbounded};
use servo::{
    EventLoopWaker, GenericSender, InputEventId, Preferences, WebDriverCommandMsg, WebDriverLoadStatus,
    WebViewId,
};

pub const DEFAULT_PORT: u16 = 4444;

pub struct WebDriverState {
    pub rx: Receiver<WebDriverCommandMsg>,
    /// Quem espera o fim de uma navegação, por webview.
    load_waiters: HashMap<WebViewId, GenericSender<WebDriverLoadStatus>>,
    /// Quem espera um evento de entrada ser tratado.
    input_waiters: HashMap<InputEventId, Sender<()>>,
}

pub fn start(port: u16, waker: Box<dyn EventLoopWaker>, prefs: Preferences) -> WebDriverState {
    let (tx, rx) = unbounded();
    servo::webdriver_server::start_server(port, tx, waker, prefs);
    tracing::warn!(
        "WebDriver ligado em 127.0.0.1:{port}: o navegador pode ser controlado por programas desta máquina"
    );
    WebDriverState {
        rx,
        load_waiters: HashMap::new(),
        input_waiters: HashMap::new(),
    }
}

impl WebDriverState {
    pub fn wait_load(&mut self, webview: WebViewId, sender: GenericSender<WebDriverLoadStatus>) {
        // Uma navegação nova substitui a espera anterior, que termina como interrompida.
        if let Some(old) = self.load_waiters.insert(webview, sender) {
            let _ = old.send(WebDriverLoadStatus::NavigationStop);
        }
    }

    pub fn load_complete(&mut self, webview: WebViewId) {
        if let Some(sender) = self.load_waiters.remove(&webview) {
            let _ = sender.send(WebDriverLoadStatus::Complete);
        }
    }

    pub fn webview_closed(&mut self, webview: WebViewId) {
        if let Some(sender) = self.load_waiters.remove(&webview) {
            let _ = sender.send(WebDriverLoadStatus::NavigationStop);
        }
    }

    pub fn wait_input(&mut self, id: InputEventId, sender: Sender<()>) {
        self.input_waiters.insert(id, sender);
    }

    pub fn input_handled(&mut self, id: InputEventId) {
        if let Some(sender) = self.input_waiters.remove(&id) {
            let _ = sender.send(());
        }
    }
}
