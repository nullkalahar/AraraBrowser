# 0008 — AraraShield integrado ao navegador

**Data:** 04/12/2026 · **Estado:** aceito

## Contexto
O AraraShield (app Android em `AraraVPN-Apps/ararashield_app`) bloqueia por
DNS anúncios, rastreadores, apostas e conteúdo adulto, com listas do usuário
e SafeSearch. No navegador, já tínhamos o motor `adblock` (sintaxe EasyList),
que trabalha por URL e não tem categorias.

## Decisão
- Novo crate `arara-shield`: porte em Rust do `FilterEngine.kt`, com
  casamento por sufixo, quatro categorias e listas de permitidos e bloqueados.
- Corrigimos limitações conhecidas do app:
  - A categoria vem da lista de origem, e não de trechos do nome.
  - Cada domínio guarda uma máscara com todas as suas categorias.
  - A heurística adulta casa só rótulos inteiros.
  - O SafeSearch reescreve a URL da busca, sem falsificar DNS.
- O `Shield` do `arara-privacy` consulta o AraraShield primeiro e o `adblock` depois:
  - Sub-recursos de domínios bloqueados são cancelados.
  - Documentos de topo bloqueados viram `arara://blocked`. A checagem fica em
    `load_web_resource`, que vê toda carga: omnibox, links e redirecionamentos
    do servidor.
- Apostas, adulto e a lista do usuário são filtros de conteúdo: valem mesmo com
  o bloqueador de anúncios desligado no site. A página de bloqueio não oferece
  "permitir" para apostas e adulto; isso só muda nas configurações.
- As listas não vêm no binário. São baixadas para `<perfil>/shield-lists/` das
  mesmas fontes do app (StevenBlack, Peter Lowe, Turtlecute) e das alternativas
  de apostas e adulto do StevenBlack. O prefixo do arquivo define a categoria.
  Um núcleo de regras fixas do app funciona offline.

## Consequências
- Cerca de 163 mil domínios em memória. A busca é por sufixo em `HashMap`.
- O app Android continua independente. Unificar as listas (e servir as do
  brain) fica para depois.
- O DNS do Servo ainda usa o resolvedor do sistema. DoH próprio (como no app)
  exige trabalho no `net` do Servo.
- O modo restrito do YouTube não é aplicado: ele depende de cabeçalho ou de
  DNS, e não da URL.
