//! Motor do AraraShield no navegador.
//!
//! É o mesmo modelo do app Android (`FilterEngine.kt`): bloqueio por domínio,
//! com casamento por sufixo (`exemplo.com` cobre `ads.exemplo.com`), quatro
//! categorias que o usuário liga e desliga, listas de permitidos e bloqueados
//! do usuário e SafeSearch na proteção familiar.
//!
//! Diferenças em relação ao app, que corrigem limitações conhecidas dele:
//! - A categoria vem da lista de origem, não de trechos do nome. Um domínio
//!   de anúncio com "cam" ou "bet" no nome continua sendo anúncio.
//! - Um domínio presente em várias listas guarda todas as categorias
//!   (máscara de bits). Desligar "Adulto" não libera algo que também é anúncio.
//! - A heurística para domínios adultos não catalogados casa só rótulos
//!   inteiros (`porn.exemplo.com`, `x-porn.net`), nunca trechos (`sussex`).
//! - No navegador, o SafeSearch reescreve a URL da busca. Não é preciso
//!   falsificar DNS.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

/// Categoria de bloqueio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    Advertising,
    Tracking,
    Gambling,
    Adult,
    /// Domínio na lista de bloqueados do usuário.
    UserBlocked,
}

impl Category {
    const fn bit(self) -> u8 {
        match self {
            Category::Advertising => 1,
            Category::Tracking => 2,
            Category::Gambling => 4,
            Category::Adult => 8,
            Category::UserBlocked => 16,
        }
    }

    /// Nome exibido ao usuário (mesmos textos do app Android).
    pub fn label(self) -> &'static str {
        match self {
            Category::Advertising => "Publicidade e pop-ups",
            Category::Tracking => "Rastreador e telemetria",
            Category::Gambling => "Apostas e cassinos",
            Category::Adult => "Conteúdo adulto",
            Category::UserBlocked => "Lista de bloqueio do usuário",
        }
    }

    /// Identificador estável (URLs, configurações).
    pub fn id(self) -> &'static str {
        match self {
            Category::Advertising => "advertising",
            Category::Tracking => "tracking",
            Category::Gambling => "gambling",
            Category::Adult => "adult",
            Category::UserBlocked => "user-blocked",
        }
    }

    pub fn from_id(id: &str) -> Option<Category> {
        Some(match id {
            "advertising" => Category::Advertising,
            "tracking" => Category::Tracking,
            "gambling" => Category::Gambling,
            "adult" => Category::Adult,
            "user-blocked" => Category::UserBlocked,
            _ => return None,
        })
    }

    /// Categorias de "conteúdo": valem mesmo com o bloqueador de anúncios
    /// desligado no site, porque protegem o usuário, não a página.
    pub fn is_content_filter(self) -> bool {
        matches!(self, Category::Gambling | Category::Adult | Category::UserBlocked)
    }
}

/// Ordem de relato quando um domínio tem várias categorias ativas.
const PRIORITY: [Category; 4] = [
    Category::Adult,
    Category::Gambling,
    Category::Tracking,
    Category::Advertising,
];

/// Categorias ligadas pelo usuário. Padrão igual ao app: adulto desligado.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Categories {
    pub advertising: bool,
    pub tracking: bool,
    pub gambling: bool,
    /// Proteção familiar: bloqueio adulto e SafeSearch.
    pub adult: bool,
}

impl Default for Categories {
    fn default() -> Self {
        Categories {
            advertising: true,
            tracking: true,
            gambling: true,
            adult: false,
        }
    }
}

impl Categories {
    fn mask(self) -> u8 {
        let mut m = Category::UserBlocked.bit();
        if self.advertising {
            m |= Category::Advertising.bit();
        }
        if self.tracking {
            m |= Category::Tracking.bit();
        }
        if self.gambling {
            m |= Category::Gambling.bit();
        }
        if self.adult {
            m |= Category::Adult.bit();
        }
        m
    }
}

/// Domínio bloqueado e o motivo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub category: Category,
    /// Regra que casou: o domínio da lista ou a heurística.
    pub rule: String,
}

/// De que tipo é uma lista baixada. O prefixo do arquivo define o tipo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    /// Anúncios e rastreadores. Cada domínio vira um dos dois pelo nome.
    Ads,
    Gambling,
    Adult,
}

