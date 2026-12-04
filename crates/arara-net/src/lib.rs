//! Regras de rede do lado do navegador (não do motor):
//! - interpretar o que o usuário digita na omnibox ([`omnibox`]);
//! - HTTPS-First ([`https_first`]);
//! - chave de site (eTLD+1) usada no isolamento por site e no bloqueador ([`site`]).

pub mod https_first;
pub mod omnibox;
pub mod site;

pub use omnibox::{OmniboxInput, SearchEngine, classify};
pub use site::{registrable_domain, same_site};
