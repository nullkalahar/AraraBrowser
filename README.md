# Arara

Navegador escrito em Rust sobre o motor [Servo](https://servo.org): seguro,
rápido e privado por padrão. Planejamento completo em
[docs/PLANEJAMENTO.md](docs/PLANEJAMENTO.md); decisões de arquitetura em
[docs/adr/](docs/adr/README.md).

## Estado atual

Funciona hoje (macOS testado; Linux/Windows compilados no CI):

- Abas (fixar, reabrir fechada, atalhos iguais aos do Chrome), restauração de sessão após crash
- Omnibox com sugestões do histórico/favoritos (frecência) e buscadores por palavra-chave
- Interface em HTML renderizada pelo próprio Servo (ADR 0002)
- Bloqueio de rastreadores e anúncios (motor adblock-rust; EasyList + EasyPrivacy
  atualizadas em segundo plano), escudo por site, remoção de `utm_*`/`fbclid`
- Modo só-HTTPS opcional, janelas privativas, múltiplos perfis
- Páginas internas: `arara://newtab`, `history`, `bookmarks`, `settings`, `about`
- `<select>`, menus de contexto e `alert`/`confirm`/`prompt`
- Processos de conteúdo separados (um travamento de página não derruba o navegador)

Lacunas conhecidas (ver plano, seção 6): downloads, localizar na página,
DevTools, extensões, sync, gerenciador de senhas, DRM, WebRTC, sandbox por SO,
áudio/vídeo (GStreamer desligado).

## Compilar e rodar

Tudo (toolchain, caches, builds e perfis de desenvolvimento) fica dentro
deste diretório — nada é instalado no disco do sistema (ADR 0006).

```bash
source ./env.sh
cargo run -p arara-app -- https://example.com
```

Opções: `--private`, `--no-restore`, `--profile NOME`, `--single-process`,
`--screenshot arquivo.png [--screenshot-delay s]`, `--script roteiro.arara`.

Primeira instalação do Rust neste diretório:

```bash
source ./env.sh
curl -sSfLo .toolchain/rustup-init https://static.rust-lang.org/rustup/dist/aarch64-apple-darwin/rustup-init
chmod +x .toolchain/rustup-init && .toolchain/rustup-init -y --no-modify-path
```

## Testes

```bash
cargo test --workspace          # unitários
tests/e2e/run.sh ./target/debug/arara   # ponta a ponta (gera capturas em target/e2e)
```

## Empacotar (macOS)

```bash
tools/package-macos.sh          # target/package/Arara.app e Arara.dmg
```

## Estrutura

| Crate | Papel |
|-------|-------|
| `arara-app` | binário: janela, composição, entrada, delegates, `arara://` |
| `arara-engine` | única porta para o Servo |
| `arara-core` | abas, sessão, perfis, configurações, comandos |
| `arara-net` | omnibox, HTTPS-First, eTLD+1 |
| `arara-storage` | histórico e favoritos (SQLite) |
| `arara-privacy` | bloqueador e listas de filtros |

Licença: MPL-2.0.
