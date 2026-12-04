# 0006 — Toolchain e caches no volume do projeto

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O disco do sistema da máquina de desenvolvimento tem pouco espaço livre; o
projeto fica num SSD externo (`/Volumes/S_NAS`). Compilar o Servo gera vários GB.

## Decisão
`source ./env.sh` define `RUSTUP_HOME`, `CARGO_HOME`, `CARGO_TARGET_DIR`,
`TMPDIR`, caches e `ARARA_PROFILE_DIR` dentro do projeto (`.toolchain/`,
`target/`). O Rust foi instalado com `rustup-init --no-modify-path`, sem tocar
no perfil do shell nem em `~`. Nada é instalado via Homebrew.

## Consequências
- Sempre rodar `source ./env.sh` antes de `cargo`.
- `.toolchain/` e `target/` estão no `.gitignore`.