impl ListKind {
    /// `ads-*.txt`, `gambling-*.txt`, `adult-*.txt`.
    pub fn from_file_name(name: &str) -> Option<ListKind> {
        if !name.ends_with(".txt") {
            return None;
        }
        Some(if name.starts_with("ads-") {
            ListKind::Ads
        } else if name.starts_with("gambling-") {
            ListKind::Gambling
        } else if name.starts_with("adult-") {
            ListKind::Adult
        } else {
            return None;
        })
    }
}

/// Rótulos que identificam telemetria numa lista de anúncios/rastreadores.
const TRACKING_LABELS: &[&str] = &[
    "analytics",
    "telemetry",
    "tracker",
    "tracking",
    "metrics",
    "metric",
    "stats",
    "pixel",
    "collect",
    "beacon",
];

/// Heurística adulta: rótulos inteiros (separados por `.` ou `-`).
const ADULT_LABELS: &[&str] = &[
    "porn",
    "porno",
    "xxx",
    "xvideos",
    "xnxx",
    "redtube",
    "youporn",
    "hentai",
    "nsfw",
    "sexcam",
    "livecam",
    "brazzers",
    "erome",
    "chaturbate",
    "stripchat",
    "onlyfans",
];
const ADULT_TLDS: &[&str] = &["xxx", "porn", "adult", "sex"];
const GAMBLING_TLDS: &[&str] = &["bet", "casino", "poker", "bingo"];

/// Regras fixas do app Android (garantidas mesmo sem listas baixadas).
const CORE_ADS: &[&str] = &[
    "googleads.g.doubleclick.net",
    "adservice.google.com",
    "pagead2.googlesyndication.com",
    "pagead2.googleadservices.com",
    "pubads.g.doubleclick.net",
    "ad.doubleclick.net",
    "adclick.g.doubleclick.net",
    "static.doubleclick.net",
    "mediavisor.doubleclick.net",
    "securepubads.g.doubleclick.net",
    "ads.youtube.com",
    "unityads.unity3d.com",
    "admob.com",
    "applovin.com",
    "applvn.com",
    "ironsrc.com",
    "vungle.com",
    "chartboost.com",
    "inmobi.com",
    "adcolony.com",
    "tapjoy.com",
    "mopub.com",
    "amazon-adsystem.com",
    "an.facebook.com",
    "ads-twitter.com",
    "ads.tiktok.com",
    "outbrain.com",
    "taboola.com",
    "criteo.com",
    "popcash.net",
    "popads.net",
    "propellerads.com",
    "exoclick.com",
    "trafficjunky.com",
    "ero-advertising.com",
    "adsterra.com",
];
const CORE_TRACKING: &[&str] = &[
    "pixel.facebook.com",
    "analytics.tiktok.com",
    "telemetry.sdk.mob.com",
    "scorecardresearch.com",
    "flurry.com",
];
const CORE_GAMBLING: &[&str] = &[
    "blaze.com",
    "betano.com",
    "bet365.com",
    "betfair.com",
    "sportingbet.com",
    "kto.com",
    "estrelabet.com",
    "pixbet.com",
    "f12.bet",
    "novibet.com",
    "parimatch.com",
    "superbet.com",
    "playpix.com",
    "esportesdasorte.com",
    "apostaganha.bet",
    "casadeapostas.com",
    "vaidebet.com",
    "brazino777.com",
];
const CORE_ADULT: &[&str] = &[
    "xvideos.com",
    "xvideos2.com",
    "xvideos3.com",
    "xvideos-cdn.com",
    "xv-ru.com",
    "xv-cdn.com",
    "pornhub.com",
    "pornhubpremium.com",
    "phncdn.com",
    "xnxx.com",
    "xnxx-cdn.com",
    "xnxx2.com",
    "xnxx3.com",
    "xhamster.com",
    "xhamster2.com",
    "xhamsterlive.com",
    "xhcdn.com",
    "redtube.com",
    "redtube.com.br",
    "rtcdn.com",
    "youporn.com",
    "ypncdn.com",
    "spankbang.com",
    "sb-cd.com",
    "eporner.com",
    "hqporner.com",
    "beeg.com",
    "daftsex.com",
    "tube8.com",
    "xtube.com",
    "tnaflix.com",
    "empflix.com",
    "slutload.com",
    "motherless.com",
    "heavy-r.com",
    "efukt.com",
    "kaotic.com",
    "crazyshit.com",
    "thumbzilla.com",
    "porntrex.com",
    "txxx.com",
    "upornia.com",
    "vjav.com",
    "erome.com",
    "onlyfans.com",
    "fansly.com",
    "manyvids.com",
    "privacy.com.br",
    "closefans.com.br",
    "fapello.com",
    "coomer.su",
    "kemono.su",
    "redgifs.com",
    "gifdeliverynetwork.com",
    "chaturbate.com",
    "highwebmedia.com",
    "stripchat.com",
    "strpst.com",
    "bongacams.com",
    "livejasmin.com",
    "cam4.com",
    "cam4.com.br",
    "myfreecams.com",
    "camsoda.com",
    "flirt4free.com",
    "imlive.com",
    "cameraprive.com",
    "streamate.com",
    "jerkmate.com",
    "rule34.xxx",
    "rule34.paheal.net",
    "gelbooru.com",
    "danbooru.donmai.us",
    "nhentai.net",
    "nhentai.to",
    "hentaihaven.xxx",
    "hanime.tv",
    "e-hentai.org",
    "exhentai.org",
    "fakku.net",
    "luscious.net",
    "f95zone.to",
    "fatalmodel.com",
    "photoacompanhantes.com",
    "skokka.com",
    "gpguia.net",
    "mundomais.com.br",
    "cnnamador.com",
    "amadorasbr.com",
    "caiunanet.com",
    "xvideosbr.com",
    "sexlog.com",
    "d4swing.com",
    "brazzers.com",
    "brazzersnetwork.com",
    "naughtyamerica.com",
    "realitykings.com",
    "bangbros.com",
    "mofos.com",
    "twistys.com",
    "digitalplayground.com",
    "wicked.com",
    "vixen.com",
    "blacked.com",
    "tushy.com",
    "bcvcdn.com",
    "doppiocdn.com",
];

