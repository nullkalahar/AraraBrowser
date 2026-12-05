# 0019 — Navegador padrão e instância única

**Data:** 05/12/2026 · **Estado:** aceito

## Contexto
Para a beta pública o Arara precisa poder ser o navegador padrão: abrir links
de outros aplicativos e arquivos HTML. Cada SO faz isso de um jeito, e dois
deles (Windows 10+ e macOS 12+) exigem a confirmação do usuário. Um link
aberto pelo sistema não pode criar uma janela nova a cada clique.

## Decisão
- Crate novo `arara-platform`, o único do app além do `arara-sandbox` com
  `unsafe` (só no módulo `macos`, com comentários SAFETY).
- **macOS:** o `Info.plist` declara `CFBundleURLTypes` (http, https) e
  `CFBundleDocumentTypes` (`public.html`, `public.xhtml`). "Usar como padrão"
  chama `LSSetDefaultHandlerForURLScheme` e `LSSetDefaultRoleHandlerForContentType`
  por `osascript -l JavaScript` (sem FFI nem dependência nova); o sistema
  mostra o aviso de confirmação. Os links chegam por evento Apple `GURL`, que
  o winit não trata: registramos um tratador no `NSAppleEventManager` (objc2
  0.6, que já vinha pelo winit) antes do loop e de novo no `resumed`.
- **Windows:** grava em HKCU (`reg add`) os ProgIds `AraraURL`/`AraraHTML`,
  `Software\Clients\StartMenuInternet\Arara\Capabilities` com
  `URLAssociations` e `FileAssociations`, e `RegisteredApplications`; depois
  abre `ms-settings:defaultapps?registeredAppUser=Arara`, porque o Windows não
  deixa programas trocarem o padrão sozinhos. O MSIX já declara os protocolos.
- **Linux:** `xdg-settings set default-web-browser arara.desktop`. O pacote
  portátil (`.tar.gz`) não instala `.desktop`, então criamos um em
  `~/.local/share/applications` com o caminho do executável. No Flatpak a
  escolha fica nas configurações do sistema.
- **Instância única por perfil:** a primeira janela escuta em `127.0.0.1`
  (porta livre) e grava `instance.json` (porta, token aleatório de 128 bits,
  pid; modo 0600) na pasta do perfil. `arara URL` lê o arquivo, entrega as
  URLs (uma por linha, no máximo 32 de 8 KB) e sai; sem instância viva, abre
  a janela normalmente. Janelas privativas e execuções automatizadas
  (`--script`, `--screenshot`, `--webdriver`) não escutam nem encaminham.
  "Nova janela" (sem URL) continua abrindo outro processo.

## Consequências
- Nada muda sem o usuário pedir: só em `arara://welcome` ou Configurações.
- O token impede que outro processo local que não lê o perfil abra abas; quem
  lê o perfil já teria acesso a muito mais.
- TCP local em vez de socket Unix/pipe nomeado: um código só para os três SOs.

## Verificação
- Testes de unidade: encaminhamento real por TCP, token errado, arquivo
  velho de instância morta; comandos do registro do Windows; `.desktop` com
  caminho com espaço; achar o `.app` a partir do executável.
- Não verificado em máquina real: o aviso do macOS e o evento `GURL` (exigem
  o `.app` instalado e abrir janelas), a tela do Windows e o `xdg-settings`.
  Rodar antes da beta.
