//! Textos da interface e das páginas `arara://` em pt-BR e inglês.
//!
//! O idioma vem de `Settings::language` ou, se vazio, do idioma do sistema
//! (`sys-locale`): português → pt-BR, qualquer outro → inglês. Ele vale para
//! o processo todo ([`set`]/[`current`]); as páginas internas mudam na hora
//! e a barra de ferramentas ao reiniciar.
//!
//! Textos com `{0}`, `{1}`… recebem valores por [`tf`]. Alguns textos têm
//! HTML (links): são nossos, nunca vêm da web, e os valores passados a `tf`
//! devem chegar já escapados quando forem para HTML.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    Pt,
    En,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

impl Lang {
    /// Idioma de uma etiqueta BCP 47 ou de locale POSIX (`pt-BR`, `pt_PT.UTF-8`, `en-US`).
    pub fn from_tag(tag: &str) -> Option<Lang> {
        let primary = tag
            .split(['-', '_', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match primary.as_str() {
            "pt" => Some(Lang::Pt),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    /// Escolhido nas configurações; senão o primeiro idioma conhecido do
    /// sistema; senão inglês.
    pub fn detect(setting: Option<&str>) -> Lang {
        setting
            .and_then(Lang::from_tag)
            .or_else(|| sys_locale::get_locales().find_map(|l| Lang::from_tag(&l)))
            .unwrap_or(Lang::En)
    }

    /// Valor de `lang` no HTML.
    pub fn html(self) -> &'static str {
        match self {
            Lang::Pt => "pt-BR",
            Lang::En => "en",
        }
    }

    #[cfg(test)]
    pub fn t(self, key: &str) -> &'static str {
        lookup(self, key)
    }
}

#[cfg(test)]
thread_local! {
    /// Nos testes, cada thread tem o seu idioma (os testes rodam em paralelo).
    static TEST_LANG: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

pub fn set(lang: Lang) {
    #[cfg(test)]
    TEST_LANG.with(|l| l.set(Some(lang)));
    #[cfg(not(test))]
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    #[cfg(test)]
    if let Some(lang) = TEST_LANG.with(|l| l.get()) {
        return lang;
    }
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        _ => Lang::Pt,
    }
}

/// Texto no idioma atual.
pub fn t(key: &str) -> &'static str {
    lookup(current(), key)
}

/// Texto no idioma atual com `{0}`, `{1}`… trocados por `args`.
pub fn tf(key: &str, args: &[&str]) -> String {
    let mut out = t(key).to_owned();
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), a);
    }
    out
}

fn lookup(lang: Lang, key: &str) -> &'static str {
    match CATALOG.iter().find(|(k, _, _)| *k == key) {
        Some((_, pt, en)) => match lang {
            Lang::Pt => pt,
            Lang::En => en,
        },
        None => {
            debug_assert!(false, "texto sem tradução: {key}");
            "?"
        },
    }
}

