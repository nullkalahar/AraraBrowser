# 0010 — Sandbox do processo de conteúdo, estágio 2

**Data:** 04/12/2026 · **Estado:** aceito · Sucede o estágio 1 do ADR 0007

## Contexto
O estágio 1 (ADR 0007) permitia tudo e negava rede, escrita, exec e fork. Um
exploit no motor ainda podia ler qualquer arquivo do usuário e falar com
qualquer serviço Mach do sistema (macOS) ou usar a rede do host em um bug do
filtro (Linux).

## Decisão
**macOS:** perfil Seatbelt com `deny default`. Libera apenas:
- leitura de `/System`, `/usr/lib`, `/usr/share`, `/Library/Fonts`, fuso
  horário, cache do dyld, `/dev/{null,random,urandom}` e a pasta do executável;
- as portas Mach `org.rust-lang.ipc-channel.*` (IPC do Servo) e memória
  compartilhada POSIX;
- o serviço de fontes `com.apple.fonts` e a preferência `com.apple.CoreText`;
- `sysctl-read`, informação e sinais sobre o próprio processo.

A pasta pessoal, outros volumes, a pasta temporária e todos os demais serviços
do sistema ficam fora do alcance. `ARARA_SANDBOX_STAGE=1` volta ao estágio 1
para diagnóstico.

**Linux:** antes do seccomp, `unshare(CLONE_NEWUSER | CLONE_NEWNET)`. O
processo fica num namespace de rede sem interfaces além de uma loopback
desligada. Quando o kernel proíbe user namespaces sem privilégio (Ubuntu 24.04
com AppArmor, por exemplo), o processo registra um aviso e segue com o seccomp
do estágio 1. Por isso a sandbox entra antes de qualquer thread ser criada.

Com os namespaces disponíveis, entra também um **namespace de montagem**
(`CLONE_NEWNS`):
- mapeia o próprio uid/gid e torna `/` privado;
- monta um tmpfs em `/tmp`, que vira a nova raiz (o `pivot_root` exige um
  ponto de montagem; uma subpasta dava EINVAL, achado no CI), com, em somente leitura,
  `/usr`, `/lib*`, `/opt`, `/etc/fonts`, o cache do fontconfig,
  `/etc/ld.so.cache`, `/etc/localtime`, `/proc` e a pasta do executável.
  Ficam graváveis só `/dev/null`, `/dev/zero`, `/dev/random`, `/dev/urandom`
  e a pasta do socket de IPC. O token do processo de conteúdo é o caminho
  desse socket, e um descritor `O_PATH` da pasta é aberto antes de `/tmp`
  ser coberto;
- faz `pivot_root` e desmonta a raiz antiga.

A pasta pessoal, `/etc` (menos o necessário), `/home`, `/var` e demais
volumes deixam de existir para o processo. A memória compartilhada do IPC usa
`memfd_create`, que não depende de arquivos. Se algum passo falhar, o
processo registra um aviso e segue com rede isolada e seccomp.
`ARARA_SANDBOX_FS=0` desliga só esta parte, para diagnóstico.

**Windows (estágio 1):** o Servo cria o processo de conteúdo com um
`Command` comum. AppContainer e token restrito precisam ser definidos na
criação, então exigem um patch no Servo (ADR 0001). Até lá, o processo se
restringe sozinho:
- job object com limite de 1 processo ativo e restrições de interface
  (área de transferência, átomos globais, desktop, configurações);
- mitigações: sem pontos de extensão legados, sem DLLs remotas ou com rótulo
  baixo, DLLs preferindo System32, verificação estrita de handles.

O nível de integridade **não** é rebaixado para Low. O `ipc-channel` do Servo
abre o processo pai com `PROCESS_DUP_HANDLE`, o que um processo Low não
consegue fazer num pai Medium. A rede continua acessível no Windows até o
AppContainer.

**Órfãos:** o processo de conteúdo vigia o pai e encerra se ele morrer.
Antes, matar o navegador deixava renderers rodando indefinidamente.

## Verificação
- `tests/content_sandbox.rs`: rede, escrita, exec bloqueados; threads, socketpair
  e leitura na pasta do executável funcionando; no macOS, leitura fora das
  pastas liberadas bloqueada.
- `tests/namespaces.rs` (sem harness, thread única): no Linux com user
  namespaces liberados, só existe a loopback depois da sandbox. O projeto e
  `/etc/passwd` ficam invisíveis, `/usr/lib` continua legível e
  `/dev/urandom` funciona. O CI libera user namespaces no Ubuntu para
  exercitar esse caminho. Não houve teste num Linux local: o código passa no
  clippy para x86_64 e aarch64, mas só roda no CI.
- macOS: UOL e G1 carregam com o estágio 2; o painel ficou em 27/30, sem regressão (as mesmas falhas de motor: GitHub, OLX, Twitch).
- Encerrar o navegador com `kill -9` derruba os processos de conteúdo em até 0,5 s.

## Falta
- Windows: AppContainer + token restrito via patch no Servo. O estágio 1 é
  verificado só no CI (`content_sandbox_blocks_child_processes`); aqui ele
  apenas compila para `x86_64-pc-windows-msvc`.
- Linux: falha fechada quando houver user namespaces (hoje, uma falha no
  isolamento de arquivos só gera aviso) e um namespace de PID.
