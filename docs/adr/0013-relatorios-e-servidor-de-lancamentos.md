# 0013 — Envio de relatórios de travamento e servidor de lançamentos

**Data:** 04/12/2026 · **Estado:** aceito · Complementa os ADRs 0009 (atualizador) e o crash reporting local

## Contexto
Os relatórios de travamento ficavam só no computador (`<perfil>/crashes`). O
atualizador (ADR 0009) já verificava manifestos assinados, mas faltava onde
publicá-los e onde receber relatórios.

## Decisão
**No navegador**
- Envio só com **consentimento explícito**: configuração `crash_upload`,
  desligada por padrão, em Configurações › Privacidade, com o texto do que é
  enviado. A janela privativa não grava nem envia relatórios.
- O que vai: motivo, backtrace, versão, SO, arquitetura e endereço da página
  sem parâmetros (já era assim no disco). Antes do envio, caminhos da pasta
  pessoal viram `~` (`/Users/<nome>`, `/home/<nome>`, `C:\Users\<nome>`), para o
  nome de usuário não sair da máquina.
- Cada relatório é enviado uma vez (marca `.sent` ao lado), no máximo 10 por
  abertura, só por HTTPS (HTTP apenas para `127.0.0.1`/`localhost`, testes).
  Um erro interrompe a rodada e nada é marcado; tenta de novo na próxima abertura.
- Endereço: `ARARA_CRASH_URL` ou `RELEASE_CRASH_URL` (vazio até o servidor
  existir); sem endereço, a página `arara://crashes` diz que fica tudo local.

**Servidor (`arara-collector`)**
- `POST /v1/crash`: até 256 KB, validado contra `CrashReport` e regravado a
  partir do tipo (campos desconhecidos não chegam ao disco). Gravado em
  `<dados>/crashes/<AAAA-MM-DD>/`. O IP não é gravado; fica só na memória
  para limitar a 30 envios por hora.
- `GET /updates/<arquivo>`: manifestos e pacotes gerados por
  `arara-update-tool`. O servidor não precisa ser confiável: o navegador
  verifica a assinatura Ed25519 e o SHA-256. Manifesto `no-cache`, pacotes
  imutáveis (nome por versão).
- TLS e domínio ficam com um proxy reverso na frente.

## Verificação
- `arara-core`: envio único, limite por rodada, erro sem marcar, caminhos
  pessoais removidos, `.sent` apagado junto com o relatório.
- `arara-collector/tests/server.rs`: válido (202, campo extra descartado),
  inválido (400), grande demais (413), atualização servida, travessia de
  caminho recusada, limite de taxa (429).

## Falta
- Implantar o servidor (domínio, TLS, armazenamento) e preencher
  `RELEASE_CRASH_URL` e `RELEASE_MANIFEST_URL`.
- Chave de assinatura de produção guardada offline (hoje há só a chave de
  desenvolvimento).
- Minidumps nativos (hoje só panics do Rust e travamentos de processo de
  conteúdo informados pelo Servo).

## Adendo (05/12/2026): atrás do Caddy
- Atrás de um proxy reverso todas as conexões chegam de `127.0.0.1`, e o
  limite de 30 relatórios por hora valeria para todos os usuários juntos.
  Com `--behind-proxy`, o IP do limite vem da última entrada do
  `X-Forwarded-For`, aceito só em conexões da própria máquina. Uma conexão
  de fora não consegue escolher o próprio IP.
- Teto diário para todos os remetentes (`--max-per-day`, padrão 5000; acima
  disso, 503) para o disco não encher com muitos IPs diferentes.
