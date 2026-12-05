//! Páginas da Fase D: primeira execução, importação, navegador padrão,
//! "Site não funciona", licenças e privacidade.

use arara_platform::default_browser::{self, Outcome, Status};
use arara_storage::import::{self, Source, SourceKind};
use url::Url;

use super::{AraraProtocol, escape, page, query};
use crate::i18n::{Lang, current, t, tf};
use crate::ui::{UiAction, UiMessage};

const LICENSE: &str = include_str!("../../../../LICENSE");
const NOTICES: &str = include_str!(concat!(env!("OUT_DIR"), "/third_party_notices.txt"));
const PRIVACY_PT: &str = include_str!("../../../../docs/PRIVACIDADE.md");
const PRIVACY_EN: &str = include_str!("../../../../docs/PRIVACY.md");

/// Quanto tempo o estado de navegador padrão fica guardado (consultar o
/// sistema roda um processo).
const DEFAULT_STATUS_TTL: std::time::Duration = std::time::Duration::from_secs(30);

impl AraraProtocol {
    fn default_status(&self) -> Status {
        let Ok(mut cache) = self.default_status.lock() else {
            return Status::Unknown;
        };
        if let Some((at, status)) = *cache
            && at.elapsed() < DEFAULT_STATUS_TTL
        {
            return status;
        }
        let status = default_browser::status();
        *cache = Some((std::time::Instant::now(), status));
        status
    }

    /// Torna o Arara o navegador padrão e devolve a mensagem para o usuário.
    pub(super) fn make_default(&self) -> String {
        match default_browser::make_default() {
            Ok(Outcome::Done) if cfg!(target_os = "macos") => t("default.done_macos").to_owned(),
            Ok(Outcome::Done) => t("default.done").to_owned(),
            Ok(Outcome::SettingsOpened) => t("default.settings_opened").to_owned(),
            Err(default_browser::Error::NotInstalled) => t("default.not_installed").to_owned(),
            Err(default_browser::Error::Sandboxed) => t("default.sandboxed").to_owned(),
            Err(e) => tf("default.failed", &[&e.to_string()]),
        }
    }

