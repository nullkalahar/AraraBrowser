# 0009 — Atualizador assinado (Ed25519)

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
Um navegador sem atualização automática acumula falhas de segurança. O canal
de atualização é também o alvo mais valioso para um atacante: quem controla o
manifesto controla o que roda em todos os computadores.

## Decisão
- Crate `arara-update`:
  - O manifesto JSON é assinado com Ed25519 (`manifest.json.sig`).
  - As chaves públicas aceitas estão embutidas no binário (`release-key.pub`).
  - A assinatura é conferida antes de qualquer interpretação do manifesto.
- O manifesto só vale se:
  - o canal for o do navegador;
  - o prazo `expires` não tiver passado, contra ataques de congelamento;
  - a versão for maior que a atual, contra downgrade.
- O pacote é baixado só por HTTPS, com teto de tamanho, e precisa bater
  tamanho e SHA-256 do manifesto. Só então vai para `<perfil>/updates/`.
- A instalação é oferecida em `arara://about` e abre o pacote no instalador do
  sistema. A troca silenciosa do .app fica para quando houver assinatura
  Developer ID e notarização.
- O `arara-update-tool` gera chaves, monta manifestos (calcula tamanho e
  SHA-256), assina e verifica.
- A chave atual é **de desenvolvimento**. A privada está em `.toolchain/keys/`,
  fora do git. Para produção:
  - gere a chave num computador sem rede ou num HSM;
  - troque `release-key.pub`;
  - mantenha a chave antiga na lista durante a transição.
- Sem servidor de lançamentos ainda: `RELEASE_MANIFEST_URL` é `None`.
  `ARARA_UPDATE_URL` permite testar com qualquer endereço.

## Consequências
- Um servidor ou CDN comprometido não consegue distribuir binários nem
  fazer downgrade sem a chave privada.
- Falta: servidor de lançamentos, assinatura de código da plataforma
  (Developer ID/Authenticode) e instalação silenciosa com rollback.
