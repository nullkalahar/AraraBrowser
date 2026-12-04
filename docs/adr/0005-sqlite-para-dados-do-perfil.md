# 0005 — SQLite para histórico e favoritos

**Data:** 04/12/2026 · **Estado:** aceito

## Decisão
Um arquivo SQLite por perfil (`history.sqlite`), modo WAL, migrações
versionadas por `PRAGMA user_version` (nunca editar uma migração publicada).
Sugestões ranqueadas por frecência (frequência × recência, visitas digitadas
valem o dobro, favoritos têm bônus). Usamos a mesma versão do `rusqlite` que o
Servo (0.38) porque `libsqlite3-sys` só permite uma cópia por binário.

## Consequências
- O handler de `arara://` abre uma segunda conexão (leitura) ao mesmo banco;
  o WAL permite isso sem bloquear a thread principal.
- Janelas privativas usam banco em memória.