    pub(super) fn default_browser_section(&self, msg: Option<&str>) -> String {
        let status = match self.default_status() {
            Status::Default => t("default.is"),
            Status::NotDefault => t("default.isnt"),
            Status::Unknown => t("default.unknown"),
        };
        let notice = msg
            .map(|m| format!(r#"<p class="notice">{}</p>"#, escape(m)))
            .unwrap_or_default();
        let button = if self.default_status() == Status::Default {
            String::new()
        } else {
            format!(
                r#"<form action="arara://settings/default"><input type="hidden" name="t" value="{}">
<button type="submit">{}</button></form><p class="hint">{}</p>"#,
                escape(&self.token),
                t("default.button"),
                default_hint()
            )
        };
        format!(
            r#"<section class="settings" id="padrao"><h2>{}</h2>{notice}<p>{status}</p>{button}</section>"#,
            t("settings.default_browser")
        )
    }

    // ------------------------------------------------------------ welcome

    pub(super) fn welcome_page(&self) -> String {
        let s = self.settings.lock().map(|s| s.clone()).unwrap_or_default();
        let options = self.engine_options(&s.search_engine);
        let token = escape(&self.token);
        let default = if self.default_status() == Status::Default {
            format!("<p>{}</p>", t("default.is"))
        } else {
            format!(
                r#"<label><input type="checkbox" name="default"> {}</label><p class="hint">{}</p>"#,
                t("default.label"),
                default_hint()
            )
        };
        let body = format!(
            r#"<main class="welcome"><div class="logo"><span>a</span><span>r</span><span>ara</span></div>
<h1>{title}</h1><p>{intro}</p>
<form class="settings" action="arara://welcome/save">
<input type="hidden" name="t" value="{token}">
<section><h2>1. {engine_h}</h2>
<label><select name="engine">{options}</select></label>
<p class="hint">{engine_hint}</p></section>
<section><h2>2. {crash_h}</h2>
<label><input type="checkbox" name="crash_upload" {crash}> {crash_label}</label>
<p class="hint">{crash_hint}</p></section>
<section><h2>3. {import_h}</h2>{import}</section>
<section><h2>4. {default_h}</h2>{default}</section>
<p class="hint">{privacy}</p>
<button type="submit" id="comecar">{start}</button>
<a class="button" href="arara://newtab/">{skip}</a>
</form></main>"#,
            title = t("welcome.title"),
            intro = t("welcome.intro"),
            engine_h = t("welcome.engine"),
            engine_hint = t("welcome.engine_hint"),
            crash_h = t("welcome.crash"),
            crash = if s.crash_upload { "checked" } else { "" },
            crash_label = t("settings.crash_upload"),
            crash_hint = t("welcome.crash_hint"),
            import_h = t("welcome.import"),
            import = import_fields(true),
            default_h = t("welcome.default"),
            privacy = t("welcome.privacy"),
            start = t("welcome.start"),
            skip = t("welcome.skip"),
        );
        page(t("welcome.title"), &body)
    }

    pub(super) fn welcome_save(&self, url: &Url) -> String {
        if let Ok(mut s) = self.settings.lock() {
            if let Some(engine) = query(url, "engine")
                && self.engines.iter().any(|e| e.keyword == engine)
            {
                s.search_engine = engine;
            }
            s.crash_upload = query(url, "crash_upload").is_some_and(|v| v == "on");
            s.welcome_shown = true;
            if let Some(path) = &self.settings_path
                && let Err(e) = s.save(path)
            {
                tracing::error!("não foi possível salvar as configurações: {e}");
            }
        }
        self.notify(UiMessage::Ui(UiAction::SettingsChanged));
        let mut results = self.run_imports(url);
        if query(url, "default").is_some_and(|v| v == "on") {
            results.push(self.make_default());
            if let Ok(mut cache) = self.default_status.lock() {
                *cache = None;
            }
        }
        let items: String = results
            .iter()
            .map(|r| format!("<li>{}</li>", escape(r)))
            .collect();
        let list = if items.is_empty() {
            String::new()
        } else {
            format!("<ul>{items}</ul>")
        };
        let body = format!(
            r#"<main class="welcome"><h1>{}</h1>{list}
<p><a class="button" id="seguir" href="arara://newtab/">{}</a></p></main>"#,
            t("welcome.done"),
            t("welcome.go"),
        );
        page(t("welcome.title"), &body)
    }

    // ------------------------------------------------------------ import

    pub(super) fn import_page(&self, results: Option<&[String]>) -> String {
        let token = escape(&self.token);
        let results = results
            .map(|r| {
                let items: String = r.iter().map(|m| format!("<li>{}</li>", escape(m))).collect();
                format!(
                    r#"<ul class="notice">{items}</ul><p><a href="arara://bookmarks/">{}</a></p>"#,
                    t("import.see_bookmarks")
                )
            })
            .unwrap_or_default();
        let body = format!(
            r#"<main><h1>{title}</h1>{results}
<form class="settings" action="arara://import/run">
<input type="hidden" name="t" value="{token}">
<section>{fields}</section>
<button type="submit">{button}</button></form></main>"#,
            title = t("import.title"),
            fields = import_fields(false),
            button = t("import.button"),
        );
        page(t("import.title"), &body)
    }

    /// Importa o que o formulário pediu (`import=<id>` e `import_file`).
    /// Devolve uma mensagem por fonte.
    pub(super) fn run_imports(&self, url: &Url) -> Vec<String> {
        let wanted: Vec<String> = url
            .query_pairs()
            .filter(|(k, _)| k == "import")
            .map(|(_, v)| v.into_owned())
            .collect();
        let mut sources: Vec<Source> = import::detect()
            .into_iter()
            .filter(|s| wanted.iter().any(|w| w == s.kind.id()))
            .collect();
        let mut results = Vec::new();
        if let Some(file) = query(url, "import_file")
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty())
        {
            let path = expand_home(&file);
            match Source::from_file(&path) {
                Some(source) => sources.push(source),
                None => results.push(tf("import.bad_file", &[&file])),
            }
        }
        let Some(store) = &self.store else {
            return results;
        };
        for source in sources {
            let name = source_name(&source);
            let outcome = import::read(&source).map_err(|e| e.to_string()).and_then(|data| {
                let store = store.lock().map_err(|_| "banco indisponível".to_owned())?;
                store
                    .import(&tf("import.folder", &[&name]), &data)
                    .map_err(|e| e.to_string())
            });
            results.push(match outcome {
                Ok(stats) => tf(
                    "import.done",
                    &[
                        &name,
                        &stats.bookmarks.to_string(),
                        &stats.folders.to_string(),
                        &stats.history.to_string(),
                        &stats.duplicates.to_string(),
                    ],
                ),
                Err(e) => tf("import.failed", &[&name, &e]),
            });
        }
        if results.is_empty() && !wanted.is_empty() {
            results.push(t("import.nothing").to_owned());
        }
        results
    }

    // ------------------------------------------------------------ report

    pub(super) fn report_page(&self) -> String {
        let draft = self.report.lock().ok().and_then(|s| s.draft.clone());
        let Some(draft) = draft.filter(|d| matches!(d.url.scheme(), "http" | "https")) else {
            let body = format!(
                r#"<main><h1>{}</h1><p>{}</p></main>"#,
                t("report.title"),
                t("report.invalid")
            );
            return page(t("report.title"), &body);
        };
        let preview = arara_core::CompatReport::new(
            &draft.url,
            arara_core::CompatProblem::Other,
            "",
            &draft.console_errors,
        );
        let Some(preview) = preview else {
            return page(
                t("report.title"),
                &format!("<main><p>{}</p></main>", t("report.invalid")),
            );
        };
        let problems: String = arara_core::CompatProblem::ALL
            .iter()
            .enumerate()
            .map(|(i, p)| {
                format!(
                    r#"<label><input type="radio" name="problem" value="{}" {}> {}</label>"#,
                    p.id(),
                    if i == 0 { "checked" } else { "" },
                    t(&format!("report.problem.{}", p.id()))
                )
            })
            .collect();
        let console = if preview.console_errors.is_empty() {
            t("report.no_console").to_owned()
        } else {
            format!("<pre>{}</pre>", escape(&preview.console_errors.join("\n")))
        };
        let body = format!(
            r#"<main><h1>{title}</h1><p class="hint">{intro}</p>
<form class="settings" action="arara://report/send">
<input type="hidden" name="t" value="{token}">
<section><h2>{problem}</h2>{problems}
<label class="block">{description}<textarea name="desc" rows="4" maxlength="{max}"></textarea></label></section>
<section><h2>{what}</h2><dl>
<dt>{page_l}</dt><dd><code>{url}</code></dd>
<dt>{console_l} ({n})</dt><dd>{console}</dd>
<dt>{version_l}</dt><dd>{version}</dd>
<dt>{system_l}</dt><dd>{os} / {arch}</dd></dl>
<p class="hint">{not_sent}</p></section>
<button type="submit">{send}</button>
<a class="button" href="{url}">{back}</a></form></main>"#,
            title = t("report.title"),
            intro = t("report.intro"),
            token = escape(&self.token),
            problem = t("report.problem"),
            description = t("report.description"),
            max = arara_core::compat::MAX_DESCRIPTION_CHARS,
            what = t("report.what"),
            page_l = t("report.page"),
            url = escape(&preview.url),
            console_l = t("report.console"),
            n = preview.console_errors.len(),
            version_l = t("report.version"),
            version = escape(&preview.version),
            system_l = t("report.system"),
            os = escape(&preview.os),
            arch = escape(&preview.arch),
            not_sent = t("report.not_sent"),
            send = t("report.send"),
            back = t("report.back"),
        );
        page(t("report.title"), &body)
    }

    pub(super) fn send_report(&self, url: &Url) {
        let Ok(mut state) = self.report.lock() else { return };
        let Some(draft) = state.draft.clone() else { return };
        let problem = query(url, "problem")
            .as_deref()
            .and_then(arara_core::CompatProblem::from_id)
            .unwrap_or(arara_core::CompatProblem::Other);
        let desc = query(url, "desc").unwrap_or_default();
        let Some(report) = arara_core::CompatReport::new(&draft.url, problem, &desc, &draft.console_errors)
        else {
            return;
        };
        // Um envio por rascunho: recarregar a página não manda de novo.
        state.draft = None;
        drop(state);
        crate::report::send(self.report.clone(), report);
    }

    pub(super) fn report_sent_page(&self) -> String {
        use crate::report::Status as S;
        let status = self.report.lock().map(|s| s.status.clone()).unwrap_or_default();
        let (refresh, text) = match status {
            S::Sending => (
                r#"<meta http-equiv="refresh" content="1">"#,
                t("report.sending").to_owned(),
            ),
            S::Sent => ("", t("report.sent").to_owned()),
            S::NoServer => ("", t("report.no_server").to_owned()),
            S::Failed(e) => ("", tf("report.failed", &[&escape(&e)])),
            S::Idle => ("", t("report.invalid").to_owned()),
        };
        let body = format!(
            r#"{refresh}<main><h1>{}</h1><p>{text}</p></main>"#,
            t("report.title")
        );
        page(t("report.title"), &body)
    }
}

/// Campos de importação: um item por navegador encontrado e o arquivo avulso.
fn import_fields(preselect: bool) -> String {
    let detected = import::detect();
    let mut html = String::new();
    if detected.is_empty() {
        html.push_str(&format!(r#"<p class="hint">{}</p>"#, t("welcome.import_none")));
    }
    for source in &detected {
        let label = if source.kind == SourceKind::Firefox || source.path.with_file_name("History").is_file() {
            tf("import.from", &[source.kind.name()])
        } else {
            tf("import.from_bookmarks", &[source.kind.name()])
        };
        html.push_str(&format!(
            r#"<label><input type="checkbox" name="import" value="{}" {}> {}</label>"#,
            source.kind.id(),
            if preselect { "checked" } else { "" },
            escape(&label)
        ));
    }
    html.push_str(&format!(
        r#"<label class="block">{}<input name="import_file" placeholder="{}" autocomplete="off"></label>
<p class="hint">{}</p>"#,
        t("import.file"),
        t("import.file_placeholder"),
        t("import.safari")
    ));
    html
}

fn source_name(source: &Source) -> String {
    match source.kind {
        SourceKind::Html | SourceKind::ChromeJson => source
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| source.kind.name().to_owned()),
        kind => kind.name().to_owned(),
    }
}

/// `~/x` → pasta pessoal.
fn expand_home(path: &str) -> std::path::PathBuf {
    match path.strip_prefix("~/").zip(std::env::var_os("HOME")) {
        Some((rest, home)) => std::path::PathBuf::from(home).join(rest),
        None => std::path::PathBuf::from(path),
    }
}

fn default_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        t("default.hint_macos")
    } else if cfg!(windows) {
        t("default.hint_windows")
    } else {
        t("default.hint_linux")
    }
}