/// Falsos positivos das listas externas: sites de uso comum que nunca são
/// bloqueados pelas listas (a lista "sempre bloquear" do usuário ainda vale).
/// Achados na triagem do Tranco (`docs/compat-triagem.md`).
const NEVER_BLOCK: &[&str] = &[
    // Encurtador do X/Twitter: bloquear quebra todo link compartilhado.
    "t.co",
    "imgur.com",
    "otto.de",
];

/// Entradas de hosts que não são domínios bloqueados.
const HOSTS_NOISE: &[&str] = &[
    "localhost",
    "localhost.localdomain",
    "local",
    "broadcasthost",
    "ip6-localhost",
    "ip6-loopback",
    "ip6-localnet",
    "ip6-mcastprefix",
    "ip6-allnodes",
    "ip6-allrouters",
    "ip6-allhosts",
    "0.0.0.0",
];

/// Extrai os domínios de uma lista. Aceita três formatos:
/// hosts (`0.0.0.0 dominio`), adblock simples (`||dominio^`) e um domínio por linha.
pub fn parse_domains(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().filter_map(|raw| {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('!') || line.starts_with('[') {
            return None;
        }
        let candidate = if let Some(rule) = line.strip_prefix("||") {
            // Só regras de domínio inteiro, sem caminho nem modificadores.
            rule.strip_suffix('^')?
        } else {
            let mut parts = line.split_whitespace();
            let first = parts.next()?;
            match parts.next() {
                Some(second) if matches!(first, "0.0.0.0" | "127.0.0.1" | "::" | "::1") => second,
                Some(_) => return None,
                None => first,
            }
        };
        normalize(candidate).filter(|d| !HOSTS_NOISE.contains(&d.as_str()))
    })
}

/// Normaliza e valida um domínio (minúsculas, sem ponto final).
pub fn normalize(domain: &str) -> Option<String> {
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let valid = d.contains('.')
        && !d.starts_with('.')
        && !d.starts_with('-')
        && d.len() <= 253
        && d.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    valid.then_some(d)
}

fn labels(domain: &str) -> impl Iterator<Item = &str> {
    domain.split(['.', '-'])
}

