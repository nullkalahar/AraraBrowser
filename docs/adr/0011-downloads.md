# 0011 — Downloads feitos pelo navegador

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O Servo 0.8 não baixa arquivos: toda navegação vira documento, e o atributo
`download` é um TODO no motor. O interceptador de requisições
(`load_web_resource`) roda antes de o motor anexar cookies e antes da resposta,
então não dá para saber pelo `Content-Type` que a navegação é um download.

## Decisão
- **Detecção**, na navegação de topo, depois do AraraShield:
  - endereço com extensão de arquivo (`.zip`, `.dmg`, `.exe`, `.pdf`, documentos
    de escritório, pacotes de SO; lista em `arara-download`);
  - links `<a download>`: um script injetado em cada página ao terminar de
    carregar (`ui/download.js`) troca o clique por `arara://downloads/start`.
    `blob:` é lido na própria página e enviado como `data:` (até 50 MB).
- A navegação é respondida com **204**, que termina sem trocar a página.
- O crate `arara-download` baixa em segundo plano com `ureq`, enviando os
  **cookies do site** (`site_data_manager().cookies_for_url`), o Referer e o
  User-Agent do motor. Nome: página > `Content-Disposition` (`filename*`
  primeiro) > endereço; sanitizado (sem caminhos, nomes reservados do Windows,
  arquivos ocultos) e único (`nome (1).ext`).
- Grava em `<nome>.part` e renomeia ao terminar; cancelado ou com erro, apaga.
- Marca de origem: `com.apple.quarantine` no macOS e Mark of the Web
  (`Zone.Identifier`, zona 3) no Windows, para o SO avisar antes de abrir.
- Interface: botão na barra (aparece com o primeiro download, anel de
  progresso), `arara://downloads` (progresso, cancelar, mostrar na pasta, abrir
  pasta, limpar lista; ações exigem o token da UI), item no menu e Cmd/Ctrl+Shift+J.
- Pasta: configuração `download_dir` ou a pasta padrão do sistema;
  `--download-dir` para testes.

## Limitações
- Download que não tem extensão nem `download` (ex.: `/baixar?id=1` com
  `Content-Disposition: attachment`) ainda abre como página. Resolver exige
  que o motor exponha os cabeçalhos da resposta antes de renderizar (patch no
  Servo) ou uma requisição HEAD prévia, que dobraria o custo de toda navegação.
- Downloads com POST (formulários) não são tratados.
- A lista vale para a sessão; não há histórico persistente nem retomada.

## Verificação
- `crates/arara-download/tests/manager.rs`: servidor HTTP local; nome por
  `Content-Disposition`, cookies e Referer enviados, nome único, erro 404 sem
  arquivo, `data:`, cancelamento sem `.part` sobrando.
- E2E `tests/e2e/downloads.arara` (em `run.sh`): extensão, `<a download>` HTTP,
  `data:` e `blob:` baixam com o nome certo e a página não muda.
