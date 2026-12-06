# Arara Browser — Planejamento de Produto e Engenharia

> Navegador desktop escrito em Rust, construído sobre o motor **Servo**, com foco em segurança, desempenho e privacidade, para competir com o Chrome.
> Documento vivo — versão 1.0, 04/12/2026.

---

## 0. Premissas honestas (leia antes de tudo)

"Não é MVP, é produto real" está certo como meta, mas define **o padrão de qualidade de cada release**, não que tudo saia de uma vez. Nenhum navegador sério nasce pronto: Chrome, Firefox, Brave, Arc e Ladybird passaram por canais Nightly → Beta → Stable. O plano abaixo segue isso, com critérios de saída objetivos em cada fase.

Ordem de grandeza para competir de verdade:

| Item | Realidade |
|---|---|
| Equipe do Chrome | milhares de engenheiros |
| Equipe mínima viável para um navegador com motor próprio | ~40–60 pessoas no início, 100+ na GA |
| Prazo realista até uma 1.0 Stable de qualidade | 3 a 4 anos |
| Maior risco técnico | compatibilidade web do Servo (sites que "quebram") |
| Maior risco de negócio | DRM (Widevine), distribuição e receita (acordo de busca) |

A vantagem competitiva real não é "ser igual ao Chrome": é **ser mais seguro (memória segura em Rust), mais leve e mais privado**, com compatibilidade suficiente para o usuário nunca sentir falta do Chrome.

---

## 1. Visão de produto

**Público inicial:** usuários técnicos e preocupados com privacidade (desktop: macOS, Windows, Linux). Mobile (Android/iOS) fica para depois da 1.0 desktop — no iOS a Apple só permite motor próprio em mercados específicos (UE).

**Diferenciais:**
1. **Segurança por construção** — motor e camada do navegador em Rust; isolamento por site; sandbox rígida.
2. **Privacidade padrão** — bloqueio de rastreadores e anúncios nativo, sem telemetria sem consentimento, sync com criptografia ponta a ponta.
3. **Desempenho** — inicialização rápida, baixo consumo de memória por aba, economia de bateria.
4. **Extensões sem amarras** — WebExtensions MV3 **com** suporte ao `webRequest` bloqueante (que o Chrome removeu), atraindo usuários de bloqueadores.
5. **IA local opcional** — tradução e resumo rodando no dispositivo.

**Metas mensuráveis da 1.0 (comparadas ao Chrome Stable da mesma época):**

| Métrica | Meta |
|---|---|
| Top 1.000 sites (Tranco) funcionando sem quebra visível | ≥ 98% |
| Web Platform Tests (subconjunto Interop) | ≥ 90% |
| Speedometer 3 | ≥ 85% do Chrome |
| JetStream / MotionMark | ≥ 80% do Chrome |
| Inicialização a frio | ≤ Chrome |
| Memória com 20 abas típicas | ≤ 80% do Chrome |
| Crash-free sessions | ≥ 99,8% |
| Tempo para corrigir vulnerabilidade crítica (patch em Stable) | ≤ 72 h |

---

## 2. Arquitetura

### 2.1 Visão geral (multiprocesso, estilo Chrome)

```
┌──────────────────────────────────────────────────────────┐
│ Processo do Navegador (privilegiado, Rust)               │
│  UI (shell) · abas · perfis · navegação · downloads      │
│  storage · sync · extensões · políticas · atualizador    │
└──────┬──────────────┬──────────────┬─────────────┬───────┘
       │ IPC          │ IPC          │ IPC         │ IPC
┌──────▼──────┐ ┌─────▼──────┐ ┌─────▼─────┐ ┌─────▼──────┐
│ Renderer    │ │ Renderer   │ │ GPU       │ │ Rede       │
│ (1 por site,│ │ ...        │ │ WebRender │ │ HTTP/1-2-3 │
│ sandbox)    │ │            │ │ wgpu      │ │ TLS, cache │
│ Servo +     │ │            │ └───────────┘ └────────────┘
│ SpiderMonkey│ │            │   + processos utilitários
└─────────────┘ └────────────┘   (mídia, áudio, PDF, IA)
```

