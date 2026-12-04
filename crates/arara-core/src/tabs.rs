//! Faixa de abas de uma janela.
//!
//! Invariantes mantidas por [`TabStrip`]:
//! - abas fixadas ficam sempre antes das não fixadas;
//! - se existe ao menos uma aba, existe exatamente uma aba ativa;
//! - fechar a aba ativa ativa a vizinha à direita (ou à esquerda, se era a última),
//!   como no Chrome.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use url::Url;

/// Quantas abas fechadas são lembradas para "reabrir aba fechada".
pub const CLOSED_TABS_LIMIT: usize = 25;

/// Identificador estável de uma aba durante a vida do processo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TabId(pub u64);

impl TabId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        TabId(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    pub url: Option<Url>,
    pub title: String,
    pub loading: bool,
    pub pinned: bool,
    pub muted: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Contagem de requisições bloqueadas pelo bloqueador nesta página.
    pub blocked_requests: u32,
}

impl Tab {
    pub fn new(url: Option<Url>) -> Self {
        Tab {
            id: TabId::next(),
            url,
            title: String::new(),
            loading: false,
            pinned: false,
            muted: false,
            can_go_back: false,
            can_go_forward: false,
            blocked_requests: 0,
        }
    }

    /// Título para exibir: o da página ou, na falta dele, a URL.
    pub fn display_title(&self) -> String {
        if !self.title.trim().is_empty() {
            return self.title.trim().to_owned();
        }
        match &self.url {
            Some(url) => url
                .host_str()
                .map(str::to_owned)
                .unwrap_or_else(|| url.to_string()),
            None => "Nova aba".to_owned(),
        }
    }
}

/// Uma aba fechada que pode ser reaberta.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTab {
    pub tab: Tab,
    pub index: usize,
}

#[derive(Debug, Default)]
pub struct TabStrip {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    /// Abas fechadas recentemente (mais recente no fim).
    closed: VecDeque<ClosedTab>,
}

