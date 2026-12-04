# 0001 — Servo como crate, acessado só pelo `arara-engine`

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O Servo publica a API de embedding como o crate `servo` (0.8.0 em dez/2026).
O plano exige acompanhar o upstream de perto e, no futuro, manter um fork com
patches próprios.

## Decisão
- Dependemos do crate `servo` com versão fixa (`=0.8.0`) e features explícitas.
- Só o crate `arara-engine` depende do `servo`; ele reexporta a API (`pub use servo::*`).
- O `arara-app` importa o `arara-engine` com o nome `servo`, então o código
  lê naturalmente, mas trocar a versão ou apontar para um fork muda um só lugar.
- Mídia via GStreamer fica desligada por enquanto (exigiria bibliotecas de
  sistema fora do volume do projeto); será um processo utilitário próprio.

## Consequências
- Atualizar o Servo = mudar `Cargo.toml` + corrigir o `arara-engine`/`arara-app`.
- Quando precisarmos de patches, `[patch.crates-io]` aponta para o fork em
  `third_party/servo`, sem tocar no resto do código.
