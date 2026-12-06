# Triagem das falhas do Tranco top 1.000

**Data:** 04/12/2026 · rodada de `tools/compat.py` com o build de lançamento (ADR 0012).

Das 679 entradas com site, 549 carregaram. As 130 restantes: 3 travaram (SRI, já corrigido e verificado), e 127 ficaram em branco ou esgotaram o tempo.
As 127 foram classificadas **sem abrir o navegador**: baixando o HTML da página inicial com um User-Agent de Firefox e cruzando com as listas do AraraShield.

| Grupo | Sites |
|---|---|
| Bloqueado pelo AraraShield (de propósito) | 32 |
| HTML com conteúdo (falha de render/JS no Servo) | 46 |
| app só em JS (HTML sem conteúdo) | 15 |
| HTML quase vazio | 6 |
| bloqueio/captcha (sem conteúdo) | 14 |
| desafio anti-robô (Cloudflare) | 2 |
| HTTP 400 | 2 |
| HTTP 404 | 6 |
| HTTP 417 | 1 |
| HTTP 418 | 1 |
| HTTP 503 | 2 |

## O que isso significa

- **Bloqueio de propósito (32):** domínios de publicidade, rastreamento e conteúdo adulto nas listas do AraraShield. Não é falha de compatibilidade; o painel deveria contá-los à parte.
- **Falsos positivos prováveis nas listas:** `t.co` (encurtador do X/Twitter: quebra todo link compartilhado), `imgur.com` e `otto.de` (varejista alemão) são sites de uso comum. **Resolvido:** entraram em `NEVER_BLOCK` (`arara-shield/src/lib.rs`), exceção que vale contra qualquer lista, mas não contra o bloqueio do próprio usuário.
- **Servidor recusa ou página inexistente (~28):** captcha/403, desafio do Cloudflare, 404, 400, 503. Em parte é reação à automação; precisam de conferência manual num navegador comum antes de contar contra o Servo.
- **Falhas do motor (~67):** páginas que entregam conteúdo no HTML (46) mas ficam em branco, apps só em JS (15) e HTML quase vazio (6). É aqui que está o trabalho de compatibilidade do Servo.

Estimativa, excluindo bloqueios de propósito e recusas do servidor: (549 + 3) de (679 − 32 − 28) = 552 de 619, cerca de **89%**. A meta continua 98%.

## Falhas do motor agrupadas por causa (05/12/2026)

Os erros de JS que o painel coletou (`arara::console`) na rodada de triagem
cobrem 38 dos sites que falharam. Agrupando pela primeira causa:

| Causa | Sites | Correção |
|---|---|---|
| `IntersectionObserver` ausente | ≈25: tiktok, airbnb, tumblr, intuit, anthropic, stanford, time, wired, nike, kick, deepseek, supabase, intercom, timeweb, indiatimes, ui.com, publicnode, ivi.ru, dzen/yandex, shopee (.com.br e .co.id), pages.dev, stripchat | **Ligado** (`dom_intersection_observer_enabled`; o Servo 0.8 já implementa). Ver `arara_preferences()` em `arara-engine` |
| `adoptedStyleSheets` ausente | github.com | **Ligado** (`dom_adoptedstylesheet_enabled`) |
| `document.fonts` (FontFace) ausente | vk.ru | **Ligado** (`dom_fontface_enabled`) |
| Web Animations (`Element.animate`, `getAnimations`) | bsky.app, airbnb | Pendente: a implementação do Servo 0.8 é parcial; expor pela metade troca um erro por outro |
| `cookieStore` ausente | wired.com | Pendente (depois do IntersectionObserver, que é o primeiro erro do site) |
| SVG `getTotalLength` | dreamhost.com | Pendente: API de geometria do SVG não implementada no Servo 0.8 |
| Erros do próprio YouTube (`li`, módulo `late,app`) | youtube.com, youtu.be | Investigar com o noturno: o pacote de JS do YouTube espera APIs que faltam antes de chegar à mídia (agora ligada, ADR 0023) |
| Rede/servidor (`Network Error`, anúncios, captcha) | tiktok, yahoo.co.jp, twitch, dailymotion | Não é do motor |
| Mídia sem suporte (`MEDIA_ERR_SRC_NOT_SUPPORTED`) | amazon.ca (player de vídeo) | Resolvido pela mídia (ADR 0023) |

