# Privacidade no Arara

O Arara não tem conta, não tem telemetria de uso e não manda nada sobre o que
você faz para nós. Esta página lista tudo o que sai do seu computador, quando
sai e como desligar. Ela também aparece no navegador, em `arara://about/privacidade`.

## O que sai do computador

### Os sites que você abre

Como em qualquer navegador, cada site recebe o seu IP e os pedidos que a
página faz. O AraraShield bloqueia rastreadores e anúncios conhecidos antes
que o pedido saia, e os parâmetros de rastreamento (`utm_*`, `fbclid`…) são
removidos dos links.

### Busca

O que você digita na barra de endereço só vai para o buscador escolhido
(DuckDuckGo por padrão; Google e Bing são opções) quando você aperta Enter.
**O Arara não pede sugestões de busca ao buscador enquanto você digita**: as
sugestões vêm só do histórico e dos favoritos deste computador. Se um dia
houver sugestões do buscador, elas virão desligadas por padrão.

### Verificação de atualizações

Ao abrir o navegador (nunca na janela privativa), o Arara baixa um pequeno
arquivo do servidor de lançamentos dizendo qual é a versão mais nova e, se
houver, o pacote dela. O pedido não leva identificador, conta nem lista de
sites. O servidor vê o seu IP para responder, mas não o grava. Os pacotes
são verificados (assinatura Ed25519 e SHA-256) antes de qualquer instalação.

- Desligar a instalação automática: Configurações › Atualizações.

### Listas do AraraShield

A cada quatro dias (e a cada janela privativa, que não guarda as listas), o Arara baixa as listas públicas de bloqueio (EasyList e
EasyPrivacy em `easylist.to`, as listas StevenBlack em
`raw.githubusercontent.com` e a lista da AdGuard em `adguardteam.github.io`).
Esses servidores veem o seu IP, como em qualquer download. Nenhuma informação
sobre os sites que você visita é enviada: o bloqueio é decidido no seu
computador.

### Relatórios de travamento (só com o seu consentimento)

Desligados por padrão. Se você ligar (na primeira execução ou em
Configurações › Privacidade e segurança), cada travamento envia:

- o motivo do travamento e o rastro da pilha, com caminhos da sua pasta
  pessoal trocados por `~`;
- a versão do Arara, o sistema e a arquitetura;
- o endereço da página aberta, **sem** parâmetros, fragmento ou usuário e senha.

Os relatórios também ficam no computador, em `arara://crashes`, onde dá para
lê-los e apagá-los.

### "Site não funciona" (só quando você envia)

No menu, "Site não funciona…" abre `arara://report`, que mostra exatamente o
que será enviado antes de qualquer envio: o endereço da página sem
parâmetros, o tipo de problema que você escolher, o seu comentário (se
escrever um), até dez mensagens de erro do console da página, a versão e o
sistema. Nada é enviado até você clicar em "Enviar relatório".

## O que não sai do computador

- Histórico, favoritos, cookies, sessão e configurações ficam na
  pasta do seu perfil.
- Na janela privativa, nada disso é gravado, e a pasta temporária é apagada
  ao fechar.
- Importar favoritos de outro navegador lê os arquivos dele neste
  computador (numa cópia, sem alterar o original).
- Tornar o Arara o navegador padrão só muda configurações do seu sistema.
- As ferramentas de desenvolvedor e o WebDriver escutam só em `127.0.0.1` e
  vêm desligados.

## No servidor

O coletor de relatórios (`arara-collector`) grava só o conteúdo do relatório,
regravado a partir do formato esperado (campos extras são descartados) e
limpo de novo (endereço sem parâmetros, limites de tamanho). O IP de quem
envia fica apenas na memória, para limitar a 30 envios por hora, e nunca é
gravado em disco. O tempo de guarda dos relatórios será publicado aqui
quando o servidor oficial entrar no ar.
