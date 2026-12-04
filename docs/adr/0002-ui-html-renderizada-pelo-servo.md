# 0002 — Interface em HTML renderizada pelo próprio Servo

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
Opções avaliadas no plano: UI nativa por SO, toolkit Rust (egui/Slint/Iced) ou
UI web renderizada pelo próprio motor (modelo do Firefox).

## Decisão
A barra de abas e a omnibox são uma página HTML (`arara://ui/toolbar.html`)
renderizada por uma webview do Servo. Cada webview pinta num
`OffscreenRenderingContext`; o `Browser` compõe UI e aba ativa na superfície
da janela com `render_to_parent_callback` (blit OpenGL). A UI é desenhada por
último, então a lista de sugestões aparece sobre o conteúdo: a UI pede mais
altura (`ui-height`) enquanto a lista está aberta.

## Consequências
- Dogfooding: qualquer defeito do motor aparece primeiro na nossa própria UI.
- Uma única UI para macOS, Windows e Linux; temas são CSS.
- Custo: a UI consome uma webview (memória) e depende do motor estar saudável.
  Menus nativos (menu da aplicação, menus de contexto) continuam nativos.
