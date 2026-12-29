<p align="center" role="img" aria-label="nxa">
  <samp>
    🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;████████&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;████████&nbsp;&nbsp;<br />
    &nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██<br />
    &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;████████<br />
    &nbsp;&nbsp;&nbsp;🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██<br />
    🟩&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;██&nbsp;&nbsp;&nbsp;&nbsp;████████
  </samp>
</p>

<p align="center">
  <strong>Execute agentes em qualquer lugar.</strong><br />
  De pequenos computadores aos navegadores.
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">Experimente o Playground</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">Baixar</a> ·
  <a href="#como-começar">Instalar a CLI</a> ·
  <a href="../index.md">Documentação</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="disquete nxa rotulado 1.44 MB" width="216" /><br />
  <strong>Um agente de programação que cabe em um disquete.</strong><br />
  Uma imagem de disco para Mac de 1.39 MiB. Cinco formas de executar.<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Licença: MIT" /></a>
  <a href="../releases/v0.6.0-beta.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="Estágio: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <strong>Português (Brasil)</strong>
</p>

# nxa

Peça ao nxa para rastrear um bug, explicar uma base de código ou fazer uma
alteração e executar as verificações. No terminal, pressione **Tab** para
alternar entre **Plan** e **Build**. No cliente Web, escolha **Read only** para
investigar sem edições nem comandos. O mesmo runtime em Rust alimenta ambas as
interfaces e os aplicativos de desktop.