/// `host` e cada domínio pai: `a.b.com`, `b.com`, `com`.
fn suffixes(host: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(host), |d| d.split_once('.').map(|(_, rest)| rest))
}

fn suffix_match(set: &HashSet<String>, host: &str) -> Option<String> {
    suffixes(host).find(|s| set.contains(*s)).map(str::to_owned)
}

#[derive(Clone, Default)]
pub struct DomainShield {
    rules: HashMap<Box<str>, u8>,
    allow: HashSet<String>,
    deny: HashSet<String>,
    categories: Categories,
}

impl DomainShield {
    /// Só as regras fixas: funciona offline desde a primeira execução.
    pub fn builtin() -> Self {
        let mut s = DomainShield::default();
        s.add_all(CORE_ADS.iter().copied(), Category::Advertising);
        s.add_all(CORE_TRACKING.iter().copied(), Category::Tracking);
        s.add_all(CORE_GAMBLING.iter().copied(), Category::Gambling);
        s.add_all(CORE_ADULT.iter().copied(), Category::Adult);
        s
    }

    /// Regras fixas mais as listas `ads-*`, `gambling-*` e `adult-*` de `dir`.
    pub fn load_dir(dir: &Path) -> Self {
        let mut s = DomainShield::builtin();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return s;
        };
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            let kind = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(ListKind::from_file_name);
            if let (Some(kind), Ok(text)) = (kind, std::fs::read_to_string(&path)) {
                s.add_list(&text, kind);
            }
        }
        s
    }

    /// Soma uma lista ao motor.
    pub fn add_list(&mut self, text: &str, kind: ListKind) {
        for domain in parse_domains(text) {
            let category = match kind {
                ListKind::Gambling => Category::Gambling,
                ListKind::Adult => Category::Adult,
                ListKind::Ads if labels(&domain).any(|l| TRACKING_LABELS.contains(&l)) => Category::Tracking,
                ListKind::Ads => Category::Advertising,
            };
            *self.rules.entry(domain.into_boxed_str()).or_default() |= category.bit();
        }
    }

    fn add_all<'a>(&mut self, domains: impl Iterator<Item = &'a str>, category: Category) {
        for d in domains {
            *self.rules.entry(d.into()).or_default() |= category.bit();
        }
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    pub fn categories(&self) -> Categories {
        self.categories
    }

    pub fn set_categories(&mut self, categories: Categories) {
        self.categories = categories;
    }

    /// Listas do usuário. A de permitidos tem precedência absoluta.
    pub fn set_user_lists(
        &mut self,
        allow: impl IntoIterator<Item = String>,
        deny: impl IntoIterator<Item = String>,
    ) {
        self.allow = allow.into_iter().filter_map(|d| normalize(&d)).collect();
        self.deny = deny.into_iter().filter_map(|d| normalize(&d)).collect();
    }

    pub fn allowed(&self) -> Vec<String> {
        sorted(&self.allow)
    }

    pub fn denied(&self) -> Vec<String> {
        sorted(&self.deny)
    }

    /// Decide se o domínio `host` deve ser bloqueado.
    pub fn check_host(&self, host: &str) -> Option<Block> {
        let host = normalize(host)?;
        if suffix_match(&self.allow, &host).is_some() {
            return None;
        }
        if let Some(rule) = suffix_match(&self.deny, &host) {
            return Some(Block {
                category: Category::UserBlocked,
                rule,
            });
        }
        if suffixes(&host).any(|s| NEVER_BLOCK.contains(&s)) {
            return None;
        }
        let tld = host.rsplit('.').next().unwrap_or("");
        if self.categories.adult {
            if ADULT_TLDS.contains(&tld) {
                return Some(Block {
                    category: Category::Adult,
                    rule: format!("*.{tld}"),
                });
            }
            if let Some(word) = labels(&host).find(|l| ADULT_LABELS.contains(l)) {
                return Some(Block {
                    category: Category::Adult,
                    rule: format!("heurística: {word}"),
                });
            }
        }
        if self.categories.gambling && GAMBLING_TLDS.contains(&tld) {
            return Some(Block {
                category: Category::Gambling,
                rule: format!("*.{tld}"),
            });
        }
        let active = self.categories.mask();
        for suffix in suffixes(&host) {
            let Some(&bits) = self.rules.get(suffix) else {
                continue;
            };
            let hit = bits & active;
            if hit != 0 {
                let category = PRIORITY.into_iter().find(|c| hit & c.bit() != 0)?;
                return Some(Block {
                    category,
                    rule: suffix.to_owned(),
                });
            }
        }
        None
    }

    /// Com a proteção familiar ligada, força o SafeSearch nas buscas.
    /// Devolve a URL reescrita, ou `None` se nada muda.
    pub fn safe_search(&self, url: &Url) -> Option<Url> {
        if !self.categories.adult {
            return None;
        }
        let host = url.host_str()?.to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        let (key, value) = if is_google(host) && url.path() == "/search" {
            ("safe", "active")
        } else if host == "bing.com" && url.path() == "/search" {
            ("adlt", "strict")
        } else if host == "duckduckgo.com" && url.query_pairs().any(|(k, _)| k == "q") {
            ("kp", "1")
        } else if host == "search.yahoo.com" && url.path().starts_with("/search") {
            ("vm", "r")
        } else {
            return None;
        };
        if url.query_pairs().any(|(k, v)| k == key && v == value) {
            return None;
        }
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| k != key)
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let mut out = url.clone();
        {
            let mut q = out.query_pairs_mut();
            q.clear();
            for (k, v) in &pairs {
                q.append_pair(k, v);
            }
            q.append_pair(key, value);
        }
        Some(out)
    }
}