/// (chave, pt-BR, inglês)
const CATALOG: &[(&str, &str, &str)] = &[
    // ---- Barra de ferramentas e pop-ups
    ("meta.lang", "pt-BR", "en"),
    ("toolbar.new_tab", "Nova aba (⌘T)", "New tab (⌘T)"),
    ("toolbar.back", "Voltar", "Back"),
    ("toolbar.forward", "Avançar", "Forward"),
    ("toolbar.reload", "Recarregar (⌘R)", "Reload (⌘R)"),
    ("toolbar.stop", "Parar", "Stop"),
    (
        "toolbar.url",
        "Pesquise ou digite um endereço",
        "Search or type an address",
    ),
    ("toolbar.star", "Favoritar (⌘D)", "Bookmark (⌘D)"),
    (
        "toolbar.shield",
        "Proteção contra rastreadores",
        "Tracker protection",
    ),
    ("toolbar.downloads", "Downloads (⌘⇧J)", "Downloads (⌘⇧J)"),
    ("toolbar.menu", "Menu", "Menu"),
    ("toolbar.find", "Localizar na página", "Find in page"),
    (
        "toolbar.find_prev",
        "Anterior (Shift+Enter)",
        "Previous (Shift+Enter)",
    ),
    ("toolbar.find_next", "Próxima (Enter)", "Next (Enter)"),
    ("toolbar.find_close", "Fechar (Esc)", "Close (Esc)"),
    ("toolbar.find_of", " de ", " of "),
    ("toolbar.close_tab", "Fechar aba (⌘W)", "Close tab (⌘W)"),
    ("toolbar.secure", "Conexão segura", "Secure connection"),
    ("toolbar.insecure", "Conexão não segura", "Not secure"),
    (
        "toolbar.downloads_active",
        "{0} download(s) em andamento",
        "{0} download(s) in progress",
    ),
    (
        "toolbar.shield_on",
        "Proteção ativa: {0} rastreador(es) bloqueado(s). Clique para desativar neste site.",
        "Protection on: {0} tracker(s) blocked. Click to turn it off for this site.",
    ),
    (
        "toolbar.shield_off",
        "Proteção desativada neste site. Clique para ativar.",
        "Protection is off for this site. Click to turn it on.",
    ),
    ("popup.says", "{0} diz:", "{0} says:"),
    ("popup.page_says", "Esta página diz:", "This page says:"),
    ("popup.cancel", "Cancelar", "Cancel"),
    ("popup.ok", "OK", "OK"),
    ("window.private", "Arara (privativo)", "Arara (private)"),
    // ---- Menu principal
    ("menu.new_tab", "Nova aba", "New tab"),
    ("menu.new_window", "Nova janela", "New window"),
    ("menu.new_private", "Nova janela privativa", "New private window"),
    ("menu.history", "Histórico", "History"),
    ("menu.bookmarks", "Favoritos", "Bookmarks"),
    ("menu.downloads", "Downloads", "Downloads"),
    ("menu.reopen", "Reabrir aba fechada", "Reopen closed tab"),
    ("menu.zoom_in", "Aumentar zoom", "Zoom in"),
    ("menu.zoom_out", "Diminuir zoom", "Zoom out"),
    ("menu.zoom_reset", "Tamanho original", "Actual size"),
    ("menu.report", "Site não funciona…", "Site not working…"),
    ("menu.settings", "Configurações", "Settings"),
    ("menu.about", "Sobre o Arara", "About Arara"),
    ("menu.quit", "Sair", "Quit"),
    // ---- Menu de contexto
    ("ctx.back", "Voltar", "Back"),
    ("ctx.forward", "Avançar", "Forward"),
    ("ctx.reload", "Recarregar", "Reload"),
    ("ctx.copy_link", "Copiar endereço do link", "Copy link address"),
    ("ctx.open_link", "Abrir link em nova aba", "Open link in new tab"),
    (
        "ctx.copy_image_link",
        "Copiar endereço da imagem",
        "Copy image address",
    ),
    (
        "ctx.open_image",
        "Abrir imagem em nova aba",
        "Open image in new tab",
    ),
    ("ctx.cut", "Recortar", "Cut"),
    ("ctx.copy", "Copiar", "Copy"),
    ("ctx.paste", "Colar", "Paste"),
    ("ctx.select_all", "Selecionar tudo", "Select all"),
    // ---- Comuns
    ("common.continue", "Continuar", "Continue"),
    ("common.reading_page", "Lendo a página…", "Reading the page…"),
    ("common.reading_style", "Lendo o estilo…", "Reading the style…"),
    // ---- Nova aba
    ("newtab.title", "Nova aba", "New tab"),
    (
        "newtab.blocked",
        "{0} rastreadores e anúncios bloqueados nesta sessão",
        "{0} trackers and ads blocked this session",
    ),
    // ---- Configurações
    ("settings.title", "Configurações", "Settings"),
    ("settings.saved", "Configurações salvas.", "Settings saved."),
    (
        "settings.cleared",
        "Dados de navegação apagados.",
        "Browsing data cleared.",
    ),
    ("settings.search", "Busca", "Search"),
    ("settings.engine", "Buscador padrão", "Default search engine"),
    (
        "settings.privacy",
        "Privacidade e segurança",
        "Privacy and security",
    ),
    (
        "settings.shield",
        "Bloquear rastreadores e anúncios",
        "Block trackers and ads",
    ),
    (
        "settings.strip",
        "Remover parâmetros de rastreamento dos links (utm_*, fbclid…)",
        "Remove tracking parameters from links (utm_*, fbclid…)",
    ),
    (
        "settings.https_only",
        "Usar sempre HTTPS (modo só-HTTPS)",
        "Always use HTTPS (HTTPS-only mode)",
    ),
    (
        "settings.crash_upload",
        "Enviar relatórios de travamento para ajudar a corrigir o Arara",
        "Send crash reports to help fix Arara",
    ),
    (
        "settings.crash_hint",
        "Vai o motivo do travamento, a versão, o sistema e o endereço da página sem parâmetros. Caminhos da sua pasta pessoal são removidos. Veja os relatórios em <a href=\"arara://crashes/\">arara://crashes</a>.",
        "Includes the crash reason, version, system and the page address without parameters. Paths in your home folder are removed. See the reports at <a href=\"arara://crashes/\">arara://crashes</a>.",
    ),
    (
        "settings.privacy_link",
        "Veja tudo o que sai do seu computador em <a href=\"arara://about/privacidade\">Privacidade</a>.",
        "See everything that leaves your computer in <a href=\"arara://about/privacidade\">Privacy</a>.",
    ),
    (
        "settings.shield_hint",
        "Bloqueio por domínio, com as mesmas categorias do app AraraShield.",
        "Domain blocking, with the same categories as the AraraShield app.",
    ),
    (
        "settings.shield_ads",
        "Publicidade e pop-ups",
        "Advertising and pop-ups",
    ),
    (
        "settings.shield_tracking",
        "Rastreadores e telemetria",
        "Trackers and telemetry",
    ),
    (
        "settings.shield_gambling",
        "Apostas e cassinos",
        "Gambling and casinos",
    ),
    (
        "settings.shield_family",
        "Proteção familiar (conteúdo adulto e SafeSearch)",
        "Family protection (adult content and SafeSearch)",
    ),
    (
        "settings.shield_allow",
        "Sempre permitir (um domínio por linha)",
        "Always allow (one domain per line)",
    ),
    (
        "settings.shield_deny",
        "Sempre bloquear (um domínio por linha)",
        "Always block (one domain per line)",
    ),
    ("settings.startup", "Ao iniciar", "On startup"),
    (
        "settings.restore",
        "Reabrir as abas da sessão anterior",
        "Reopen tabs from the previous session",
    ),
    ("settings.updates", "Atualizações", "Updates"),
    (
        "settings.auto_update",
        "Instalar atualizações automaticamente ao fechar o Arara",
        "Install updates automatically when closing Arara",
    ),
    (
        "settings.updates_hint",
        "Só pacotes com assinatura e SHA-256 verificados. Veja <a href=\"arara://about/\">arara://about</a>.",
        "Only packages with a verified signature and SHA-256. See <a href=\"arara://about/\">arara://about</a>.",
    ),
    ("settings.language", "Idioma", "Language"),
    (
        "settings.language_auto",
        "Automático (idioma do sistema)",
        "Automatic (system language)",
    ),
    (
        "settings.language_hint",
        "As páginas mudam na hora; a barra de ferramentas, ao reiniciar.",
        "Pages change right away; the toolbar after a restart.",
    ),
    ("settings.default_browser", "Navegador padrão", "Default browser"),
    (
        "settings.import",
        "Importar favoritos e histórico",
        "Import bookmarks and history",
    ),
    (
        "settings.import_hint",
        "Do Chrome, Firefox, Edge, Brave ou de um arquivo exportado (Safari incluído).",
        "From Chrome, Firefox, Edge, Brave or an exported file (Safari included).",
    ),
    ("settings.developer", "Desenvolvedor", "Developer"),
    (
        "settings.devtools",
        "Ativar ferramentas de desenvolvedor (vale ao reiniciar)",
        "Enable developer tools (after a restart)",
    ),
    (
        "settings.devtools_hint",
        "Escuta só em 127.0.0.1 e aceita conexão apenas depois de F12. Veja <a href=\"arara://devtools/\">arara://devtools</a>.",
        "Listens on 127.0.0.1 only and accepts connections only after F12. See <a href=\"arara://devtools/\">arara://devtools</a>.",
    ),
    ("settings.save", "Salvar", "Save"),
    (
        "settings.clear_title",
        "Limpar dados de navegação",
        "Clear browsing data",
    ),
    ("settings.range", "Período", "Time range"),
    ("settings.range_hour", "Última hora", "Last hour"),
    ("settings.range_day", "Últimas 24 horas", "Last 24 hours"),
    ("settings.range_week", "Últimos 7 dias", "Last 7 days"),
    ("settings.range_all", "Todo o período", "All time"),
    (
        "settings.clear_hint",
        "Apaga o histórico do período. \"Todo o período\" também apaga cookies e dados de sites.",
        "Clears history for the period. \"All time\" also clears cookies and site data.",
    ),
    ("settings.clear_button", "Limpar dados", "Clear data"),
    // ---- Navegador padrão
    (
        "default.is",
        "O Arara é o seu navegador padrão.",
        "Arara is your default browser.",
    ),
    (
        "default.isnt",
        "O Arara não é o navegador padrão.",
        "Arara is not your default browser.",
    ),
    (
        "default.unknown",
        "Não foi possível verificar o navegador padrão.",
        "Couldn't check the default browser.",
    ),
    (
        "default.button",
        "Usar o Arara como navegador padrão",
        "Make Arara the default browser",
    ),
    (
        "default.label",
        "Usar o Arara para abrir links de outros aplicativos",
        "Use Arara to open links from other apps",
    ),
    (
        "default.hint_macos",
        "O macOS vai pedir confirmação.",
        "macOS will ask you to confirm.",
    ),
    (
        "default.hint_windows",
        "O Windows abre a tela de Apps padrão: escolha o Arara em Navegador da Web.",
        "Windows opens Default apps: pick Arara under Web browser.",
    ),
    ("default.hint_linux", "Usa o xdg-settings.", "Uses xdg-settings."),
    (
        "default.done",
        "Pronto: o Arara é o navegador padrão.",
        "Done: Arara is the default browser.",
    ),
    (
        "default.done_macos",
        "Confirme no aviso do macOS para concluir.",
        "Confirm in the macOS prompt to finish.",
    ),
    (
        "default.settings_opened",
        "Abrimos as configurações do Windows: escolha o Arara como navegador da Web.",
        "We opened Windows Settings: choose Arara as the web browser.",
    ),
    (
        "default.not_installed",
        "Instale o Arara (o Arara.app na pasta Aplicativos, ou o pacote do sistema) para torná-lo o navegador padrão.",
        "Install Arara (Arara.app in Applications, or the system package) to make it the default browser.",
    ),
    (
        "default.sandboxed",
        "No Flatpak, escolha o Arara nas configurações do sistema (Aplicativos padrão).",
        "In Flatpak, pick Arara in the system settings (Default applications).",
    ),
    (
        "default.failed",
        "Não foi possível tornar o Arara o navegador padrão: {0}",
        "Couldn't make Arara the default browser: {0}",
    ),
    // ---- Primeira execução
    ("welcome.title", "Boas-vindas ao Arara", "Welcome to Arara"),
    (
        "welcome.intro",
        "Quatro escolhas rápidas. Dá para mudar tudo depois em Configurações.",
        "Four quick choices. You can change all of them later in Settings.",
    ),
    ("welcome.engine", "Buscador", "Search engine"),
    (
        "welcome.engine_hint",
        "Usado na barra de endereço. O Arara não pede sugestões ao buscador enquanto você digita: a busca só sai do computador quando você aperta Enter.",
        "Used in the address bar. Arara doesn't ask the search engine for suggestions as you type: the search only leaves your computer when you press Enter.",
    ),
    ("welcome.crash", "Relatórios de travamento", "Crash reports"),
    (
        "welcome.crash_hint",
        "Desligado, a menos que você marque. Vão o motivo do travamento, a versão, o sistema e o endereço da página sem parâmetros.",
        "Off unless you check it. Includes the crash reason, version, system and the page address without parameters.",
    ),
    ("welcome.import", "Importar favoritos", "Import bookmarks"),
    (
        "welcome.import_none",
        "Nenhum outro navegador encontrado neste computador.",
        "No other browser found on this computer.",
    ),
    ("welcome.default", "Navegador padrão", "Default browser"),
    (
        "welcome.privacy",
        "O que o Arara envia, e quando: <a href=\"arara://about/privacidade\">Privacidade</a>.",
        "What Arara sends, and when: <a href=\"arara://about/privacidade\">Privacy</a>.",
    ),
    ("welcome.start", "Começar a navegar", "Start browsing"),
    ("welcome.skip", "Pular", "Skip"),
    ("welcome.done", "Tudo pronto", "All set"),
    ("welcome.go", "Ir para a nova aba", "Go to a new tab"),
    // ---- Importação
    (
        "import.title",
        "Importar favoritos e histórico",
        "Import bookmarks and history",
    ),
    (
        "import.from",
        "{0} — favoritos e histórico",
        "{0} — bookmarks and history",
    ),
    ("import.from_bookmarks", "{0} — favoritos", "{0} — bookmarks"),
    (
        "import.file",
        "Ou um arquivo exportado (HTML de favoritos, o Bookmarks do Chrome ou o places.sqlite do Firefox):",
        "Or an exported file (bookmarks HTML, Chrome's Bookmarks or Firefox's places.sqlite):",
    ),
    (
        "import.file_placeholder",
        "Caminho completo do arquivo",
        "Full path to the file",
    ),
    (
        "import.safari",
        "Safari: Arquivo › Exportar › Favoritos, e informe aqui o arquivo salvo.",
        "Safari: File › Export › Bookmarks, then enter the saved file here.",
    ),
    ("import.button", "Importar", "Import"),
    ("import.folder", "Importados do {0}", "Imported from {0}"),
    (
        "import.done",
        "{0}: {1} favorito(s) em {2} pasta(s) e {3} página(s) do histórico. {4} favorito(s) repetido(s) ignorado(s).",
        "{0}: {1} bookmark(s) in {2} folder(s) and {3} history page(s). {4} duplicate bookmark(s) skipped.",
    ),
    (
        "import.failed",
        "Não foi possível importar de {0}: {1}",
        "Couldn't import from {0}: {1}",
    ),
    (
        "import.bad_file",
        "Arquivo não reconhecido: {0}",
        "File not recognized: {0}",
    ),
    (
        "import.nothing",
        "Nada foi escolhido para importar.",
        "Nothing was selected to import.",
    ),
    ("import.see_bookmarks", "Ver favoritos", "See bookmarks"),
    // ---- Downloads
    ("downloads.title", "Downloads", "Downloads"),
    ("downloads.of", "{0} de {1}", "{0} of {1}"),
    ("downloads.downloading", "Baixando · {0}", "Downloading · {0}"),
    ("downloads.cancel", "Cancelar", "Cancel"),
    ("downloads.reveal", "Mostrar na pasta", "Show in folder"),
    ("downloads.failed", "Falhou: {0}", "Failed: {0}"),
    ("downloads.cancelled", "Cancelado", "Cancelled"),
    (
        "downloads.generated",
        "gerado pela página",
        "generated by the page",
    ),
    (
        "downloads.empty",
        "Nenhum download nesta sessão.",
        "No downloads this session.",
    ),
    ("downloads.saved_in", "Salvos em {0}.", "Saved in {0}."),
    ("downloads.open_folder", "Abrir pasta", "Open folder"),
    ("downloads.clear", "Limpar lista", "Clear list"),
    // ---- Ferramentas de desenvolvedor
    (
        "devtools.title",
        "Ferramentas de desenvolvedor",
        "Developer tools",
    ),
    (
        "devtools.off",
        "<p>As ferramentas de desenvolvedor estão desligadas.</p>\n<p class=\"hint\">Ative em <a href=\"arara://settings/\">Configurações › Desenvolvedor</a> e reinicie o Arara, ou inicie com <code>--devtools</code>.</p>",
        "<p>Developer tools are off.</p>\n<p class=\"hint\">Turn them on in <a href=\"arara://settings/\">Settings › Developer</a> and restart Arara, or start it with <code>--devtools</code>.</p>",
    ),
    (
        "devtools.starting",
        "O servidor está iniciando…",
        "The server is starting…",
    ),
    (
        "devtools.active",
        "Servidor ativo em {0}.",
        "Server running at {0}.",
    ),
    (
        "devtools.step1",
        "1. Abra o Firefox e vá em <code>about:debugging</code>.",
        "1. Open Firefox and go to <code>about:debugging</code>.",
    ),
    (
        "devtools.step2",
        "2. Em <b>Configurar</b>, adicione <code>localhost:{0}</code> e clique em <b>Conectar</b>.",
        "2. Under <b>Setup</b>, add <code>localhost:{0}</code> and click <b>Connect</b>.",
    ),
    (
        "devtools.step3",
        "3. Escolha a aba que quer inspecionar.",
        "3. Pick the tab you want to inspect.",
    ),
    (
        "devtools.armed",
        "Conexões liberadas por 2 minutos a partir de agora.",
        "Connections allowed for 2 minutes from now.",
    ),
    (
        "devtools.disarmed",
        "Conexões bloqueadas: pressione F12 (ou Cmd/Ctrl+Alt+I) para liberá-las por 2 minutos.",
        "Connections blocked: press F12 (or Cmd/Ctrl+Alt+I) to allow them for 2 minutes.",
    ),
    // ---- Inspetor
    ("inspect.title", "Inspetor", "Inspector"),
    (
        "inspect.no_target",
        "Abra uma página e pressione F12 (ou Cmd/Ctrl+Alt+I) para inspecioná-la.",
        "Open a page and press F12 (or Cmd/Ctrl+Alt+I) to inspect it.",
    ),
    ("inspect.no_messages", "Nenhuma mensagem.", "No messages."),
    ("inspect.computed", "Estilos computados", "Computed styles"),
    ("inspect.blocked", "bloqueada", "blocked"),
    ("inspect.refresh", "Atualizar", "Refresh"),
    (
        "inspect.remote",
        "Depuração remota (Firefox)",
        "Remote debugging (Firefox)",
    ),
    ("inspect.elements", "Elementos", "Elements"),
    (
        "inspect.elements_hint",
        "Clique na tag de um elemento para ver o estilo computado.",
        "Click an element's tag to see its computed style.",
    ),
    (
        "inspect.network",
        "Rede ({0}, {1} bloqueadas)",
        "Network ({0}, {1} blocked)",
    ),
    ("inspect.type", "Tipo", "Type"),
    ("inspect.state", "Estado", "Status"),
    ("inspect.address", "Endereço", "Address"),
    ("inspect.margin", "Margem", "Margin"),
    ("inspect.border", "Borda", "Border"),
    ("inspect.padding", "Preenchimento", "Padding"),
    ("inspect.box", "Caixa", "Box"),
    ("inspect.property", "Propriedade", "Property"),
    ("inspect.value", "Valor", "Value"),
    (
        "inspect.unreadable",
        "Não foi possível ler a página.",
        "Couldn't read the page.",
    ),
    (
        "inspect.gone",
        "O elemento não existe mais; atualize a árvore.",
        "The element no longer exists; refresh the tree.",
    ),
    // ---- Travamentos
    ("crashes.title", "Relatórios de travamento", "Crash reports"),
    ("crashes.on_exit", "Ao fechar", "On exit"),
    ("crashes.browser", "Navegador", "Browser"),
    ("crashes.content", "Página", "Page"),
    ("crashes.page", "Página", "Page"),
    ("crashes.version", "Versão", "Version"),
    (
        "crashes.none",
        "Nenhum travamento registrado.",
        "No crashes recorded.",
    ),
    ("crashes.delete", "Apagar relatórios", "Delete reports"),
    (
        "crashes.no_consent",
        "Ficam só neste computador. Para enviá-los e ajudar a corrigir o Arara, ative em <a href=\"arara://settings/\">Configurações › Privacidade</a>.",
        "They stay on this computer. To send them and help fix Arara, turn it on in <a href=\"arara://settings/\">Settings › Privacy</a>.",
    ),
    (
        "crashes.no_server",
        "Envio autorizado, mas o servidor de relatórios ainda não está disponível: ficam neste computador.",
        "Sending is allowed, but the report server isn't available yet: they stay on this computer.",
    ),
    ("crashes.sending", "Enviando…", "Sending…"),
    (
        "crashes.sent",
        "Envio autorizado. {0} relatório(s) enviado(s).",
        "Sending allowed. {0} report(s) sent.",
    ),
    (
        "crashes.failed",
        "Envio autorizado, mas falhou ({0}); tentaremos de novo na próxima abertura.",
        "Sending allowed, but it failed ({0}); we'll try again next time Arara opens.",
    ),
    // ---- Página de bloqueio
    ("blocked.tab", "Site bloqueado", "Site blocked"),
    (
        "blocked.title",
        "Site bloqueado pelo AraraShield",
        "Site blocked by AraraShield",
    ),
    ("blocked.category", "Categoria", "Category"),
    ("blocked.rule", "Regra", "Rule"),
    (
        "blocked.hint",
        "Você pode mudar as categorias e as listas em <a href=\"arara://settings/\">Configurações</a>.",
        "You can change the categories and lists in <a href=\"arara://settings/\">Settings</a>.",
    ),
    ("blocked.home", "Ir para a página inicial", "Go to the start page"),
    ("blocked.allow", "Permitir este site", "Allow this site"),
    ("blocked.generic", "Bloqueado", "Blocked"),
    (
        "blocked.cat.advertising",
        "Publicidade e pop-ups",
        "Advertising and pop-ups",
    ),
    (
        "blocked.cat.tracking",
        "Rastreador e telemetria",
        "Tracker and telemetry",
    ),
    (
        "blocked.cat.gambling",
        "Apostas e cassinos",
        "Gambling and casinos",
    ),
    ("blocked.cat.adult", "Conteúdo adulto", "Adult content"),
    (
        "blocked.cat.user-blocked",
        "Lista de bloqueio do usuário",
        "Your block list",
    ),
    // ---- Favoritos e histórico
    ("bookmarks.title", "Favoritos", "Bookmarks"),
    (
        "bookmarks.empty",
        "Nenhum favorito ainda. Use a estrela na barra de endereço (⌘D).",
        "No bookmarks yet. Use the star in the address bar (⌘D).",
    ),
    (
        "bookmarks.import",
        "Importar de outro navegador",
        "Import from another browser",
    ),
    ("history.title", "Histórico", "History"),
    ("history.search", "Pesquisar no histórico", "Search history"),
    (
        "history.empty",
        "Nenhuma página no histórico.",
        "No pages in history.",
    ),
    // ---- Sobre
    ("about.title", "Sobre o Arara", "About Arara"),
    ("about.version", "Versão", "Version"),
    ("about.engine", "Motor", "Engine"),
    ("about.platform", "Plataforma", "Platform"),
    ("about.license", "Licença", "License"),
    (
        "about.licenses_link",
        "Licenças de código aberto",
        "Open source licenses",
    ),
    ("about.updates", "Atualizações", "Updates"),
    ("about.privacy", "Privacidade", "Privacy"),
    (
        "about.privacy_link",
        "O que o Arara envia, e quando",
        "What Arara sends, and when",
    ),
    ("about.diagnostics", "Diagnóstico", "Diagnostics"),
    ("about.crashes_link", "Relatórios de travamento", "Crash reports"),
    (
        "about.report_link",
        "Relatar um site que não funciona",
        "Report a site that doesn't work",
    ),
    (
        "about.update_disabled",
        "Verificação desligada (sem servidor de lançamentos configurado)",
        "Checking is off (no release server configured)",
    ),
    ("about.update_checking", "Verificando…", "Checking…"),
    (
        "about.update_current",
        "O Arara está atualizado",
        "Arara is up to date",
    ),
    (
        "about.update_failed",
        "Falha na verificação: {0}",
        "Check failed: {0}",
    ),
    (
        "about.update_on_exit",
        "Versão {0} pronta (assinatura e SHA-256 verificados). Ela será instalada quando você fechar o Arara.",
        "Version {0} is ready (signature and SHA-256 verified). It will be installed when you close Arara.",
    ),
    (
        "about.update_ready",
        "Versão {0} pronta (assinatura e SHA-256 verificados).",
        "Version {0} is ready (signature and SHA-256 verified).",
    ),
    ("about.install", "Instalar", "Install"),
    // ---- Licenças e privacidade
    (
        "licenses.title",
        "Licenças de código aberto",
        "Open source licenses",
    ),
    (
        "licenses.intro",
        "O Arara é software livre, sob a Mozilla Public License 2.0. Ele é feito com os componentes abaixo, cada um sob a sua licença.",
        "Arara is free software under the Mozilla Public License 2.0. It is built from the components below, each under its own license.",
    ),
    (
        "licenses.missing",
        "Este build não traz a lista de componentes de terceiros: ela é gerada no build de lançamento (tools/third-party-notices.sh).",
        "This build doesn't include the third-party component list: it is generated by the release build (tools/third-party-notices.sh).",
    ),
    (
        "licenses.arara",
        "Licença do Arara (MPL-2.0)",
        "Arara's license (MPL-2.0)",
    ),
    (
        "licenses.third_party",
        "Componentes de terceiros",
        "Third-party components",
    ),
    ("privacy.title", "Privacidade", "Privacy"),
    // ---- Site não funciona
    (
        "report.title",
        "Relatar um problema neste site",
        "Report a problem with this site",
    ),
    (
        "report.intro",
        "Seu relatório ajuda a decidir o que corrigir primeiro no motor do Arara. Veja abaixo exatamente o que será enviado.",
        "Your report helps decide what to fix first in Arara's engine. See exactly what will be sent below.",
    ),
    ("report.problem", "O que não funciona?", "What isn't working?"),
    (
        "report.problem.no-load",
        "A página não carrega ou fica em branco",
        "The page doesn't load or stays blank",
    ),
    (
        "report.problem.layout",
        "Layout quebrado ou texto ilegível",
        "Broken layout or unreadable text",
    ),
    (
        "report.problem.media",
        "Vídeo ou áudio não toca",
        "Video or audio doesn't play",
    ),
    (
        "report.problem.login",
        "Login, formulário ou pagamento não funciona",
        "Login, form or payment doesn't work",
    ),
    ("report.problem.slow", "Lento ou travando", "Slow or freezing"),
    ("report.problem.other", "Outro problema", "Something else"),
    (
        "report.description",
        "Detalhes (opcional; não escreva dados pessoais)",
        "Details (optional; don't write personal data)",
    ),
    ("report.what", "O que será enviado", "What will be sent"),
    (
        "report.page",
        "Página (sem parâmetros)",
        "Page (without parameters)",
    ),
    ("report.console", "Erros do console", "Console errors"),
    ("report.no_console", "nenhum", "none"),
    ("report.version", "Versão", "Version"),
    ("report.system", "Sistema", "System"),
    (
        "report.not_sent",
        "Não vão: cookies, senhas, o conteúdo da página nem os parâmetros do endereço. O servidor vê o seu IP para limitar abusos, mas não o grava.",
        "Not sent: cookies, passwords, the page content or the address parameters. The server sees your IP to limit abuse, but doesn't store it.",
    ),
    ("report.send", "Enviar relatório", "Send report"),
    ("report.sending", "Enviando…", "Sending…"),
    (
        "report.sent",
        "Obrigado! O relatório foi enviado.",
        "Thank you! The report was sent.",
    ),
    (
        "report.no_server",
        "O servidor de relatórios ainda não está disponível nesta versão: nada foi enviado.",
        "The report server isn't available in this version yet: nothing was sent.",
    ),
    ("report.failed", "O envio falhou: {0}", "Sending failed: {0}"),
    (
        "report.invalid",
        "Só dá para relatar páginas da web (http ou https). Abra o site com problema e use o menu › Site não funciona.",
        "Only web pages (http or https) can be reported. Open the broken site and use the menu › Site not working.",
    ),
    ("report.back", "Voltar ao site", "Back to the site"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> Vec<String> {
        let mut v: Vec<String> = (0..10)
            .map(|i| format!("{{{i}}}"))
            .filter(|p| s.contains(p.as_str()))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn catalog_is_complete_and_consistent() {
        let mut seen = std::collections::HashSet::new();
        for (key, pt, en) in CATALOG {
            assert!(seen.insert(key), "chave repetida: {key}");
            assert!(!pt.is_empty() && !en.is_empty(), "texto vazio: {key}");
            assert_eq!(
                placeholders(pt),
                placeholders(en),
                "marcadores diferentes em {key}"
            );
            assert_eq!(
                pt.matches("<a ").count(),
                en.matches("<a ").count(),
                "links diferentes em {key}"
            );
        }
        // Todo marcador das páginas da interface existe no catálogo.
        for template in [
            include_str!("../ui/toolbar.html"),
            include_str!("../ui/popup.html"),
        ] {
            for part in template.split("{{").skip(1) {
                let marker = part.split("}}").next().unwrap_or("");
                if let Some(key) = marker.strip_prefix("t:").or_else(|| marker.strip_prefix("j:")) {
                    assert!(CATALOG.iter().any(|(k, _, _)| *k == key), "sem tradução: {key}");
                }
            }
        }
    }

    #[test]
    fn detects_language_tags() {
        assert_eq!(Lang::from_tag("pt-BR"), Some(Lang::Pt));
        assert_eq!(Lang::from_tag("pt_PT.UTF-8"), Some(Lang::Pt));
        assert_eq!(Lang::from_tag("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_tag("es-AR"), None);
        assert_eq!(Lang::detect(Some("en")), Lang::En);
        assert_eq!(Lang::detect(Some("pt-BR")), Lang::Pt);
    }

    #[test]
    fn formats_placeholders() {
        assert_eq!(Lang::En.t("menu.quit"), "Quit");
        assert_eq!(Lang::Pt.t("menu.quit"), "Sair");
        set(Lang::Pt);
        assert_eq!(tf("downloads.of", &["1 MB", "2 MB"]), "1 MB de 2 MB");
    }
}