- **Isolamento por site (Site Isolation)** desde o início: cada site (eTLD+1) em seu processo renderer. Servo já tem modo multiprocesso (`ipc-channel`), mas é imaturo — será um dos maiores investimentos.
- **Sandbox por SO:** macOS Seatbelt; Windows AppContainer + restricted tokens + Win32k lockdown; Linux seccomp-bpf + namespaces.
- **Processo de rede separado** e **processo de GPU separado** (falhas de driver não derrubam o navegador).

### 2.2 Componentes do motor (herdados do Servo)

| Camada | Tecnologia | Estado / trabalho necessário |
|---|---|---|
| Embedding | crate `servo` (API de embedding) | fixar versão, contribuir upstream |
| JavaScript | SpiderMonkey (`mozjs`) | acompanhar patches de segurança do Firefox ESR com SLA |
| Layout | Layout 2020 do Servo | maior fonte de gaps de compatibilidade |
| CSS | Stylo (compartilhado com Firefox) | maduro |
| Render | WebRender + wgpu | bom; otimizar memória |
| Rede | hyper + rustls | adicionar HTTP/3 (quinn/h3), ECH |
| Mídia | GStreamer (ADR 0023) | mínimo empacotado no macOS/Windows, do sistema no Linux; codecs via SO (H.264/HEVC licenciados) antes da beta pública |
| Acessibilidade | AccessKit | integração ainda em andamento no Servo |

**Estratégia com o Servo:** manter um **fork com rebase contínuo** (semanal) e **contribuir upstream tudo que for possível**. Fork divergente é dívida técnica que mata projetos de navegador.

### 2.3 Workspace Cargo proposto

```
AraraBrowser/
├── Cargo.toml                  (workspace)
├── crates/
│   ├── arara-app/              binário principal, bootstrap por plataforma
│   ├── arara-shell/            UI do navegador (abas, omnibox, menus)
│   ├── arara-core/             modelo de abas, navegação, sessões, perfis
│   ├── arara-engine/           adaptador sobre o Servo (única porta para o motor)
│   ├── arara-ipc/              protocolo entre processos (tipado, versionado)
│   ├── arara-sandbox/          sandbox por SO
│   ├── arara-net/              políticas de rede, DoH, proxy, HSTS, CT
│   ├── arara-storage/          histórico, favoritos, cookies, cache (SQLite)
│   ├── arara-privacy/          bloqueio de conteúdo (adblock-rust), anti-fingerprint
│   ├── arara-safebrowsing/     proteção contra phishing/malware
│   ├── arara-passwords/        cofre de senhas, passkeys, autofill
│   ├── arara-sync/             sync com criptografia E2E
│   ├── arara-extensions/       WebExtensions (MV3 + webRequest bloqueante)
│   ├── arara-devtools/         DevTools + WebDriver BiDi / CDP
│   ├── arara-updater/          atualização assinada (TUF), delta updates
│   ├── arara-crash/            minidumps + symbolication
│   ├── arara-policy/           políticas corporativas (GPO, MDM, JSON)
│   └── arara-ai/               tradução/resumo locais (opcional)
├── ui/                         interface (HTML/CSS/TS renderizada pelo próprio Servo)
├── third_party/servo/          fork do Servo (submodule)
├── tests/                      testes de compat, WPT, e2e
└── tools/                      build, release, fuzzing, benchmarks
```

### 2.4 Decisão: como construir a interface

| Opção | Prós | Contras |
|---|---|---|
| **UI em HTML/CSS renderizada pelo próprio Servo** (recomendada) | dogfooding força qualidade do motor; iteração rápida; tema único nas 3 plataformas | precisa de canal privilegiado seguro entre UI e núcleo |
| UI nativa por SO (AppKit / WinUI / GTK) | aparência nativa perfeita | 3 bases de código de UI |
| Toolkit Rust (Slint, egui, Iced) | tudo em Rust | nenhum está provado em produto do porte de um navegador |

Recomendação: UI web renderizada pelo Servo num processo privilegiado isolado, com janela/menus/notificações nativos via `winit` + bindings de plataforma. É o modelo do Firefox e força o motor a ser bom.

---

## 3. Segurança (programa contínuo, não fase)

