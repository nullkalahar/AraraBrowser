# 0020 — Catálogo de textos (pt-BR e inglês)

**Data:** 05/12/2026 · **Estado:** aceito

## Contexto
A interface era só em pt-BR, com os textos espalhados pelo HTML da barra e
pelas páginas `arara://`. A beta pública vai para fora do Brasil também.

## Decisão
- Um catálogo em Rust (`crates/arara-app/src/i18n.rs`): uma tabela
  `(chave, pt-BR, inglês)`, sem formato externo nem crate de i18n. Textos com
  valores usam `{0}`, `{1}`… (`tf`).
- Idioma: `Settings::language` (`pt-BR`, `en`) ou, vazio, o idioma do sistema
  pelo `sys-locale` (já no grafo pelo Servo). Português → pt-BR; qualquer
  outro idioma → inglês.
- Páginas internas usam `t("chave")` e mudam na hora ao trocar o idioma em
  Configurações. A barra e os pop-ups (`ui/*.html`) têm marcadores
  `{{t:chave}}` (texto escapado para HTML) e `{{j:chave}}` (literal JSON para
  scripts), trocados ao servir a página; mudam ao reiniciar.
- O idioma é global do processo; nos testes, por thread.
- Fica de fora: textos do motor (mensagens de erro do Servo), o `display_title`
  de aba sem página no `arara-core` e detalhes do inspetor (contagem de nós).
  O `docs/PRIVACIDADE.md` tem uma versão em inglês (`docs/PRIVACY.md`).

## Verificação
Testes: chaves únicas, os dois idiomas com os mesmos marcadores e links,
todo marcador da barra e dos pop-ups existe no catálogo, páginas renderizadas
nos dois idiomas. Uma chave ausente dispara `debug_assert` em debug.