impl TabStrip {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }

    pub fn active(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.get(id))
    }

    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    /// Abre uma aba no fim da faixa. Se `activate`, ela vira a ativa.
    pub fn open(&mut self, tab: Tab, activate: bool) -> TabId {
        let index = self.tabs.len();
        self.insert_at(tab, index, activate)
    }

    /// Abre uma aba logo depois da aba `after` (links abertos "em nova aba").
    pub fn open_after(&mut self, tab: Tab, after: TabId, activate: bool) -> TabId {
        let index = self.index_of(after).map(|i| i + 1).unwrap_or(self.tabs.len());
        self.insert_at(tab, index, activate)
    }

    fn insert_at(&mut self, mut tab: Tab, index: usize, activate: bool) -> TabId {
        let pinned = self.pinned_count();
        let index = if tab.pinned {
            index.min(pinned)
        } else {
            index.clamp(pinned, self.tabs.len())
        };
        let id = tab.id;
        tab.blocked_requests = 0;
        self.tabs.insert(index, tab);
        if activate || self.active.is_none() {
            self.active = Some(id);
        }
        id
    }

    /// Ativa uma aba. Retorna `false` se ela não existe.
    pub fn activate(&mut self, id: TabId) -> bool {
        if self.get(id).is_some() {
            self.active = Some(id);
            true
        } else {
            false
        }
    }

    /// Ativa a aba de posição `index` (atalhos Cmd+1..8). `Cmd+9` usa [`Self::activate_last`].
    pub fn activate_index(&mut self, index: usize) -> Option<TabId> {
        let id = self.tabs.get(index)?.id;
        self.active = Some(id);
        Some(id)
    }

    pub fn activate_last(&mut self) -> Option<TabId> {
        let id = self.tabs.last()?.id;
        self.active = Some(id);
        Some(id)
    }

    /// Ativa a aba seguinte (`delta = 1`) ou anterior (`delta = -1`), circulando.
    pub fn cycle(&mut self, delta: isize) -> Option<TabId> {
        let len = self.tabs.len() as isize;
        if len == 0 {
            return None;
        }
        let current = self.active.and_then(|id| self.index_of(id)).unwrap_or(0) as isize;
        let next = (current + delta).rem_euclid(len) as usize;
        self.activate_index(next)
    }

    /// Fecha uma aba e devolve a aba que ficou ativa (se houver).
    pub fn close(&mut self, id: TabId) -> Option<TabId> {
        let index = self.index_of(id)?;
        let tab = self.tabs.remove(index);
        self.closed.push_back(ClosedTab { tab, index });
        while self.closed.len() > CLOSED_TABS_LIMIT {
            self.closed.pop_front();
        }
        if self.active == Some(id) {
            self.active = if self.tabs.is_empty() {
                None
            } else {
                Some(self.tabs[index.min(self.tabs.len() - 1)].id)
            };
        }
        self.active
    }

    /// Fecha todas as abas exceto `keep` (e as fixadas, como no Chrome).
    pub fn close_others(&mut self, keep: TabId) -> Vec<TabId> {
        let to_close: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.id != keep && !t.pinned)
            .map(|t| t.id)
            .collect();
        for id in &to_close {
            self.close(*id);
        }
        self.activate(keep);
        to_close
    }

    /// Reabre a última aba fechada na posição em que estava.
    pub fn reopen_closed(&mut self) -> Option<TabId> {
        let ClosedTab { mut tab, index } = self.closed.pop_back()?;
        // A aba reaberta ganha um novo id: o antigo pode ter sido associado a
        // uma webview já destruída.
        tab.id = TabId::next();
        tab.loading = false;
        Some(self.insert_at(tab, index, true))
    }

    pub fn closed_count(&self) -> usize {
        self.closed.len()
    }

    /// Move uma aba para `to`, respeitando a fronteira entre fixadas e não fixadas.
    pub fn move_tab(&mut self, id: TabId, to: usize) -> bool {
        let Some(from) = self.index_of(id) else {
            return false;
        };
        let tab = self.tabs.remove(from);
        let pinned = self.pinned_count();
        let to = if tab.pinned {
            to.min(pinned)
        } else {
            to.clamp(pinned, self.tabs.len())
        };
        self.tabs.insert(to, tab);
        true
    }

    /// Fixa ou desafixa uma aba, levando-a para a fronteira correta.
    pub fn set_pinned(&mut self, id: TabId, pinned: bool) -> bool {
        let Some(from) = self.index_of(id) else {
            return false;
        };
        if self.tabs[from].pinned == pinned {
            return true;
        }
        let mut tab = self.tabs.remove(from);
        tab.pinned = pinned;
        let boundary = self.pinned_count();
        self.tabs.insert(boundary, tab);
        true
    }

    /// Aplica uma alteração à aba, se ela existir.
    pub fn update(&mut self, id: TabId, f: impl FnOnce(&mut Tab)) -> bool {
        match self.get_mut(id) {
            Some(tab) => {
                f(tab);
                true
            },
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Option<Url> {
        Some(Url::parse(s).unwrap())
    }

    fn strip_with(n: usize) -> (TabStrip, Vec<TabId>) {
        let mut strip = TabStrip::new();
        let ids = (0..n)
            .map(|i| strip.open(Tab::new(url(&format!("https://site{i}.test/"))), false))
            .collect();
        (strip, ids)
    }

    #[test]
    fn first_tab_becomes_active() {
        let (strip, ids) = strip_with(3);
        assert_eq!(strip.active_id(), Some(ids[0]));
    }

    #[test]
    fn closing_active_tab_activates_right_neighbor_then_left() {
        let (mut strip, ids) = strip_with(3);
        strip.activate(ids[1]);
        assert_eq!(strip.close(ids[1]), Some(ids[2]));
        assert_eq!(strip.close(ids[2]), Some(ids[0]));
        assert_eq!(strip.close(ids[0]), None);
        assert!(strip.is_empty());
    }

    #[test]
    fn closing_inactive_tab_keeps_active() {
        let (mut strip, ids) = strip_with(3);
        strip.activate(ids[2]);
        strip.close(ids[0]);
        assert_eq!(strip.active_id(), Some(ids[2]));
    }

    #[test]
    fn reopen_restores_position() {
        let (mut strip, ids) = strip_with(3);
        strip.close(ids[1]);
        let reopened = strip.reopen_closed().unwrap();
        assert_eq!(strip.index_of(reopened), Some(1));
        assert_eq!(strip.active_id(), Some(reopened));
        assert_eq!(strip.tabs()[1].url, url("https://site1.test/"));
        assert!(strip.reopen_closed().is_none());
    }

    #[test]
    fn closed_tabs_are_bounded() {
        let (mut strip, ids) = strip_with(CLOSED_TABS_LIMIT + 5);
        for id in ids {
            strip.close(id);
        }
        assert_eq!(strip.closed_count(), CLOSED_TABS_LIMIT);
    }

    #[test]
    fn pinned_tabs_stay_first() {
        let (mut strip, ids) = strip_with(4);
        strip.set_pinned(ids[3], true);
        assert_eq!(strip.tabs()[0].id, ids[3]);
        // Uma aba não fixada não pode ir para antes de uma fixada.
        strip.move_tab(ids[2], 0);
        assert_eq!(strip.tabs()[0].id, ids[3]);
        assert_eq!(strip.tabs()[1].id, ids[2]);
        // Novas abas abrem depois das fixadas.
        let new = strip.open_after(Tab::new(None), ids[3], true);
        assert_eq!(strip.index_of(new), Some(1));
        // Desafixar leva a aba para logo depois das fixadas restantes.
        strip.set_pinned(ids[3], false);
        assert_eq!(strip.tabs()[0].id, ids[3]);
        assert!(!strip.tabs()[0].pinned);
    }

    #[test]
    fn close_others_keeps_pinned() {
        let (mut strip, ids) = strip_with(4);
        strip.set_pinned(ids[0], true);
        let closed = strip.close_others(ids[2]);
        assert_eq!(closed, vec![ids[1], ids[3]]);
        assert_eq!(strip.len(), 2);
        assert_eq!(strip.active_id(), Some(ids[2]));
    }

    #[test]
    fn cycle_wraps_around() {
        let (mut strip, ids) = strip_with(3);
        assert_eq!(strip.cycle(-1), Some(ids[2]));
        assert_eq!(strip.cycle(1), Some(ids[0]));
        assert_eq!(strip.activate_last(), Some(ids[2]));
    }

    #[test]
    fn display_title_falls_back_to_host() {
        let mut tab = Tab::new(url("https://exemplo.com.br/a"));
        assert_eq!(tab.display_title(), "exemplo.com.br");
        tab.title = "  Página  ".into();
        assert_eq!(tab.display_title(), "Página");
        assert_eq!(Tab::new(None).display_title(), "Nova aba");
    }
}