1. **Memória segura:** Rust em todo código novo; `unsafe` só em módulos auditados (`cargo-geiger`, revisão obrigatória por 2 pessoas).
2. **Isolamento:** Site Isolation, sandbox por SO, CORB/ORB, COOP/COEP, mitigações Spectre.
3. **Cadeia de suprimentos:** `cargo-deny`, `cargo-vet`, `cargo-audit`, SBOM (CycloneDX), builds reproduzíveis, dependências espelhadas.
4. **Fuzzing contínuo:** `cargo-fuzz`, OSS-Fuzz, Fuzzilli (JS), Domato (DOM), fuzzing do IPC (alvo nº1 de fuga de sandbox).
5. **Rede/TLS:** rustls + `rustls-platform-verifier`, Certificate Transparency, HSTS preload, HTTPS-First, DoH/ECH.
6. **Proteção ao usuário:** Safe Browsing (licenciar Google Safe Browsing ou parceiro), avisos de download, isolamento de PDFs.
7. **Atualizações:** assinadas (TUF), delta, silenciosas; SpiderMonkey sincronizado com patches do Firefox em ≤ 72 h.
8. **Programa de bug bounty** público a partir do Beta; auditorias externas antes do Beta e da GA.
9. **Equipe de resposta a incidentes** com plantão e processo de divulgação coordenada.

---

## 4. Desempenho

- **Infra de benchmark contínuo** em hardware dedicado (Mac M-series, Windows x64/ARM, Linux): Speedometer 3, JetStream, MotionMark, tempo de inicialização, memória, bateria. Regressão > 2% bloqueia merge.
- **Técnicas:** descarte/congelamento de abas inativas, compartilhamento de processos sob pressão de memória, cache de bytecode JS, pré-conexão/prefetch especulativo, layout paralelo (ponto forte do Servo), PGO + LTO nos builds de release, alocador otimizado (mimalloc).
- **Telemetria de desempenho** opt-in e anonimizada para ver o mundo real.

---

## 5. Compatibilidade web (o maior risco)

- **Painel de compatibilidade:** top 1.000 / 10.000 sites (Tranco) carregados diariamente, comparando screenshot e erros com o Chrome.
- **WPT** rodando no CI; meta de % por área (layout, DOM, fetch, mídia).
- **Equipe dedicada de "web compat"** triando sites quebrados reportados pelos usuários (botão "site quebrado" no navegador).
- **Prioridades de gaps conhecidos do Servo** a fechar: WebRTC, WebAuthn/passkeys, Service Workers completos, IndexedDB robusto, Web Workers/SharedArrayBuffer, impressão, formulários avançados, `contenteditable` (Google Docs, Notion), WebGPU, Web Audio completo, EME/DRM.
- **User-Agent:** reportar UA compatível com Chrome em sites com sniffing problemático (lista de intervenções, como o Firefox faz).
- **Plano B (decisão consciente):** se na Fase 3 a compat ficar abaixo de 95% no top 1.000, avaliar um modo de compatibilidade por site usando o WebView do sistema. Não é o plano, é a rede de segurança.

---

## 6. Recursos para paridade com o Chrome

**Essenciais para a 1.0:**
- Abas (grupos, fixar, silenciar, arrastar entre janelas), janelas, privativo, múltiplos perfis
- Omnibox com sugestões, mecanismos de busca configuráveis
- Histórico, favoritos, downloads, restauração de sessão após crash
- Importação de Chrome/Firefox/Safari/Edge (favoritos, senhas, histórico, cookies)
- Gerenciador de senhas + passkeys (WebAuthn) + autofill de endereço/cartão
- Sync E2E (favoritos, senhas, abas, histórico, configurações)
- Extensões WebExtensions (compatível com a Chrome Web Store via instalação de `.crx` + loja própria)
- DevTools (inspetor, console, rede, performance) + WebDriver BiDi (Playwright/Selenium funcionando)
- Visualizador de PDF (pdf.js), modo leitura, impressão, salvar página
- Bloqueador de anúncios/rastreadores nativo
- Tradução local
- Acessibilidade completa (leitores de tela nas 3 plataformas) — requisito legal em vários mercados
- Internacionalização (pt-BR, en, es primeiro)
- Políticas corporativas (GPO, MDM, configuração por JSON)
- Notificações, permissões por site, picture-in-picture, compartilhamento de tela

**DRM (Widevine):** sem ele, Netflix/Disney+/Spotify web não funcionam. Requer acordo de licenciamento com o Google — iniciar a negociação **no mês 1**, pois pode levar muito tempo ou ser negado. Alternativa parcial: PlayReady no Windows, FairPlay não está disponível para terceiros.