**[v0.6.0-beta foi lançada](https://github.com/immane/nxa/releases/tag/v0.6.0-beta).** No macOS e no Linux,
você pode inspecionar um projeto, editar vários arquivos, executar verificações
e corrigir falhas sem instalar Docker, plugins ou um SDK. Atualizar da
v0.5.4-beta.1 mantém sua configuração, suas sessões salvas e suas permissões de
plugins.

## Veja em ação

<p align="center">
  <img src="../images/demo.gif" alt="demonstração do terminal nxa" width="45%" /> &nbsp; <img src="../images/tui.png" alt="espaço de trabalho do terminal nxa" width="45%" />
  <br />
  <strong>Terminal</strong> — Um espaço de trabalho focado em teclado para programar e revisar mudanças.
</p>

<p align="center">
  <img src="../images/web.png" alt="cliente web incorporado do nxa" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="configurações de aparência do nxa" width="45%" />
  <br />
  <strong>Web &amp; desktop</strong> — Um espaço de trabalho visual para projetos, conversas e configurações.
</p>

## Experimente o Playground

**[Abra o Playground →](https://nxa.lam.wiki/#demo)** · Sem necessidade de instalação.

Uma VM Linux inicia na aba do seu navegador. As áreas **App**, **Terminal**,
**Arquivos**, **Shell** e **Prévia** compartilham um único espaço de trabalho.
No App ou no Terminal, escolha **Free (Auto)** para começar sem chave de API e
depois cole este prompt:

> Crie um temporizador de foco em `site/index.html` com uma contagem regressiva
> de 25 minutos, botões de iniciar, pausar e redefinir, e um anel de progresso.
> Use um único arquivo HTML.

Abra **Prévia** para testar o temporizador, inspecione o código em **Arquivos**
e depois peça ao nxa para adicionar uma pausa de cinco minutos. Para um exemplo
do lado do servidor, peça a ele para salvar as sessões concluídas com um
[endpoint QuickJS `.qjs`](../../website/README.md). Use **Salvar** na barra de
ferramentas do Playground para manter um ponto de verificação neste navegador.

O código é executado na VM do navegador. As solicitações ao modelo vão para o
provedor selecionado. O [Free (Auto)](../../QUICKSTART.md#free-auto) envia o
contexto da conversa, o código e os resultados das ferramentas para a Kilo ou a
Vireonix, que podem registrá-los ou usá-los para treinamento.

<details>
<summary>Arquitetura do Playground · O que é executado no seu navegador?</summary>

```mermaid
flowchart TB
    subgraph Browser["Aba do navegador"]
        Views["App · Terminal · Arquivos · Shell · Prévia"]
        Worker["WebVM Worker · v86"]
        Storage[("Pontos de verificação locais<br/>OPFS + IndexedDB")]
        Bridge["Ponte do provedor"]

        subgraph Linux["Linux convidado"]
            Agent["nxa-webvm-agent"]
            NXA["nxa server · TUI + Headless"]
            Shell["Shell"]
            Site["Servidor de pré-visualização · QuickJS"]
            Files[("Arquivos compartilhados · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"Solicitações da UI e E/S do terminal"| Worker
        Worker <-->|"Salvar e restaurar"| Storage
        Worker <-->|"Canais do console virtual"| Agent
        Worker <-->|"Solicitações e respostas do modelo"| Bridge
    end

    Bridge <-->|"HTTPS · streaming"| Provider["Provedor de modelo selecionado"]
```

[Explore os canais da WebVM e os limites do runtime](../../website/README.md#runtime-boundaries)

</details>

## Rápido e pequeno

| O que medimos | Resultado |
| --- | --- |
| [DMG para Apple Silicon, v0.6.0-beta lançada](https://github.com/immane/nxa/releases/tag/v0.6.0-beta) | **1,453,034 bytes** — o App, o cliente Web, o servidor, a CLI e a TUI cabem em um disquete de 1.44 MB. |
| [Servidor local, medição do candidato 0.6.0-beta](../measurements.md#task-25-combined-macos-builds) | **18.5 ms** de mediana entre o lançamento e a primeira verificação de saúde bem-sucedida em sete inicializações · **7.53 MiB** de RSS mediana em repouso. Nenhum provedor de modelo foi configurado. |
| [Inicialização a quente do terminal, builds de referência M0](../tasks/04-m0-gates.md) | **12.4 ms** no Linux x86_64 · **32.3 ms** no macOS arm64. Mediana do tempo até a primeira resposta de entrada em 30 inicializações por host, excluindo a latência do modelo. |
| TUI + Headless após 10 turnos em uma VM local do Playground | **3.35 MiB** de tamanho do conjunto proporcional (PSS) · **7.63 MiB** de soma do tamanho do conjunto residente (RSS). |

<details>
<summary>O que os números de memória incluem</summary>

Executamos o nxa v0.5.2-beta.0 em uma WebVM Linux de 128 MiB no Chrome usando
o modelo `kilo-auto/free` da Kilo. Após nove prompts curtos de aritmética e uma
tarefa de leitura de arquivo, `/proc/<pid>/smaps_rollup` informou 1,794 KiB de
PSS para a TUI e 1,634 KiB para seu processo filho Headless. Isso representa
**230 KiB a mais** no total do que logo após a seleção do modelo.

O PSS divide as páginas compartilhadas entre os processos. Somar o RSS conta as
páginas compartilhadas mais de uma vez. Essas são leituras ao final da execução
para esses dois processos, não o pico de uso nem o custo de memória do Chrome,
do emulador ou do servidor Web. Históricos mais longos e ferramentas maiores
podem usar mais memória.

[Mais medições e metodologia](../measurements.md)

</details>

## Telefones e computadores pequenos

**Telefones e tablets.** Em telas estreitas, o cliente Web recolhe a barra
lateral em uma gaveta e permite alternar entre projetos no campo de mensagem.
Para acessar o nxa executado em outra máquina, você precisará de um túnel seguro
até esse host. O [servidor local](#execute-o-cliente-web-localmente) escuta
apenas em loopback.

**Raspberry Pi.** Testamos o nxa tanto na **Raspberry Pi Zero W v1.1** quanto na
**Raspberry Pi 3 B+**. As versões atuais não incluem um binário para Raspberry
Pi.

Em nosso [teste com a Pi 3 B+](../measurements.md#raspberry-pi-3-compatibility-probe),
uma compilação ARMv7 personalizada da v0.3.0-alpha concluiu uma execução de 11
turnos com 13 chamadas de ferramentas em uma placa com 927 MiB de RAM. A Pi
executou o agente e as ferramentas enquanto um provedor remoto executava o
modelo. O servidor usou **3.58 MiB de RSS em repouso**.

Na Pi Zero W, duas sessões ao vivo construíram e localizaram o
[Microcosm](https://github.com/immane/microcosm), uma simulação de civilização inspirada no WorldBox
com um motor C++17 sem dependências e um cliente Canvas/Web. A
[sessão original de programação ao vivo de 201 turnos](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)
levou 6h15m (6h47m de tempo total de sessão após uma retomada manual depois de um tempo limite do
provedor), com a TUI perto de 10.6 MiB RSS e o serviço do jogo em 4.9 MiB.

<details>
<summary>Um segundo acompanhamento de i18n · Métricas, descobertas e vídeo de demonstração</summary>

Um segundo [acompanhamento de i18n](../measurements.md#i18n-follow-up-2026-12-26) adicionou uma interface em
inglês por padrão e alternável para chinês em 2h32m52s (289 turnos, além de um acompanhamento de
reinício de 2m57s para colocá-la no ar), levando o projeto a ~11.3k linhas de código C++ e Web e o
custo total estimado do provedor para as duas sessões a ~$1.10 nos preços de tabela. As medições
também registram a pressão de swap da compilação no dispositivo, verificações em navegador headless e
os problemas de harness que essas execuções revelaram: um tempo limite de 600 s sem nova tentativa
automática, um serviço ao vivo desatualizado após a execução de i18n e um teste smoke com DOM falso
que ficou travado por ~32 minutos.

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — criado e localizado pelo nxa em uma Raspberry Pi Zero W · <a href="https://github.com/immane/microcosm">código-fonte</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">MP4 1080p (48.8 s)</a></sub>
</p>

</details>

## O que você pode fazer

- **Revise uma mudança.** Pesquise em um projeto, acompanhe uma chamada entre
  arquivos e execute verificações com comandos em sandbox. Peça ao nxa para
  explicar o diff antes de editar.
- **Escolha seu modelo.** Use o Free, conecte um provedor como DeepSeek,
  OpenAI, Anthropic ou OpenRouter, ou execute o [Ollama localmente](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end).
- **Continue trabalhando durante uma execução.** Na Web e no desktop, enfileire
  uma mensagem de acompanhamento, oriente o próximo turno ou faça uma pergunta
  avulsa com `/btw`. Em projetos locais compatíveis, os Helpers podem explorar
  em paralelo ou editar arquivos separados.
- **Verifique um comando em segundo plano.** Em uma nova sessão local de
  desenvolvimento no macOS ou Linux, use `/tasks` na Web ou na TUI empacotada
  para ler a saída recente ou interromper um comando. Esta versão corrige um bug
  que podia perder bytes quando vários comandos produziam saída ao mesmo tempo.
- **Continue de onde parou.** No macOS, feche uma conversa no App e continue na
  TUI. Restaurar uma sessão nunca repete chamadas de ferramentas.
- **Automatize uma tarefa.** Envie um [prompt sem ferramentas](../../QUICKSTART.md#run-one-prompt-from-the-command-line)
  com `nxa run "Explain HTTP 429"`, ou controle uma sessão Headless a partir de
  [Python](../../extensions/sdk/python/README.md), [Rust](../../extensions/sdk/rust/README.md) ou [TypeScript](../../extensions/sdk/typescript/README.md).

## Como começar

**Está atualizando no macOS ou Linux?** [Leia primeiro as notas de lançamento](../releases/v0.6.0-beta.md).
Os instaladores abaixo baixam a `v0.6.0-beta` e mantêm sua configuração, suas
sessões salvas e suas permissões de plugins da v0.5.4-beta.1. Se estiver
atualizando da v0.5.2-beta.4 ou de uma versão mais antiga, leia primeiro o
[guia de atualização](../releases/v0.5.2-beta.1.md). O script de migração
autônomo era exclusivo para macOS e foi removido.
Para a revisão 5 ou anterior, [faça um backup das sessões e comece do zero](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion).
Os snapshots antigos não são importados nem convertidos.

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

No macOS e no Linux, o instalador coloca `nxa` em `~/.local/bin`. Antes de
iniciar a TUI, registre a pasta do seu projeto no catálogo de projetos do
servidor ou [mapeie o espaço de trabalho padrão em `tui.json`](../../QUICKSTART.md#tui-shared-and-local-saved-sessions).
A TUI precisa desse mapeamento para abrir o histórico compartilhado.

Execute `nxa` no seu projeto, escolha **Free (Auto)** ou conecte um provedor e
depois experimente: *“Rastreie como este projeto inicia e me mostre onde adicionar um teste.”*
Use `:connect` ou `/connect` para adicionar um provedor e `:model` para alternar
entre modelos. No macOS e no Linux, `nxa sessions list` mostra as sessões salvas.

[Detalhes do instalador e alternativa para a beta](../../QUICKSTART.md#install-the-terminal) ·
[Compilar a partir do código-fonte](../../QUICKSTART.md#start-from-source)

### Desktop e downloads manuais

Escolha o pacote abaixo em [GitHub Releases](https://github.com/immane/nxa/releases).
Cada um inclui o terminal, o servidor com cliente Web incorporado e o Headless.

| Plataforma | Download | Iniciar |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | Arraste `nxa.app` para Aplicativos. Para o terminal, execute `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| Linux, x86_64 | `.tar.gz` | Na pasta `nxa-…` extraída, execute `python3 install.py "$HOME/.local/bin"`. Inicie `nxa tui` a partir da sua pasta de projeto mapeada. |
| Windows 11, x64 | `.zip` | Extraia o ZIP inteiro. Execute `.\nxa-cli.exe tui` no PowerShell ou abra `nxa.exe` para a beta de desktop com [WebView2 e MXC](../../packaging/windows/README.md). |

**Beta do Windows:** use o terminal em uma instalação nova. O iniciador de
desktop exige WebView2 e um componente MXC verificado. O download fixado do MXC
ainda não foi publicado. O terminal funciona sem o MXC.

### Execute o cliente Web localmente

Execute `nxa server` (`.\nxa-cli.exe server` no ZIP do Windows) e abra
[http://127.0.0.1:8471/](http://127.0.0.1:8471/) para explorar a interface.
O servidor inclui o cliente Web. Por padrão, as ferramentas do espaço de
trabalho ficam desativadas.

Para conversar, inclusive com **Free (Auto)**, defina `NXA_SERVER_TOKEN` com um
token hexadecimal aleatório de 64 caracteres. Inicie
`nxa server --auth-token-env NXA_SERVER_TOKEN` e digite o mesmo token em
**Configurações**. Isso autentica seu navegador no servidor local, não no
provedor de modelos. Veja [Configuração da Web](../design/14-web-client.md) para
ferramentas de projeto e permissões.

## Arquitetura

O terminal empacotado se comunica com um processo filho Headless privado via
stdio. O navegador e os aplicativos de desktop usam o servidor HTTP/SSE de
loopback. Ambos os caminhos usam `nxa-bootstrap` para montar o mesmo runtime,
responsável pela execução, pela política e pelo cancelamento.
[Como os transportes compartilham um único motor](../tasks/17-shared-engine-bootstrap.md)

```mermaid
flowchart TB
    TUI["TUI<br/>Apresentação do terminal"]
    Web["Web / aplicativo de desktop<br/>Navegador ou webview do sistema"]

    subgraph Transports["Adaptadores de transporte"]
        Headless["Adaptador stdio do Headless<br/>Pipes privados + quadros do nxa-wire"]
        Server["Adaptador HTTP/SSE do Server<br/>Loopback, autenticação, recursos Web estáticos"]
    end

    Bootstrap["nxa-bootstrap<br/>Configuração, credenciais, ferramentas, política, armazenamento"]
    Core["Núcleo de domínio<br/>Tipos, transições, contratos"]
    Runtime["Runtime do agente<br/>Política, ciclo de vida, cancelamento"]
    Context["Motor de contexto: nxa-context<br/>Estimativa, redução segura, projeção de memória"]
    Provider["Adaptadores de provedor<br/>Protocolo e roteamento direto/relay"]
    Tools["Adaptadores de execução de ferramentas"]
    Container["Crate de ambiente de contêineres<br/>Gateway, worker, alocação, ciclo de vida"]
    Store["nxa-session<br/>TUI padrão; servidor opcional"]
    Builtin["Ferramentas integradas de programação em Rust"]
    Bridge["Adaptador de plugins de comandos<br/>Manifesto + runtime em sandbox"]
    Plugins["Comandos locais instalados pelo usuário<br/>verificações, LSP, ponte MCP"]
    App["Host de aplicação opcional / SDK<br/>Python · Rust · TypeScript"]
    Extension["nxa-extensions<br/>Concessões com escopo, recibos, observação, protocolo"]

    TUI <-->|Comandos / eventos| Headless
    TUI -. "backend de desenvolvimento em processo" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Montagem da sessão| Runtime
    Bootstrap -. "composição de contêineres opcional" .-> Container
    Bootstrap -->|"Abre o armazenamento selecionado"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|Porta de provedor| Provider
    Runtime <-->|Porta de ferramentas| Tools
    Container -. "Executores de arquivos e comandos" .-> Tools
    Runtime <-->|Porta de armazenamento| Store
    Tools -->|Chamadas diretas| Builtin
    Tools --> Bridge
    Bridge -->|"argv limitado ou stdin"| Plugins
    App -. "filho stdio privado + SDK" .-> Headless
    App -. "HTTP/SSE com escopo" .-> Server
    Server -. "adaptador instalado pelo host<br/>desativado por padrão" .-> Extension
    Extension -.-> Core
```

<details>
<summary>Topologia de contêineres</summary>

A execução local é o padrão. Os pacotes para macOS e Linux incluem o backend de
contêineres para projetos que selecionam Docker explicitamente. O diagrama mostra
esse caminho integrado. Um [complemento experimental](../../extensions/apps/container/README.md#local-container-backend-companion)
exige uma build de host correspondente e um caminho de backend explícito. Se esse
backend não estiver disponível, o nxa interrompe a execução em vez de executar o
comando localmente.

```mermaid
flowchart LR
    Runtime["Bootstrap / runtime<br/>ferramentas locais ou de contêineres opcionais"]
    ContainerTools["Adaptadores de contêineres condicionados por features<br/>ferramentas de arquivos + host_exec"]
    Session["Alocação descartável ou gerenciada<br/>leases de execução, Plan / Build, quarentena"]
    Transport["Transporte limitado da Docker CLI"]
    Owner["Registro de estado exclusivo do proprietário<br/>fechamento seguro diante de restos"]
    Daemon["Docker Engine local<br/>ou VM do Docker Desktop"]
    Gateway["Contêiner Gateway<br/>nftables + DNS"]
    Workload["Contêiner de carga de trabalho Build ou Plan<br/>keeper + worker"]
    Workspace["Projetos de host selecionados<br/>principal + montagens adicionais explícitas"]

    Runtime -->|"seleção explícita de contêiner"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "compartilha namespace de rede" .-> Gateway
    Workspace -->|"bind somente leitura ou leitura/escrita"| Workload
```

</details>

<details>
<summary>Sequência de execução do agente</summary>

A sequência mostra a persistência habilitada; o ponto de verificação final não
implica execução retomável após falhas.

```mermaid
sequenceDiagram
    autonumber
    participant UI as Interface
    participant Runtime
    participant Provider
    participant Tool
    participant Store as Armazenamento de sessões

    UI->>Runtime: Enviar tarefa
    Runtime-->>UI: RunStarted

    loop Ciclo de modelo/ferramenta dentro dos limites
        Runtime->>Provider: Solicitar turno limitado
        loop Fragmentos em streaming
            Provider-->>Runtime: Deltas normalizados
            Runtime-->>UI: Texto / prévias em lotes
        end
        Provider-->>Runtime: Turno concluído

        opt O turno concluído solicita ferramentas
            loop Cada chamada na ordem declarada
                Runtime->>Runtime: Validar e autorizar
                opt Aprovação necessária
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Aprovar a chamada exata
                end
                opt Chamada persistente com efeitos colaterais
                    Runtime->>Store: Registrar intenção da operação
                    Store-->>Runtime: Durabilidade confirmada
                end
                Runtime->>Tool: Executar chamada com escopo
                Tool-->>Runtime: Resultado e estado dos efeitos
                Runtime->>Store: Registrar turno e resultado
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: Salvar ponto de verificação final
    Store-->>Runtime: Status da persistência
    Runtime-->>UI: RunFinished
```

</details>

### Extensões

- **Adicione ferramentas ao nxa.** Importe um manifesto de comando local em
  **Configurações → Plugins** na Web ou no desktop. Os
  [plugins opcionais](../../plugins/README.md) adicionam revisão de Git,
  verificações de projeto, obtenção de documentação, navegação LSP e uma ponte
  para ferramentas MCP stdio selecionadas.
  [Guia de plugins](../design/04-tool-plugins.md)
- **Construa uma aplicação em torno do nxa.** Os
  [SDKs de Python, Rust e TypeScript](../../extensions/README.md) usam o mesmo
  [protocolo](../../extensions/protocol/). Inicie um processo filho Headless
  privado ou conecte-se a um host confiável que habilite explicitamente o
  [controle HTTP/SSE com escopo](../contracts/07-extension-control.md). O host
  mantém o controle das credenciais, permissões e aprovações.
- **Experimente um aplicativo autônomo.** O
  [Goal](../../extensions/apps/goal/README.md) pede a um modelo que selecione
  testes e verifica se a seleção cobre os seus rótulos. Ele não executa os
  testes. Instale ou reverta o
  [pacote experimental Goal 1.0.0](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)
  de forma independente do nxa. Ele requer Node.js 22.18.0 ou mais recente no
  macOS ou Linux.

## Segurança e confiança

O servidor se vincula a loopback. Provedores configurados e ferramentas reais
exigem autenticação. Comandos locais exigem um sandbox do sistema operacional.
Use `--strict-tools` para confirmar mutações e comandos. A rede das ferramentas
está ativada por padrão e pode ser desativada independentemente do acesso ao
provedor. O cancelamento não desfaz alterações. A execução em contêineres é
experimental. [Segurança](../../SECURITY.md) ·
[Design de segurança](../design/06-security.md)

## Status do projeto

**v0.7.0-beta.0.** A série `0.6.x` concentra-se em
correções e compatibilidade. O controle de extensões no nível da aplicação
continua experimental e opcional. Veja as
[notas de lançamento](../releases/v0.6.0-beta.md), as
[verificações de plataforma e o registro do lançamento](../tasks/25-core-stabilization-and-modularization.md#25h--release-060-beta-and-freeze-criteria)
e o [guia de contribuição](../../CONTRIBUTING.md).

### Testes e evidências

[Guia de testes](../testing.md) · [Medições de desempenho](../measurements.md) ·
[Histórico de execuções do SWE-bench](../research/agent-benchmarks.md) ·
[Experimento de contexto de 16K](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### Visão

Mantenha o núcleo de execução pequeno e forneça aos modelos a evidência de que
precisam sem reproduzir uma transcrição cada vez maior. A estimativa e a
compactação de contexto estão implementadas; a
[IR semântica e memória inspirada em compiladores](../research/task-context-compiler.md)
continuam sendo pesquisa.

## Licença

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
