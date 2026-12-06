# Registros de decisão de arquitetura (ADRs)

Cada decisão importante e difícil de reverter ganha um arquivo numerado.
Um ADR aceito não é editado: se a decisão mudar, escreva outro que o substitua.

| Nº | Decisão | Estado |
|----|---------|--------|
| [0001](0001-servo-via-arara-engine.md) | Servo como crate, acessado só pelo `arara-engine` | Aceito |
| [0002](0002-ui-html-renderizada-pelo-servo.md) | Interface em HTML renderizada pelo próprio Servo | Aceito |
| [0003](0003-canal-ui-nucleo-arara-scheme.md) | Canal UI → núcleo pelo esquema `arara://` com token | Aceito |
| [0004](0004-multiprocesso-por-padrao.md) | Multiprocesso ligado por padrão | Aceito |
| [0005](0005-sqlite-para-dados-do-perfil.md) | SQLite para histórico e favoritos | Aceito |
| [0006](0006-ambiente-no-volume-do-projeto.md) | Toolchain e caches no volume do projeto | Aceito |
| [0007](0007-sandbox-do-processo-de-conteudo.md) | Sandbox Seatbelt no processo de conteúdo | Aceito |
| [0008](0008-ararashield-no-navegador.md) | AraraShield integrado (domínios por categoria, SafeSearch) | Aceito |
| [0009](0009-atualizador-assinado.md) | Atualizador com manifesto assinado (Ed25519) | Aceito |
| [0010](0010-sandbox-estagio-2.md) | Sandbox estágio 2 (macOS, Linux, Windows) | Aceito |
| [0011](0011-downloads.md) | Downloads feitos pelo navegador | Aceito |
| [0012](0012-compatibilidade-tranco-e-wpt.md) | Compatibilidade: Tranco top 1.000 e WPT | Aceito |
| [0013](0013-relatorios-e-servidor-de-lancamentos.md) | Envio de relatórios e servidor de lançamentos | Aceito |
| [0014](0014-instalacao-silenciosa.md) | Instalação silenciosa das atualizações | Aceito |
| [0015](0015-webdriver.md) | WebDriver para automação | Aceito |
| [0016](0016-inspetor-embutido.md) | Inspetor embutido (F12) | Aceito |
| [0017](0017-fluxo-de-lancamento.md) | Fluxo de lançamento da beta | Aceito |
| [0018](0018-isolamento-das-paginas-internas.md) | Isolamento das páginas internas | Aceito |
| [0019](0019-navegador-padrao-e-instancia-unica.md) | Navegador padrão e instância única por perfil | Aceito |
| [0020](0020-catalogo-de-textos.md) | Catálogo de textos pt-BR e inglês | Aceito |
| [0021](0021-primeira-execucao-e-importacao.md) | Primeira execução e importação de favoritos | Aceito |
| [0022](0022-licencas-privacidade-e-relatorio-de-site.md) | Licenças, privacidade e relatório "Site não funciona" | Aceito |
| [0023](0023-audio-e-video-gstreamer.md) | Áudio e vídeo pelo GStreamer | Aceito |
| [0024](0024-media-source-extensions.md) | Media Source Extensions (e por que não há DRM) | Aceito |