---

## 7. Roadmap por fases

Cada fase tem **critério de saída**; não se avança sem cumpri-lo.

### Fase 0 — Fundação (meses 0–3)
- Toolchain, workspace Cargo, fork do Servo como submodule, CI (Linux/macOS/Windows), cache de build distribuído (sccache)
- `arara-engine` embutindo o Servo: abrir uma janela e navegar
- Infra: WPT no CI, painel de compat top-1.000, bancada de benchmarks
- Decisões registradas (ADRs): UI, IPC, formato de storage, estratégia de fork
- Início das negociações: Widevine, Safe Browsing, parceiro de busca
- **Saída:** build reproduzível nas 3 plataformas; navega no top-100 com relatório automático de quebras.

### Fase 1 — Núcleo do navegador (meses 3–12)
- Arquitetura multiprocesso com Site Isolation e sandbox nos 3 SOs
- Shell: abas, janelas, omnibox, histórico, favoritos, downloads, sessões, perfis
- Storage robusto, atualizador assinado, crash reporting
- Canal **Nightly** interno (dogfooding diário pela própria equipe)
- **Saída:** equipe usa o Arara como navegador principal ≥ 1 semana; zero fugas de sandbox conhecidas.

### Fase 2 — Compatibilidade e desempenho (meses 6–24, em paralelo)
- Fechar gaps do Servo (lista da seção 5), upstream sempre que possível
- WebRTC, Service Workers, WebAuthn, mídia/codecs, `contenteditable`
- Otimização: memória por aba, inicialização, Speedometer
- **Saída:** ≥ 95% do top-1.000 sem quebras; Speedometer ≥ 70% do Chrome.

### Fase 3 — Paridade de recursos (meses 12–30)
- Senhas/passkeys, sync E2E, extensões, DevTools, importação, PDF, tradução, políticas corporativas, acessibilidade
- Canal **Nightly público** + **Beta fechado** (milhares de usuários)
- Auditoria de segurança externa #1; bug bounty aberto
- **Saída:** todos os itens "essenciais" da seção 6 entregues; crash-free ≥ 99,5%.

### Fase 4 — Beta público (meses 24–36)
- Canais Nightly / Beta / Stable com trem de releases a cada 4 semanas
- Programa de feedback, botão "site quebrado", localização completa
- Conformidade: LGPD, GDPR, DMA (tela de escolha de navegador na UE), acessibilidade
- Auditoria de segurança externa #2
- **Saída:** métricas da seção 1 atingidas por 2 releases seguidas.

### Fase 5 — 1.0 Stable / GA (meses 30–42)
- Lançamento público, site, distribuição (download direto, Microsoft Store, Homebrew, Flatpak/Snap)
- Suporte, documentação, programa corporativo
- Depois: Android (GeckoView-like via Servo), versão iOS para UE.

---

## 8. Equipe (dimensionamento na GA)

| Área | Pessoas |
|---|---|
| Motor (Servo: layout, DOM, JS, mídia, rede) | 30–40 |
| Navegador/shell e UI | 12–15 |
| Segurança (sandbox, fuzzing, resposta a incidentes) | 8–10 |
| Compatibilidade web | 6–8 |
| Desempenho | 5–6 |
| Infra (CI, build, release, updater) | 6–8 |
| Extensões, sync, senhas | 8–10 |
| Design de produto / UX | 4–5 |
| QA e acessibilidade | 6–8 |
| Produto, parcerias, jurídico, suporte | 8–10 |

Contratar cedo pessoas com experiência em Servo, Gecko ou Chromium — o conhecimento de motor é o gargalo.

---

## 9. Negócio

- **Receita:** acordo de mecanismo de busca padrão (principal fonte de todos os navegadores independentes), plano pago opcional (VPN, sync estendido, recursos premium), oferta corporativa (políticas, suporte, LTS).
- **Nunca** monetizar vendendo dados — contradiz o posicionamento.
- **Licenças:** Servo é MPL-2.0 (copyleft por arquivo — modificações nos arquivos do Servo devem ser publicadas). Código próprio pode ter licença própria; recomenda-se abrir o código (confiança é o produto).
- **Marca:** registrar "Arara" (INPI e internacionais) antes do Beta.
- **Distribuição:** o maior obstáculo depois da compat. Estratégia: comunidade de privacidade, desenvolvedores (DevTools + automação), mercado brasileiro/lusófono como base inicial.

