# 0004 — Multiprocesso ligado por padrão

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O plano pede isolamento por site. O Servo 0.8 tem modo multiprocesso: o
constellation relança o executável com `--content-process <token>`.

## Decisão
- `Opts::multiprocess = true` por padrão; `--single-process` desliga (depuração, CI).
- O `main` trata `--content-process` antes de qualquer outra inicialização.
- Sandbox do Servo (`gaol`) não está disponível em aarch64 nem no Windows na
  versão 0.8. Sandbox por SO é trabalho nosso (ver plano, seção 3): Seatbelt
  no macOS, AppContainer no Windows, seccomp-bpf + namespaces no Linux.

## Consequências
- Um travamento do motor em uma página derruba só o processo de conteúdo
  (observado: panic em `fontfaceset.rs` no UOL não derrubou o navegador).
- Ainda falta: um processo por site (eTLD+1) garantido e sandbox em todas as plataformas.