// ---------------------------------------------------------------- licenças e privacidade

pub fn licenses_page() -> String {
    let notices = if NOTICES.trim().is_empty() {
        format!(r#"<p class="hint">{}</p>"#, t("licenses.missing"))
    } else {
        format!(r#"<pre class="licenses">{}</pre>"#, escape(NOTICES))
    };
    let body = format!(
        r#"<main><h1>{}</h1><p>{}</p>
<h2>{}</h2>{notices}
<details><summary>{}</summary><pre class="licenses">{}</pre></details></main>"#,
        t("licenses.title"),
        t("licenses.intro"),
        t("licenses.third_party"),
        t("licenses.arara"),
        escape(LICENSE),
    );
    page(t("licenses.title"), &body)
}

pub fn privacy_page() -> String {
    let md = match current() {
        Lang::Pt => PRIVACY_PT,
        Lang::En => PRIVACY_EN,
    };
    page(t("privacy.title"), &format!("<main>{}</main>", markdown(md)))
}

/// Markdown mínimo dos documentos do próprio projeto: títulos, listas,
/// parágrafos, `código`, **negrito** e [links](url).
pub fn markdown(md: &str) -> String {
    let mut out = String::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut in_list = false;
    let flush = |paragraph: &mut Vec<String>, out: &mut String| {
        if !paragraph.is_empty() {
            out.push_str(&format!("<p>{}</p>\n", inline(&paragraph.join(" "))));
            paragraph.clear();
        }
    };
    for line in md.lines() {
        let trimmed = line.trim();
        let item = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* "));
        let continuation = in_list && item.is_none() && !trimmed.is_empty() && line.starts_with("  ");
        if continuation {
            // Continuação do item anterior: reabre o `<li>`.
            if out.ends_with("</li>\n") {
                out.truncate(out.len() - "</li>\n".len());
                out.push(' ');
                out.push_str(&inline(trimmed));
                out.push_str("</li>\n");
            }
            continue;
        }
        if in_list && item.is_none() {
            out.push_str("</ul>\n");
            in_list = false;
        }
        if let Some(item) = item {
            flush(&mut paragraph, &mut out);
            if !in_list {
                out.push_str("<ul>\n");
                in_list = true;
            }
            out.push_str(&format!("<li>{}</li>\n", inline(item)));
        } else if let Some(level) = (1..=4).find(|n| trimmed.starts_with(&format!("{} ", "#".repeat(*n)))) {
            flush(&mut paragraph, &mut out);
            out.push_str(&format!(
                "<h{level}>{}</h{level}>\n",
                inline(&trimmed[level + 1..])
            ));
        } else if trimmed.is_empty() {
            flush(&mut paragraph, &mut out);
        } else {
            paragraph.push(trimmed.to_owned());
        }
    }
    flush(&mut paragraph, &mut out);
    if in_list {
        out.push_str("</ul>\n");
    }
    out
}

fn inline(text: &str) -> String {
    let escaped = escape(text);
    let mut out = String::new();
    let mut rest = escaped.as_str();
    while !rest.is_empty() {
        if let Some(code) = rest.strip_prefix('`')
            && let Some(end) = code.find('`')
        {
            out.push_str(&format!("<code>{}</code>", &code[..end]));
            rest = &code[end + 1..];
        } else if let Some(bold) = rest.strip_prefix("**")
            && let Some(end) = bold.find("**")
        {
            out.push_str(&format!("<b>{}</b>", &bold[..end]));
            rest = &bold[end + 2..];
        } else if let Some(link) = rest.strip_prefix('[')
            && let Some(mid) = link.find("](")
            && let Some(end) = link[mid + 2..].find(')')
        {
            let href = &link[mid + 2..mid + 2 + end];
            let safe = ["https://", "http://", "arara://", "#"]
                .iter()
                .any(|p| href.starts_with(p));
            if safe {
                out.push_str(&format!(r#"<a href="{href}">{}</a>"#, &link[..mid]));
            } else {
                out.push_str(&link[..mid]);
            }
            rest = &link[mid + 2 + end + 1..];
        } else {
            let c = rest.chars().next().unwrap_or(' ');
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_project_markdown() {
        let html = markdown(
            "# Título\n\nUm `código` e **negrito**\ncontinua.\n\n- item [link](https://a.com/)\n  segue\n- <b>x</b> [ruim](javascript:x)\n\n## Fim\n",
        );
        assert!(html.contains("<h1>Título</h1>"));
        assert!(html.contains("<p>Um <code>código</code> e <b>negrito</b> continua.</p>"));
        assert!(html.contains(r#"<li>item <a href="https://a.com/">link</a> segue</li>"#));
        assert!(html.contains("<li>&lt;b&gt;x&lt;/b&gt; ruim</li>"));
        assert!(html.contains("<h2>Fim</h2>"));
    }

    #[test]
    fn privacy_documents_exist_in_both_languages() {
        assert!(
            PRIVACY_PT.contains("relatórios de travamento")
                || PRIVACY_PT.contains("Relatórios de travamento")
        );
        assert!(PRIVACY_EN.to_lowercase().contains("crash reports"));
        assert!(LICENSE.contains("Mozilla Public License Version 2.0"));
    }
}