---

## 10. Principais riscos e mitigação

| Risco | Prob. | Impacto | Mitigação |
|---|---|---|---|
| Compat do Servo insuficiente | Alta | Crítico | equipe de compat dedicada, painel diário, plano B por site |
| Widevine negado | Média | Alto | negociar no mês 1; PlayReady no Windows; comunicação transparente |
| Fork do Servo diverge | Média | Alto | rebase semanal, upstream-first |
| Patches de segurança do SpiderMonkey atrasam | Média | Crítico | processo automatizado de sync com Firefox ESR, SLA 72 h |
| Custo/tempo acima do previsto | Alta | Alto | critérios de saída por fase, cortar escopo de recursos, nunca de segurança |
| Baixa adoção | Alta | Crítico | diferenciais claros (privacidade, extensões, desempenho), nicho primeiro |

---

## 11. Estado da execução (atualizado em 05/12/2026)

Legenda: ✅ feito e verificado · 🟡 parcial · ⬜ não iniciado

### Fase 0 — Fundação
| Item | Estado | Onde |
|---|---|---|
| Toolchain Rust isolada no volume do projeto | ✅ | `env.sh`, ADR 0006 |
| Workspace Cargo + `arara-engine` sobre Servo 0.8 | ✅ | `Cargo.toml`, ADR 0001 |
| CI macOS/Windows/Linux, clippy, fmt, cargo-deny | ✅ (definido; roda ao publicar no GitHub) | `.github/workflows/ci.yml`, `deny.toml` |
| Testes unitários (núcleo + app) | ✅ | `cargo test --workspace` |
| Testes de ponta a ponta com capturas | ✅ | `tests/e2e/`, `--script` |
| ADRs iniciais | ✅ | `docs/adr/` |
| Painel de compatibilidade (lista de sites, estado, tempo, capturas) | 🟡 30 sites escolhidos: 26/30 ok. Tranco top 1.000: 549 de 679 sites reais ok (81%; meta 98%). Triagem em `docs/compat-triagem.md`: 32 falhas são bloqueios de propósito do AraraShield (com falsos positivos: t.co, imgur, otto.de), ~28 são recusas do servidor; excluindo esses, ~89%. WPT em 16 diretórios (~89% dos subtestes, sem as tabelas de codificação legada) com linha de base e alerta de regressão (ADR 0012) | `tools/compat.py`, `tools/wpt/run.py`, `.github/workflows/nightly.yml` |
| Bancada de desempenho com linha de base | ✅ | `tools/bench.py`, `tests/bench/` |
| Negociações (Widevine, Safe Browsing, busca) | ⬜ | ação de negócio, fora do código |