fn is_google(host: &str) -> bool {
    // google.com, google.com.br, google.co.uk, google.de…
    host.strip_prefix("google.").is_some_and(|rest| {
        let parts: Vec<_> = rest.split('.').collect();
        (1..=2).contains(&parts.len()) && parts.iter().all(|p| p.len() <= 3 && !p.is_empty())
    })
}

fn sorted(set: &HashSet<String>) -> Vec<String> {
    let mut v: Vec<_> = set.iter().cloned().collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn family() -> Categories {
        Categories {
            adult: true,
            ..Default::default()
        }
    }

    #[test]
    fn parses_all_list_formats() {
        let text = "# hosts\n0.0.0.0 ads.exemplo.com\n127.0.0.1 localhost\n0.0.0.0 0.0.0.0\n\
                    ! adblock\n||track.exemplo.net^\n||x.com/caminho^\n||y.com^$third-party\n\
                    plain.exemplo.org # comentário\nnao-e-dominio\nUPPER.Exemplo.COM.\n";
        let got: Vec<_> = parse_domains(text).collect();
        assert_eq!(
            got,
            [
                "ads.exemplo.com",
                "track.exemplo.net",
                "plain.exemplo.org",
                "upper.exemplo.com"
            ]
        );
    }

    #[test]
    fn suffix_matching_and_categories_from_source() {
        let mut s = DomainShield::default();
        s.add_list(
            "0.0.0.0 camadas-ads.com\n0.0.0.0 analytics.exemplo.com\n",
            ListKind::Ads,
        );
        s.add_list("cassino.test\n", ListKind::Gambling);
        let b = s.check_host("cdn.camadas-ads.com").unwrap();
        // No app, "cam" no nome virava Adulto; aqui é Publicidade, como a lista diz.
        assert_eq!(
            b,
            Block {
                category: Category::Advertising,
                rule: "camadas-ads.com".into()
            }
        );
        assert_eq!(
            s.check_host("analytics.exemplo.com").unwrap().category,
            Category::Tracking
        );
        assert_eq!(
            s.check_host("www.cassino.test").unwrap().category,
            Category::Gambling
        );
        assert!(s.check_host("exemplo.com").is_none());
    }

    #[test]
    fn toggles_respect_all_categories_of_a_domain() {
        let mut s = DomainShield::default();
        s.add_list("both.test\n", ListKind::Ads);
        s.add_list("both.test\nonly-adult.test\n", ListKind::Adult);
        // Adulto desligado (padrão): continua bloqueado por ser anúncio.
        assert_eq!(s.check_host("both.test").unwrap().category, Category::Advertising);
        assert!(s.check_host("only-adult.test").is_none());
        s.set_categories(family());
        assert_eq!(s.check_host("both.test").unwrap().category, Category::Adult);
        s.set_categories(Categories {
            advertising: false,
            ..Default::default()
        });
        assert!(s.check_host("both.test").is_none());
    }

    #[test]
    fn user_lists_take_precedence() {
        let mut s = DomainShield::builtin();
        assert!(s.check_host("pagead2.googlesyndication.com").is_some());
        s.set_user_lists(["googlesyndication.com".into()], ["meu-bloqueio.test".into()]);
        assert!(s.check_host("pagead2.googlesyndication.com").is_none());
        let b = s.check_host("sub.meu-bloqueio.test").unwrap();
        assert_eq!(b.category, Category::UserBlocked);
        assert_eq!(b.rule, "meu-bloqueio.test");
    }

    #[test]
    fn common_sites_are_never_blocked_by_lists() {
        let mut s = DomainShield::builtin();
        s.add_list(
            "0.0.0.0 t.co\n0.0.0.0 i.imgur.com\n0.0.0.0 otto.de\n0.0.0.0 ads.test\n",
            ListKind::Ads,
        );
        for host in ["t.co", "i.imgur.com", "www.otto.de"] {
            assert!(s.check_host(host).is_none(), "{host}");
        }
        assert!(s.check_host("ads.test").is_some());
        // O usuário ainda pode bloquear de propósito.
        s.set_user_lists([], ["t.co".into()]);
        assert_eq!(s.check_host("t.co").unwrap().category, Category::UserBlocked);
    }

    #[test]
    fn adult_heuristic_is_strict_and_only_with_family_on() {
        let mut s = DomainShield::default();
        assert!(s.check_host("free-porn.test").is_none());
        s.set_categories(family());
        assert_eq!(s.check_host("free-porn.test").unwrap().category, Category::Adult);
        assert_eq!(s.check_host("qualquer.xxx").unwrap().category, Category::Adult);
        for benign in [
            "sussex.ac.uk",
            "unissex.com.br",
            "sextafeira.com",
            "youtube.com",
            "bandcamp.com",
        ] {
            assert!(s.check_host(benign).is_none(), "{benign}");
        }
    }

    #[test]
    fn gambling_tlds() {
        let s = DomainShield::default();
        assert_eq!(s.check_host("algo.bet").unwrap().category, Category::Gambling);
        assert!(s.check_host("alphabet.com").is_none());
    }

    #[test]
    fn builtin_core_rules() {
        let mut s = DomainShield::builtin();
        assert_eq!(
            s.check_host("www.betano.com").unwrap().category,
            Category::Gambling
        );
        assert!(
            s.check_host("www.xvideos.com").is_none(),
            "adulto desligado por padrão"
        );
        s.set_categories(family());
        assert_eq!(s.check_host("www.xvideos.com").unwrap().category, Category::Adult);
    }

    #[test]
    fn load_dir_uses_file_prefix() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ads-x.txt"), "0.0.0.0 a.test\n").unwrap();
        std::fs::write(dir.path().join("gambling-y.txt"), "g.test\n").unwrap();
        std::fs::write(dir.path().join("outro.txt"), "o.test\n").unwrap();
        let s = DomainShield::load_dir(dir.path());
        assert_eq!(s.check_host("a.test").unwrap().category, Category::Advertising);
        assert_eq!(s.check_host("g.test").unwrap().category, Category::Gambling);
        assert!(s.check_host("o.test").is_none());
    }

    #[test]
    fn safe_search_rewrites() {
        let mut s = DomainShield::default();
        let g = Url::parse("https://www.google.com.br/search?q=gato&safe=off").unwrap();
        assert!(s.safe_search(&g).is_none(), "só com proteção familiar");
        s.set_categories(family());
        let out = s.safe_search(&g).unwrap();
        assert_eq!(
            out.as_str(),
            "https://www.google.com.br/search?q=gato&safe=active"
        );
        assert!(s.safe_search(&out).is_none(), "idempotente");
        let b = Url::parse("https://www.bing.com/search?q=gato").unwrap();
        assert!(s.safe_search(&b).unwrap().as_str().ends_with("adlt=strict"));
        let d = Url::parse("https://duckduckgo.com/?q=gato").unwrap();
        assert!(s.safe_search(&d).unwrap().as_str().ends_with("kp=1"));
        let other = Url::parse("https://google.example.com/search?q=x").unwrap();
        assert!(s.safe_search(&other).is_none());
    }
}