Fora do JS: **76 sites** geravam relatório de falha ao fechar (pânico do
surfman na thread WebGL do macOS, contexto descartado sem
`destroy_context`). Corrigido em `patches/servo-webgl`.

Estimativa: dos sites acima, ≈22 estavam de fato em branco (pages.dev e
stripchat já contavam como ok). Se todos carregarem, a taxa sobe de (552 de
619) ≈89% para ≈93% excluindo bloqueios de propósito e recusas de servidor, e
de 81% para ≈84% bruto. **Ainda não medido:** depende da próxima
rodada do noturno no Linux. Para a meta de 90% bruto falta, em ordem de
impacto: IndexedDB (WhatsApp Web, Google Docs; antes, fazer o "limpar dados
do site" apagá-lo — o `StorageType` do Servo 0.8 não o cobre), Web
Animations completa e atualizar para o Servo 0.9.

## Próximo passo

Rodar as 46 páginas "com conteúdo" com a coleta de erros de JS do painel (`arara::console`), de preferência no CI noturno, e agrupar por erro. A primeira tentativa foi interrompida porque abria janelas na máquina de desenvolvimento.

## Listas

**Bloqueado pelo AraraShield (de propósito):** 33across.com, 3lift.com, a-mo.net, adform.net, adjust.com, adriver.ru, adsrvr.org, ahacdn.me, alphonso.tv, applovin.com, appsflyer.com, branch.io, cpmstar.com, criteo.com, dotomi.com, fwmrm.net, imgur.com, inmobi.com, kargo.com, lijit.com, mixpanel.com, otto.de, outbrain.com, prodregistryv2.org, shalltry.com, smartadserver.com, smilewanted.com, stripchat.com, t.co, teads.tv, unruly.co, vungle.com

**HTML com conteúdo (falha de render/JS no Servo):** airbnb.com, alidns.com, anthropic.com, appcenter.ms, archive.ph, ca.gov, chatgpt.site, cnbc.com, cornell.edu, costco.com, deepseek.com, deloitte.com, disneyplus.com, dreamhost.com, github.com, hbr.org, huawei.com, indiatimes.com, intercom.io, intuit.com, ivi.ru, launchpad.net, lenovo.com, nike.com, nintendo.com, pages.dev, paramountplus.com, patreon.com, pbs.org, posthog.com, publicnode.com, shop.app, skype.com, stanford.edu, supabase.co, time.com, timeweb.ru, ubuntu.com, ui.com, washington.edu, wired.com, yahoo.co.jp, youtu.be, youtube.com, ys7.com, zendesk.com

**app só em JS (HTML sem conteúdo):** amazon.ca, amazon.com.br, astrumu.io, bsky.app, dzen.ru, forms.gle, hihonorcloud.com, ieee.org, imgsmail.ru, playrix.com, tiktok.com, tumblr.com, weibo.com, yandex.com, yandex.ru

**HTML quase vazio:** cursor.sh, dropcatch.com, firefox-portal-detection.com, icanhazip.com, ups.com, vercel.app

**bloqueio/captcha (sem conteúdo):** allegro.pl, appsflyersdk.com, character.ai, dailymotion.com, duolingo.com, featureassets.org, okcdn.ru, shopee.co.id, shopee.com.br, statsigapi.net, twitch.tv, vk.ru, ya.ru, yandex.net

**desafio anti-robô (Cloudflare):** kick.com, perplexity.ai

**HTTP 400:** goo.gl, wa.me

**HTTP 404:** docomo.ne.jp, eeroup.com, fbsbx.com, px-cloud.net, sendgrid.net, tiktokv.com

**HTTP 417:** live.com

**HTTP 418:** vkuserphoto.ru

**HTTP 503:** freilassing.ru, sedo.com