### Fase 1 — Núcleo do navegador
| Item | Estado |
|---|---|
| Janela, abas, omnibox, histórico, favoritos, sessões, perfis | ✅ |
| UI em HTML renderizada pelo Servo e composta via GL | ✅ |
| Pop-ups: `<select>`, menu de contexto, diálogos | ✅ |
| Configurações persistentes, limpeza de dados | ✅ |
| Bloqueador + listas EasyList/EasyPrivacy atualizadas | ✅ |
| AraraShield: anúncios, rastreadores, apostas, adulto, listas do usuário, SafeSearch | ✅ (ADR 0008; E2E `tests/e2e/ararashield.arara`) |
| Multiprocesso com isolamento por site (eTLD+1, iframes fora do processo) | ✅ verificado no E2E (`tests/e2e/run.sh`) |
| Sandbox por SO | 🟡 macOS estágio 2 (Seatbelt `deny default`, sem acesso à pasta pessoal nem a serviços do sistema), Linux estágio 2 (user+net namespaces quando o kernel permite, mais seccomp-bpf), Windows estágio 1 (job object sem processos filhos + mitigações); renderers encerram se o navegador morrer (ADR 0007 e 0010). No Linux, também namespace de montagem com raiz mínima somente leitura (sem pasta pessoal; verificado só no CI). Falta AppContainer no Windows (patch no Servo) |
| Atualizador assinado | 🟡 manifesto Ed25519 + SHA-256 + anti-downgrade/expiração, ferramenta de lançamento (ADR 0009); servidor `arara-collector` serve `/updates/` (ADR 0013). Instalação silenciosa ao fechar, com verificação de `--version` e reversão (ADR 0014, testada com o `.app` real). Falta implantar o servidor e gerar a chave de produção offline |
| Crash reporting | 🟡 relatórios locais em `<perfil>/crashes`, página `arara://crashes`; envio com consentimento (desligado por padrão, caminhos pessoais viram `~`, cada relatório enviado uma vez) ao `arara-collector` (`POST /v1/crash`, limite de taxa, IP não gravado), verificado de ponta a ponta (ADR 0013). Falta minidumps nativos e o endereço de produção |
| Empacotamento macOS (.app/.dmg, ícone, assinatura ad-hoc) | ✅ script; notarização exige conta Apple Developer |
| Empacotamento Windows/Linux | 🟡 Linux .tar.gz + .deb (`tools/package-linux.sh`), Windows .zip (`tools/package-windows.ps1`), MSIX assinado (Authenticode; `tools/package-msix.ps1`, certificado de teste no CI até existir o de produção) e Flatpak (`packaging/flatpak`, assinatura GPG opcional), gerados no CI. Os pacotes do sistema (.deb, MSIX, Flatpak) não usam o atualizador interno. Falta o certificado de produção e publicar no Flathub/Store |

### Fases 2–5
| Item | Estado |
|---|---|
| Localizar na página (Cmd/Ctrl+F) | ✅ via script na página (`ui/find.js`); busca nativa no motor seria melhor |
| Downloads | ✅ pelo navegador (ADR 0011): extensão e `<a download>` (http, `data:`, `blob:`), cookies do site, `.part` + renomear, quarentena/Mark of the Web, `arara://downloads` e botão com progresso. Falta: downloads sem extensão via `Content-Disposition` (patch no Servo), POST e histórico persistente |
| Áudio e vídeo | 🟡 GStreamer ligado (feature `media`, ADR 0023): GStreamer 1.26.11 mínimo dentro do `.app` (+26 MB no .dmg) e do zip/MSIX (só os plugins que o Servo carrega e suas dependências; preparado por `tools/gstreamer.sh`/`.ps1` dentro de `.toolchain/`), GStreamer do sistema no `.deb` e runtime do Freedesktop + `ffmpeg-full` no Flatpak. Som no processo de conteúdo com exceções mínimas na sandbox. E2E `tests/e2e/media.sh` (MP4/H.264+AAC e WebM/VP9+Opus tocando, via WebDriver) no CI do Linux. Falta: revisão jurídica das patentes de H.264/AAC (ou decodificadores do sistema), arquivo de licenças LGPL no pacote, remotar o áudio para fora do processo de conteúdo e aceleração por hardware |
| Compatibilidade (APIs do motor) | 🟡 IntersectionObserver, `adoptedStyleSheets` e FontFace ligados (já implementados no Servo 0.8, desligados por padrão): eram o primeiro erro de ~22 sites em branco (dos 38 com erro de JS coletado) (`docs/compat-triagem.md`). Patch `servo-webgl`: fim do pânico do surfman ao fechar páginas com WebGL (76 sites). IndexedDB e Web Animations ficam para depois (ver a triagem). Medição nova depende do noturno |
| DevTools | 🟡 servidor remoto do Servo (protocolo do Firefox, `about:debugging` → `localhost:6080`), desligado por padrão, só em 127.0.0.1 e aceitando conexão apenas 2 min após F12; WebDriver W3C com `--webdriver` (só 127.0.0.1, ADR 0015; teste de fumaça no CI do Linux). Inspetor embutido no F12 (`arara://inspect`: elementos com layout, estilo computado completo do elemento clicado, console e rede; ADR 0016). Falta edição de estilos, depurador de JS embutido, diálogos no WebDriver e WebDriver BiDi (o Servo 0.8 não tem) |

O restante não foi iniciado. WebRTC e DRM dependem do motor
e exigem trabalho no Servo; o caminho é contribuir upstream ou manter patches
via `[patch.crates-io]` (ADR 0001).

