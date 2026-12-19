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
  <strong>Nano eXecution Agent</strong><br />
  <em>Pequeno por design.</em>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="disquete nxa rotulado 1.44 MB" width="216" /><br />
  <strong>Um download para Mac. Cinco formas de executar.</strong><br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Licença: MIT" /></a>
  <a href="../tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.1--beta.2-orange.svg" alt="Estágio: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <strong>Português (Brasil)</strong>
</p>

# nxa

Um único runtime em Rust alimenta um terminal nativo, um cliente Web
incorporado e iniciadores nativos de desktop para macOS e Windows. Receba
respostas de modelo em streaming, trabalhe em projetos locais e retome
conversas salvas sem precisar de uma compilação de frontend separada.

[Baixar](https://github.com/immane/nxa/releases) · [Início rápido](../../QUICKSTART.md) · [Documentação](../index.md) · [Testes](../testing.md)

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

[Free (Auto)](../../QUICKSTART.md#free-auto) permite usar modelos online sem chave.
O contexto é enviado à Vireonix ou à OVHcloud. A Vireonix pode usá-lo para treinar modelos.

Execute `nxa` no seu projeto. Se preferir usar seu próprio provedor, selecione-o, cole sua chave de API e
pressione Enter. O Ollama local dispensa a chave. Use `/connect` para adicionar
outro provedor e `:model` para trocar de modelo. [Detalhes do instalador e alternativa para a beta](../../QUICKSTART.md#install-the-terminal).

> As ferramentas de linha de comando autônomas opcionais para revisão de Git,
> verificações de projeto, obtenção de documentação, navegação de código
> multilíngue e uma ponte MCP ficam em
> [`plugins/`](../../plugins/README.md). O suporte experimental a extensões no
> nível da aplicação, o host de referência Goal e os SDKs de TypeScript/Python
> ficam em [`extensions/`](../../extensions/README.md).

## Veja em ação

<p align="center">
  <img src="../images/demo.gif" alt="demonstração do terminal nxa" width="45%" /> &nbsp; <img src="../images/tui.png" alt="demonstração do terminal nxa" width="45%" />
  <br />
  <strong>Terminal</strong> — Um espaço de trabalho focado em teclado para programar e revisar mudanças.
</p>

<p align="center">
  <img src="../images/web.png" alt="cliente web incorporado do nxa" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="cliente web incorporado do nxa" width="45%" />
  <br />
  <strong>Web &amp; desktop</strong> — Um espaço de trabalho visual para projetos, conversas e configurações.
</p>

## Rápido e pequeno

| O que medimos | Resultado |
| --- | --- |
| Inicialização a quente da TUI até a resposta de entrada no compositor, mediana | **32.3 ms** no macOS arm64 · **12.4 ms** no Linux x86_64 |
| Build integrado local para macOS arm64 | **1,426,561 bytes** (~1.36 MiB) DMG, incluindo APP / WEB / SERVER / CLI / TUI |

Os números de inicialização vêm de 30 execuções por host de referência e excluem
a latência do modelo. A verificação de segurança do macOS na primeira execução
é relatada separadamente. O tamanho do DMG é uma medição local, não uma garantia
para todos os builds de lançamento.
[Evidência de inicialização](../tasks/04-m0-gates.md) · [Tamanhos de pacotes e medições de compatibilidade](../measurements.md)

## O que você pode fazer

- **Conecte um modelo.** Receba respostas em streaming com Chat Completions,
  OpenAI Responses ou Anthropic Messages. As predefinições da Web incluem
  OpenCode Go, DeepSeek, OpenAI, Ollama, Anthropic e OpenRouter.
- **Trabalhe em um projeto.** Leia, pesquise e edite arquivos; execute comandos
  locais em sandbox. Mude para o modo Plan somente leitura para investigar.
- **Mantenha uma conversa.** Restaure o histórico salvo na TUI ou na
  Web/desktop com a persistência do servidor ativada. Restaurar o histórico
  nunca retoma a execução nem repete chamadas de ferramentas.
- **Continue trabalhando enquanto o agente é executado.** Na Web/desktop,
  enfileire prompts, oriente no próximo limite seguro de solicitação ao modelo
  ou faça uma pergunta avulsa com `/btw`. Sessões Build locais elegíveis na
  Web/desktop podem delegar exploração somente leitura e, por padrão, Edit
  Helpers que aplicam patches em arquivos disjuntos com propriedade imposta pelo
  host; a TUI coleta explicitamente os resultados dos auxiliares somente
  leitura.
- **Estenda com ferramentas locais.** A Web e o desktop podem importar
  manifestos JSON de comandos locais em Configurações → Plugins. As ferramentas
  habilitadas são executadas no sandbox existente do projeto; as chamadas exigem
  aprovação por padrão, e ferramentas baseadas em sessão podem ser aprovadas
  para uma tarefa ou para a sessão ativa.
- **Adicione navegação de código e ferramentas MCP.** Ferramentas opcionais em
  Node.js adicionam revisão de Git, verificações de projeto, obtenção de
  documentação, navegação LSP multilíngue e uma ponte para ferramentas MCP
  stdio selecionadas, avulsas ou baseadas em sessão. Elas não são incluídas nem
  carregadas automaticamente.
- **Incorpore o nxa em uma aplicação confiável.** Um plano de controle de
  extensões instalado pelo host e opcional (`nxa-extensions` mais o adaptador
  HTTP/SSE opcional do servidor) fornece concessões opacas vinculadas a
  projeto/modelo, recibos limitados, snapshots, fila/orientação/cancelamento,
  restauração explícita e observação de eventos projetados. Ele fica desativado
  por padrão, não é uma ferramenta voltada ao modelo e não expõe nenhuma
  superfície de aprovação.
- **Use contêineres quando necessário.** A execução em contêineres é opcional e
  experimental. A execução local é o padrão.

## Como começar

Para instalação manual, escolha um pacote em [GitHub Releases](https://github.com/immane/nxa/releases).
Os três incluem o terminal, Server com Web incorporado e Headless.

| Plataforma | Download | Iniciar |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | Arraste `nxa.app` para Aplicativos. Para o terminal, execute `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| Linux, x86_64 | `.tar.gz` | Extraia-o, execute `python3 install.py "$HOME/.local/bin"` e depois execute `nxa tui`. Sem iniciador de desktop. |
| Windows 11, x64 | `.zip` | Extraia o ZIP inteiro. Execute `.\nxa-cli.exe tui` no PowerShell ou abra `nxa.exe` para a beta de desktop com [WebView2 e MXC](../../packaging/windows/README.md). |

**Beta do Windows:** use o terminal em uma instalação nova. O download fixado do
MXC para o desktop ainda não foi publicado, portanto a inicialização do desktop
exige uma instalação verificada existente desse componente.

Os arquivos de código-fonte e os hashes SHA-256 dos pacotes estão listados na
página de releases. Veja o [Início rápido](../../QUICKSTART.md) para builds a
partir do código-fonte e configuração. No Unix, `nxa config` abre o assistente
de provedor e modelo. Para usar o cliente do navegador, execute `nxa server`
(Windows: `.\nxa-cli.exe server`) e abra `http://127.0.0.1:8471/`. Ferramentas
reais de projeto exigem configuração explícita; veja
[Configuração da Web](../design/14-web-client.md).

## Arquitetura

Um único motor atende a dois transportes. `nxa-bootstrap` resolve configuração,
credenciais, ferramentas, política e o armazenamento de sessões selecionado,
depois monta uma sessão e devolve seu handle `nxa-runtime`. O adaptador Server
HTTP/SSE de loopback atende ao navegador e ao aplicativo de desktop. Builds
empacotados da TUI controlam um processo Headless filho privado pelo protocolo
stdio em `nxa-wire`; builds comuns do Cargo mantêm o backend em processo para
desenvolvimento.

O núcleo define tipos e contratos. O runtime é responsável pela execução e pela
política; transportes, provedores, ferramentas e armazenamento se conectam por
interfaces estreitas. O crate opcional `nxa-extensions` é responsável pelo
domínio de extensões neutro em relação ao transporte: concessões e recibos com
escopo emitidos pelo host, projeção limitada de eventos, reconciliação e
auxiliares de protocolo fechados. Seu adaptador HTTP/SSE fica isolado no Server
e é habilitado apenas por uma API explícita do host; `nxa-headless` mantém seu
perfil stdio v1 separado e nunca instala esse plano de controle. As versões
multicall atuais expõem um [`nxa run`](../../QUICKSTART.md#run-one-prompt-from-the-command-line)
ativo e sem ferramentas; pacotes mais antigos não. A entrada mais antiga
`nxa headless TASK` continua sendo um executor de testes com scripts. A
[tarefa do motor compartilhado](../tasks/17-shared-engine-bootstrap.md) registra
a divisão de transportes e as etapas de empacotamento.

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
    App["Host de aplicação opcional / SDK<br/>TypeScript ou Python, filho privado ou HTTP com escopo"]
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

Ferramentas integradas são executadas no processo ou dentro da carga de
trabalho quando a execução em contêineres é selecionada. A Web e o desktop podem
importar manifestos de ferramentas de comando locais em
**Configurações → Plugins**. Manifestos v2 recebem JSON validado por esquema em
stdin, plugins são executados com `TMPDIR` e `HOME` privados, e o macOS pode
conceder a um plugin v2 um diretório de runtime somente leitura. Ferramentas
baseadas em sessão podem ser aprovadas uma vez, para a tarefa ou para a sessão
ativa. As concessões têm escopo de uma única ferramenta e não são restauradas do
histórico.

As ferramentas opcionais em Node.js em [`plugins/`](../../plugins/README.md)
adicionam revisão de Git, verificações de projeto, obtenção de documentação,
navegação LSP multilíngue e uma ponte para ferramentas MCP stdio selecionadas.
O núcleo não implementa suporte MCP geral, e não há API de plugins para código
do navegador; a automação do navegador está disponível por meio de um serviço
MCP selecionado. Veja o [guia de plugins](../design/04-tool-plugins.md).

Para controle no nível da aplicação, [`extensions/`](../../extensions/README.md)
separa o protocolo compartilhado neutro em relação à linguagem do código
específico de cada linguagem:

- [`extensions/protocol/`](../../extensions/protocol/) contém o esquema
  versionado e os fixtures de conformidade/wire.
- [`extensions/typescript/`](../../extensions/typescript/README.md) contém o SDK
  de TypeScript, o host e a política de referência Goal, auxiliares
  determinísticos de evidência de programação/verificação e testes em Node.
- [`extensions/python/`](../../extensions/python/README.md) contém o pacote
  Python `nxa_sdk` sem dependências para sessões filhas stdio privadas e
  HTTP/SSE com escopo, com testes apenas da biblioteca padrão.

O crate experimental `nxa-extensions` é um domínio neutro em relação ao
transporte para concessões emitidas pelo host e vinculadas a projeto/modelo,
recibos limitados e um livro-razão durável privado opcional, projeção e
reconciliação de eventos, e auxiliares de protocolo fechados. O Server detém
apenas o adaptador HTTP/SSE opcional, habilitado por uma API explícita do host;
fica desativado por padrão, não tem CLI, configuração nem caminho de ativação
como ferramenta de modelo, e não expõe nenhuma superfície de aprovação.
`nxa-headless` mantém seu perfil stdio v1 separado. Concessões e tokens
permanecem apenas em memória; um host confiável pode abrir opcionalmente um
livro-razão durável privado para recibos limitados e limites inferiores de
geração. As operações testadas cobrem criação/restauração de sessão, envio
somente leitura, fila/orientação/cancelamento, snapshots e observação
projetada.

O exemplo Goal é executado como código local em primeiro plano confiável sobre
um processo Headless filho privado somente leitura, com recuperação revisada
explícita e rotação de contexto. Não é um sandbox nem um componente incluído, e
os auxiliares de manifesto/evidência são blocos de construção respaldados por
testes, em vez de um carregador automático de terceiros. Veja o
[design de extensibilidade](../design/17-extensibility.md), o
[contrato de controle](../contracts/07-extension-control.md) e o
[registro de tarefas](../tasks/20-extensibility.md).

## Testes e evidências

- **CI:** testes do workspace em macOS e Ubuntu, além de formatação, Clippy,
  documentação e verificações offline das ferramentas de benchmark.
- **Verificações separadas:** regressões da Web, testes de plugins de comandos
  em Node e de extensões em TypeScript, testes do SDK Python, testes offline de
  empacotamento de releases e testes de fumaça do iniciador do macOS.
  Verificações do Docker que exigem um ambiente provisionado são opcionais. Veja
  o [guia de testes](../testing.md).
- **Cargas de trabalho medidas:** [evidência de referência M0](../tasks/04-m0-gates.md),
  [histórico de execuções do SWE-bench](../research/agent-benchmarks.md) e o
  [experimento de contexto de 16K](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments).
  São resultados com escopo limitado, não uma taxa de sucesso geral.

## Segurança e confiança

O servidor se vincula a loopback. Provedores configurados e ferramentas reais
exigem autenticação; a execução de comandos locais exige um sandbox do sistema
operacional. O modo de desenvolvimento permite operações de projeto/temporárias
e pergunta antes do acesso externo; `--strict-tools` também confirma mutações e
comandos. Aprovações de plugins por tarefa e por sessão ficam em memória, têm
escopo de uma única ferramenta e nunca são restauradas do histórico. O controle
de extensões no nível da aplicação é instalado pelo host e opcional: as
concessões são opacas, vinculadas a projeto/modelo, expiram e são verificadas
novamente antes do despacho e da entrega; eventos, texto do modelo e observações
não podem instalar nem elevar uma extensão, e não há superfície de aprovação de
extensões. O host Goal é código confiável do lado do operador, não um sandbox
para código hostil. A rede das ferramentas está ativada por padrão e pode ser
desativada independentemente do acesso ao provedor. O cancelamento não é
rollback, e a execução experimental em contêineres não é um limite de
isolamento aprovado. Veja [Segurança](../../SECURITY.md) e o
[design de segurança](../design/06-security.md).

## Status do projeto

**0.5.1-beta.2.** As portas M0–M4 com escopo definido estão concluídas para seus
ambientes de referência registrados. A fatia de extensibilidade M5 orientada à
demanda é experimental e opcional: controle de extensões com escopo instalado
pelo host, fixtures de protocolo/SDK, e o piloto Goal em TypeScript e o SDK
Python estão implementados e verificados localmente, não um marketplace de
extensões de terceiros nem uma garantia de isolamento. Não se declara prontidão
para produção nem para segurança.
[Status da migração](../tasks/08-architecture-migration.md) · [Contribuir](../../CONTRIBUTING.md)

### Visão

Mantenha o núcleo de execução pequeno e forneça aos modelos a evidência de que
precisam sem reproduzir uma transcrição cada vez maior. A estimativa e a
compactação de contexto estão implementadas; a
[IR semântica e memória inspirada em compiladores](../research/task-context-compiler.md)
continuam sendo pesquisa.

## Licença

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
