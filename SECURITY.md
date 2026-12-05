# Segurança

## Como relatar uma vulnerabilidade

Não abra issue pública. Escreva para o contato de segurança do projeto
(<!-- definir: e-mail dedicado, ex. seguranca@<domínio> -->) com:
- versão (`arara --version`) e sistema;
- passos para reproduzir e impacto esperado;
- se quiser crédito, o nome a usar.

Respondemos em até 5 dias úteis e combinamos a divulgação: a correção sai
antes, e o relato é publicado depois que a atualização chegou à maioria dos
usuários (o atualizador automático costuma levar poucos dias).

## O que está no escopo
- Fuga da sandbox dos processos de conteúdo (macOS, Linux, Windows).
- Execução de código pelo navegador a partir de uma página.
- Acesso de sites a páginas `arara://`, ao token da interface ou a dados de
  outros sites (ADR 0018).
- Atualizador: aceitar pacote ou manifesto não assinado pela chave de
  lançamento (ADR 0009, 0017).
- Vazamento de dados do perfil (histórico, cookies, senhas) ou de relatórios
  de falha.
- Bloqueios do AraraShield contornados de forma que exponha o usuário.

## Limitações conhecidas da beta
- **Windows:** a sandbox é de estágio 1 (job object e mitigações de
  processo). O AppContainer ainda não existe (exige mudar o IPC do Servo).
- **Motor:** o Servo 0.8 é mais novo e menos auditado que Blink e Gecko.
- **Pacotes sem assinatura de código** até existirem os certificados Apple e
  Authenticode; confira o SHA-256 publicado com cada lançamento.