### Fase D da beta pública — confiança e primeira execução
| Item | Estado |
|---|---|
| Licença MPL-2.0 e avisos de terceiros | ✅ `LICENSE`; `THIRD_PARTY_NOTICES` gerado por `tools/third_party_notices.py` (no lugar do cargo-about; `--check` no CI falha se um crate não declara licença), copiado nos pacotes e mostrado em `arara://about/licencas` (ADR 0022) |
| Política de privacidade | ✅ `docs/PRIVACIDADE.md` / `docs/PRIVACY.md`, em `arara://about/privacidade` |
| Primeira execução (`arara://welcome`) | ✅ busca, consentimento de falhas, importação e navegador padrão (ADR 0021); E2E `tests/e2e/welcome.arara` só no CI |
| Navegador padrão e instância única | 🟡 macOS (LaunchServices + evento `GURL`), Windows (ProgIds no HKCU + Configurações), Linux (`xdg-settings`); URLs do sistema vão para a instância aberta por TCP local com token (ADR 0019). Não verificado em máquinas reais |
| Importar favoritos e histórico | ✅ Chrome/Chromium/Brave/Edge (`Bookmarks` + `History`), Firefox (`places.sqlite`, cópia somente leitura) e HTML Netscape, em `arara://import` e `--import`; E2E `tests/e2e/import.arara` só no CI |
| "Site não funciona" | ✅ menu → `arara://report` mostra o que será enviado → `POST /v1/compat` no `arara-collector` (URL sem query, erros do console limitados). Falta o endereço de produção |
| Textos pt-BR e inglês | ✅ catálogo `crates/arara-app/src/i18n.rs` pelo idioma do sistema, com escolha nas configurações (ADR 0020). O inspetor ainda tem alguns textos só em português |

### Observações do trabalho até aqui
- Servo 0.8 renderiza bem sites reais testados (example.com, UOL).
- Um `unreachable!` do Servo com asserções de debug derrubava o processo de
  conteúdo em sites pesados; desligamos asserções de debug das dependências
  no perfil `dev` (em release elas já não existem).
- O processo de conteúdo que travou não derrubou o navegador: o isolamento já funciona.
- A janela privativa não apagava a pasta temporária ao sair (havia 51 sobrando);
  agora apaga ao encerrar e varre as de sessões que travaram.
- Com a sandbox ativa, o UOL carrega normalmente em três processos de conteúdo.
- O .app assinado com runtime endurecido precisa da permissão `allow-jit`
  (`tools/macos-entitlements.plist`); sem ela o JIT do SpiderMonkey falha em
  todo processo de conteúdo e as páginas ficam em branco.
- O panic do `surfman` ao sair depois de usar WebGL vinha em parte da ordem de
  destruição do `Browser` (contextos GL antes do Servo). Reordenar os campos
  resolveu na página de WebGL local, mas ele ainda ocorre ao fechar em sites
  reais com multiprocesso (erro de recepção na thread de WebGL do Servo). Esses
  relatórios são marcados como "ao fechar" e não contam como travamento de página.
- O painel do Tranco achou um `unreachable!` do `servo-net` (SRI com corpo
  incompleto) que derrubava bild.de, welt.de e people.com; corrigido em
  `patches/servo-net` e verificado.
- User-Agent: o Servo 0.8 envia um UA de Firefox, que os sites com detecção de
  navegador tratam bem. Intervenções por site (UA de Chrome só onde necessário)
  exigem API de UA por webview, que o Servo 0.8 não tem.

## 12. Próximos passos

1. Sandbox: AppContainer no Windows (exige patch no Servo para criar o processo de conteúdo); rodar o novo isolamento de arquivos do Linux numa máquina real além do CI.
2. Downloads: detectar por `Content-Disposition` exige expor os cabeçalhos da resposta no Servo (patch).
3. Compatibilidade: triar os 118 sites em branco e os 9 que esgotam o tempo no Tranco (erros de JS no painel) e corrigir no Servo via `patches/`.
4. Implantar o `arara-collector` atrás de TLS e gerar a chave de produção offline.
5. Empacotamento: certificado Authenticode de produção, chave GPG do repositório Flatpak, publicação no Flathub e na Microsoft Store.
6. **Disco:** o projeto está num SSD externo USB (`/Volumes/S_NAS`, APFS).
   Compilar ali funciona bem; `env.sh` mantém toolchain e builds nesse volume.
