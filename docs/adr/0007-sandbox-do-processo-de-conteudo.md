# 0007 — Sandbox do processo de conteúdo (macOS, estágio 1)

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O ADR 0004 deixou o isolamento de processos sem sandbox do SO. No Arara, rede,
disco, GPU e fontes ficam no processo do navegador. O processo de conteúdo só
executa HTML/CSS/JS e fala por IPC.

## Decisão
- Novo crate `arara-sandbox`, o único fora do `arara-engine` com `unsafe` (FFI).
- No macOS, `sandbox_init` (Seatbelt) com um perfil que nega rede
  (saída, entrada e bind), escrita em disco (exceto `/dev/null`), `exec` e `fork`.
- O ramo `--content-process` entra na sandbox **antes** de qualquer outra
  inicialização. Se o SO recusar o perfil, o processo termina (fail closed).
  Em plataformas sem implementação, segue sem sandbox e registra um aviso.
- O estágio 1 usa `allow default` com negações explícitas. O estágio 2 passa
  para `deny default` com uma lista de permissões, depois de mapear os
  serviços Mach que o Servo usa.

## Consequências
- Um exploit no motor JS não abre sockets, não grava arquivos e não lança
  processos. O teste `crates/arara-sandbox/tests/content_sandbox.rs` verifica isso.
- Verificado: UOL carrega com três processos de conteúdo sob a sandbox.
- Ainda falta: estágio 2 no macOS, seccomp-bpf + namespaces no Linux e
  AppContainer no Windows.
