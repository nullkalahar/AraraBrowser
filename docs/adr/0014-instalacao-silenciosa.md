# 0014 — Instalação silenciosa das atualizações

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O atualizador (ADR 0009) já baixava e verificava o pacote, mas a instalação
dependia do usuário abrir o `.dmg` ou o `.zip`. Navegadores que competem com
o Chrome se atualizam sozinhos, sem pedir nada.

## Decisão
- **Formato:** cada plataforma gera também um `.tar.gz` com uma só pasta no
  topo, igual à instalação:
  - `Arara-<v>-macos-<arq>.app.tar.gz` com `Arara.app`;
  - `arara-<v>-linux-<arq>.tar.gz` com `bin/arara`;
  - `arara-<v>-windows-x64.tar.gz` com `arara.exe`.
  O manifesto assinado aponta para ele. `.dmg` e `.zip` continuam para a
  primeira instalação.
- **Quando:** ao fechar o navegador, se houver atualização verificada e a
  configuração "Instalar atualizações automaticamente" estiver ligada (padrão).
  `arara://about` avisa que a versão será instalada ao fechar. Binários de
  desenvolvimento (fora de um `.app` ou de `bin/`) nunca se atualizam. No
  Linux e no Windows só a instalação portátil, que traz a marca
  `.arara-portatil`, se atualiza sozinha; `.deb` (em `/usr`), Flatpak e MSIX
  ficam com o gerenciador de pacotes do sistema.
- **Como** (`arara_update::install`, modo `--apply-update` do executável):
  1. o navegador copia o próprio executável para `<perfil>/updates/` e o
     inicia em outro grupo de processos;
  2. a cópia espera o navegador terminar;
  3. extrai o pacote numa pasta ao lado da instalação. Só aceita arquivos e
     pastas comuns, sem links, caminhos absolutos ou `..`, e uma só pasta no
     topo;
  4. roda o executável novo com `--version` e confere a versão do manifesto;
  5. troca por `rename`: atual → `.antigo`, nova → atual. Se a segunda troca
     falhar, a antiga volta;
  6. apaga a pasta antiga e o pacote. Registra o resultado em
     `updates/instalacao.log`.
  Em falha, a instalação atual fica intacta e o pacote permanece para a
  próxima tentativa. No Windows, até 5 tentativas cobrem arquivos ainda
  presos por processos de conteúdo encerrando.

## Verificação
- `crates/arara-update/tests/install.rs`: extração, recusa de caminhos que
  escapam e de duas pastas no topo, troca e reversão quando a verificação
  falha, detecção da pasta instalada.
- macOS, de ponta a ponta com o `.app` real:
  - a cópia do instalador esperou o processo indicado e trocou o pacote (a
    marca da versão antiga sumiu, `codesign --verify --strict` passou);
  - com a versão errada, recusou e manteve a instalação.

- Fluxo completo, com o `.app` instalado: manifesto assinado servido pelo
  `arara-collector` em `127.0.0.1`, pacote "0.2.0" baixado e verificado,
  `arara://about` mostrando "será instalada quando você fechar o Arara", e a
  versão 0.2.0 instalada depois do fechamento. Para isso o atualizador aceita
  HTTP só para `127.0.0.1`/`localhost`; assinatura e SHA-256 valem igual.

## Falta
- Com Developer ID e notarização, conferir a assinatura do `.app` novo
  (`codesign --verify` / `SecStaticCodeCheckValidity`) antes da troca.
