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
  <em>Pequeño por diseño.</em>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="disquete nxa etiquetado 1.44 MB" width="216" /><br />
  <strong>Una descarga para Mac. Cinco formas de ejecutarlo.</strong><br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Licencia: MIT" /></a>
  <a href="../tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.1--beta.2-orange.svg" alt="Etapa: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <strong>Español</strong> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

Un único runtime de Rust impulsa una terminal nativa, un cliente Web embebido y
lanzadores de escritorio nativos para macOS y Windows. Recibe respuestas del
modelo en streaming, trabaja en proyectos locales y retoma conversaciones
guardadas sin necesidad de una compilación de frontend independiente.

[Descargar](https://github.com/immane/nxa/releases) · [Inicio rápido](../../QUICKSTART.md) · [Documentación](../index.md) · [Pruebas](../testing.md)

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

[Free (Auto)](../../QUICKSTART.md#free-auto) permite usar modelos en línea sin clave.
El contexto se envía a Vireonix u OVHcloud. Vireonix puede usarlo para entrenar modelos.

Ejecuta `nxa` en tu proyecto. Si prefieres tu propio proveedor, selecciónalo, pega tu clave de API y pulsa
Intro. Ollama local no requiere clave. Usa `/connect` para añadir otro proveedor
y `:model` para cambiar de modelo. [Detalles del instalador y alternativa para la beta](../../QUICKSTART.md#install-the-terminal).

> Las herramientas de comandos independientes opcionales para revisión de Git,
> comprobaciones de proyectos, obtención de documentación, navegación de código
> multilingüe y un puente MCP se encuentran en
> [`plugins/`](../../plugins/README.md). El soporte experimental de extensiones
> a nivel de aplicación, el host de referencia Goal y los SDK de
> TypeScript/Python se encuentran en
> [`extensions/`](../../extensions/README.md).

## Véalo en acción

<p align="center">
  <img src="../images/demo.gif" alt="demostración de la terminal de nxa" width="45%" /> &nbsp; <img src="../images/tui.png" alt="demostración de la terminal de nxa" width="45%" />
  <br />
  <strong>Terminal</strong> — Un espacio de trabajo centrado en el teclado para programar y revisar cambios.
</p>

<p align="center">
  <img src="../images/web.png" alt="cliente web embebido de nxa" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="cliente web embebido de nxa" width="45%" />
  <br />
  <strong>Web &amp; escritorio</strong> — Un espacio de trabajo visual para proyectos, conversaciones y ajustes.
</p>

## Rápido y pequeño

| Lo que medimos | Resultado |
| --- | --- |
| Inicio en caliente de la TUI hasta la respuesta de entrada del compositor, mediana | **32.3 ms** en macOS arm64 · **12.4 ms** en Linux x86_64 |
| Compilación integrada local de macOS arm64 | **1,426,561 bytes** (~1.36 MiB) DMG, incluyendo APP / WEB / SERVER / CLI / TUI |

Las cifras de arranque proceden de 30 ejecuciones por host de referencia y
excluyen la latencia del modelo. El análisis de seguridad de macOS en la
primera ejecución se informa por separado. El tamaño del DMG es una medición
local, no una garantía para todas las compilaciones de versión.
[Evidencia de arranque](../tasks/04-m0-gates.md) · [Tamaños de paquetes y mediciones de compatibilidad](../measurements.md)

## Qué puedes hacer

- **Conecta un modelo.** Recibe respuestas en streaming con Chat Completions,
  OpenAI Responses o Anthropic Messages. Los preajustes de Web incluyen
  OpenCode Go, DeepSeek, OpenAI, Ollama, Anthropic y OpenRouter.
- **Trabaja en un proyecto.** Lee, busca y edita archivos; ejecuta comandos
  locales en un sandbox. Cambia al modo Plan de solo lectura para investigar.
- **Conserva una conversación.** Restaura el historial guardado en la TUI o en
  Web/escritorio con la persistencia del servidor activada. Restaurar el
  historial nunca reanuda la ejecución ni repite llamadas a herramientas.
- **Sigue trabajando mientras el agente se ejecuta.** En Web/escritorio, pon
  indicaciones en cola, orienta en el siguiente límite seguro de solicitud al
  modelo o haz una pregunta independiente con `/btw`. Las sesiones Build
  locales de Web/escritorio aptas pueden delegar exploración de solo lectura y,
  de forma predeterminada, Edit Helpers que aplican parches a archivos disjuntos
  con propiedad impuesta por el host; la TUI recopila explícitamente los
  resultados de los ayudantes de solo lectura.
- **Amplía con herramientas locales.** Web y escritorio pueden importar
  manifiestos JSON de comandos locales en Ajustes → Plugins. Las herramientas
  habilitadas se ejecutan en el sandbox existente del proyecto; las llamadas
  requieren aprobación de forma predeterminada, y las herramientas basadas en
  sesión pueden aprobarse para una tarea o para la sesión activa.
- **Añade navegación de código y herramientas MCP.** Las herramientas opcionales
  de Node.js añaden revisión de Git, comprobaciones de proyecto, obtención de
  documentación, navegación LSP multilingüe y un puente para herramientas MCP
  stdio seleccionadas, de un solo uso o basadas en sesión. No se incluyen ni se
  cargan automáticamente.
- **Integra nxa en una aplicación de confianza.** Un plano de control de
  extensiones instalado por el host y opcional (`nxa-extensions` más el
  adaptador HTTP/SSE opcional del servidor) proporciona concesiones opacas
  vinculadas a proyecto/modelo, recibos acotados, instantáneas,
  cola/orientación/cancelación, restauración explícita y observación de eventos
  proyectados. Está deshabilitado de forma predeterminada, no es una herramienta
  orientada al modelo y no expone ninguna superficie de aprobación.
- **Usa contenedores cuando sea necesario.** La ejecución en contenedores es
  opcional y experimental. La ejecución local es la predeterminada.

## Primeros pasos

Para la instalación manual, elige un paquete de [GitHub Releases](https://github.com/immane/nxa/releases).
Los tres incluyen la terminal, Server con Web embebido y Headless.

| Plataforma | Descarga | Inicio |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | Arrastra `nxa.app` a Aplicaciones. Para la terminal, ejecuta `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| Linux, x86_64 | `.tar.gz` | Extráelo, ejecuta `python3 install.py "$HOME/.local/bin"` y luego ejecuta `nxa tui`. Sin lanzador de escritorio. |
| Windows 11, x64 | `.zip` | Extrae todo el ZIP. Ejecuta `.\nxa-cli.exe tui` en PowerShell o abre `nxa.exe` para la beta de escritorio con [WebView2 y MXC](../../packaging/windows/README.md). |

**Beta de Windows:** usa la terminal en una instalación nueva. La descarga fijada
de MXC para el escritorio aún no está publicada, por lo que el inicio del
escritorio requiere una instalación verificada existente de ese componente.

Los archivos de código fuente y los hashes SHA-256 de los paquetes aparecen en la
página de versiones. Consulta el [Inicio rápido](../../QUICKSTART.md) para
compilaciones desde código fuente y configuración. En Unix, `nxa config` abre el
asistente de proveedor y modelo. Para usar el cliente del navegador, ejecuta
`nxa server` (Windows: `.\nxa-cli.exe server`) y abre
`http://127.0.0.1:8471/`. Las herramientas reales del proyecto requieren
configuración explícita; consulta [Configuración de Web](../design/14-web-client.md).

## Arquitectura

Un solo motor sirve a dos transportes. `nxa-bootstrap` resuelve la configuración,
las credenciales, las herramientas, la política y el almacén de sesiones
seleccionado; luego ensambla una sesión y devuelve su handle `nxa-runtime`. El
adaptador Server HTTP/SSE de loopback sirve al navegador y a la aplicación de
escritorio. Las compilaciones empaquetadas de la TUI impulsan un proceso Headless
hijo privado mediante el protocolo stdio de `nxa-wire`; las compilaciones
ordinarias de Cargo conservan el backend en proceso para desarrollo.

El núcleo define tipos y contratos. El runtime posee la ejecución y la política;
los transportes, proveedores, herramientas y almacenamiento se conectan mediante
interfaces estrechas. El crate opcional `nxa-extensions` posee el dominio de
extensiones neutral respecto al transporte: concesiones y recibos con alcance
emitidos por el host, proyección acotada de eventos, reconciliación y ayudantes
de protocolo cerrados. Su adaptador HTTP/SSE está aislado en Server y se
habilita solo mediante una API explícita del host; `nxa-headless` conserva su
perfil stdio v1 independiente y nunca instala ese plano de control. Las versiones
multicall actuales exponen un [`nxa run`](../../QUICKSTART.md#run-one-prompt-from-the-command-line)
en vivo y sin herramientas; los paquetes anteriores no. La entrada anterior
`nxa headless TASK` sigue siendo un ejecutor de pruebas con scripts. La
[tarea del motor compartido](../tasks/17-shared-engine-bootstrap.md) registra la
división de transportes y las etapas de empaquetado.

```mermaid
flowchart TB
    TUI["TUI<br/>Presentación de terminal"]
    Web["Web / aplicación de escritorio<br/>Navegador o webview del sistema"]

    subgraph Transports["Adaptadores de transporte"]
        Headless["Adaptador stdio de Headless<br/>Tuberías privadas + tramas de nxa-wire"]
        Server["Adaptador HTTP/SSE de Server<br/>Loopback, autenticación, recursos Web estáticos"]
    end

    Bootstrap["nxa-bootstrap<br/>Configuración, credenciales, herramientas, política, almacén"]
    Core["Núcleo de dominio<br/>Tipos, transiciones, contratos"]
    Runtime["Runtime del agente<br/>Política, ciclo de vida, cancelación"]
    Context["Motor de contexto: nxa-context<br/>Estimación, reducción segura, proyección de memoria"]
    Provider["Adaptadores de proveedor<br/>Protocolo y enrutamiento directo/relay"]
    Tools["Adaptadores de ejecución de herramientas"]
    Container["Crate de entorno de contenedores<br/>Gateway, worker, asignación, ciclo de vida"]
    Store["nxa-session<br/>TUI predeterminada; servidor opcional"]
    Builtin["Herramientas de programación Rust integradas"]
    Bridge["Adaptador de plugins de comandos<br/>Manifiesto + runtime en sandbox"]
    Plugins["Comandos locales instalados por el usuario<br/>comprobaciones, LSP, puente MCP"]
    App["Host de aplicación opcional / SDK<br/>TypeScript o Python, hijo privado o HTTP con alcance"]
    Extension["nxa-extensions<br/>Concesiones con alcance, recibos, observación, protocolo"]

    TUI <-->|Comandos / eventos| Headless
    TUI -. "backend de desarrollo en proceso" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Ensamblaje de sesión| Runtime
    Bootstrap -. "composición de contenedores opcional" .-> Container
    Bootstrap -->|"Abre el almacén seleccionado"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|Puerto de proveedor| Provider
    Runtime <-->|Puerto de herramientas| Tools
    Container -. "Ejecutores de archivos y comandos" .-> Tools
    Runtime <-->|Puerto de almacén| Store
    Tools -->|Llamadas directas| Builtin
    Tools --> Bridge
    Bridge -->|"argv acotado o stdin"| Plugins
    App -. "hijo stdio privado + SDK" .-> Headless
    App -. "HTTP/SSE con alcance" .-> Server
    Server -. "adaptador instalado por el host<br/>deshabilitado de forma predeterminada" .-> Extension
    Extension -.-> Core
```

<details>
<summary>Topología de contenedores</summary>

```mermaid
flowchart LR
    Runtime["Bootstrap / runtime<br/>herramientas locales o de contenedores opcionales"]
    ContainerTools["Adaptadores de contenedores condicionados por features<br/>herramientas de archivos + host_exec"]
    Session["Asignación desechable o administrada<br/>leases de ejecución, Plan / Build, cuarentena"]
    Transport["Transporte acotado de Docker CLI"]
    Owner["Registro de estado exclusivo del propietario<br/>cierre seguro ante restos"]
    Daemon["Docker Engine local<br/>o VM de Docker Desktop"]
    Gateway["Contenedor Gateway<br/>nftables + DNS"]
    Workload["Contenedor de carga de trabajo Build o Plan<br/>keeper + worker"]
    Workspace["Proyectos de host seleccionados<br/>principal + montajes adicionales explícitos"]

    Runtime -->|"selección explícita de contenedor"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "comparte namespace de red" .-> Gateway
    Workspace -->|"bind de solo lectura o lectura/escritura"| Workload
```

</details>

<details>
<summary>Secuencia de ejecución del agente</summary>

La secuencia muestra la persistencia habilitada; el punto de control final no
implica una ejecución reanudable tras un fallo.

```mermaid
sequenceDiagram
    autonumber
    participant UI as Interfaz
    participant Runtime
    participant Provider
    participant Tool
    participant Store as Almacén de sesiones

    UI->>Runtime: Enviar tarea
    Runtime-->>UI: RunStarted

    loop Ciclo de modelo/herramienta dentro de los límites
        Runtime->>Provider: Solicitar turno acotado
        loop Fragmentos en streaming
            Provider-->>Runtime: Deltas normalizados
            Runtime-->>UI: Texto / vistas previas por lotes
        end
        Provider-->>Runtime: Turno completado

        opt El turno completado solicita herramientas
            loop Cada llamada en el orden declarado
                Runtime->>Runtime: Validar y autorizar
                opt Se requiere aprobación
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Aprobar la llamada exacta
                end
                opt Llamada persistente con efectos secundarios
                    Runtime->>Store: Registrar intención de la operación
                    Store-->>Runtime: Durabilidad confirmada
                end
                Runtime->>Tool: Ejecutar llamada con alcance
                Tool-->>Runtime: Resultado y estado de efectos
                Runtime->>Store: Registrar turno y resultado
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: Guardar punto de control final
    Store-->>Runtime: Estado de la persistencia
    Runtime-->>UI: RunFinished
```

</details>

### Extensiones

Las herramientas integradas se ejecutan en proceso o dentro de la carga de
trabajo cuando se selecciona la ejecución en contenedores. Web y escritorio
pueden importar manifiestos de herramientas de comando locales en
**Ajustes → Plugins**. Los manifiestos v2 reciben JSON validado según esquema
por stdin, los plugins se ejecutan con un `TMPDIR` y un `HOME` privados, y macOS
puede conceder a un plugin v2 un directorio de runtime de solo lectura. Las
herramientas basadas en sesión pueden aprobarse una vez, para la tarea o para la
sesión activa. Las concesiones tienen alcance a una sola herramienta y no se
restauran desde el historial.

Las herramientas opcionales de Node.js en [`plugins/`](../../plugins/README.md)
añaden revisión de Git, comprobaciones de proyecto, obtención de documentación,
navegación LSP multilingüe y un puente para herramientas MCP stdio
seleccionadas. El núcleo no implementa soporte MCP general y no existe una API
de plugins para código del navegador; la automatización del navegador está
disponible mediante un servicio MCP seleccionado. Consulta la
[guía de plugins](../design/04-tool-plugins.md).

Para el control a nivel de aplicación, [`extensions/`](../../extensions/README.md)
separa el protocolo compartido neutral respecto al lenguaje del código
específico de cada lenguaje:

- [`extensions/protocol/`](../../extensions/protocol/) contiene el esquema
  versionado y los fixtures de conformidad/wire.
- [`extensions/typescript/`](../../extensions/typescript/README.md) contiene el
  SDK de TypeScript, el host y la política de referencia Goal, ayudantes
  deterministas de evidencia de programación/verificación y pruebas de Node.
- [`extensions/python/`](../../extensions/python/README.md) contiene el paquete
  Python `nxa_sdk` sin dependencias para sesiones hijas stdio privadas y
  HTTP/SSE con alcance, con pruebas solo de biblioteca estándar.

El crate experimental `nxa-extensions` es un dominio neutral respecto al
transporte para concesiones emitidas por el host y vinculadas a proyecto/modelo,
recibos acotados y un libro mayor duradero privado opcional, proyección y
reconciliación de eventos, y ayudantes de protocolo cerrados. Server posee
únicamente el adaptador HTTP/SSE opcional, habilitado mediante una API explícita
del host; está deshabilitado de forma predeterminada, no tiene CLI,
configuración ni ruta de activación como herramienta de modelo, y no expone
ninguna superficie de aprobación. `nxa-headless` conserva su perfil stdio v1
independiente. Las concesiones y los tokens permanecen solo en memoria; un host
de confianza puede abrir opcionalmente un libro mayor duradero privado para
recibos acotados y límites inferiores de generación. Las operaciones probadas
cubren creación/restauración de sesión, envío de solo lectura,
cola/orientación/cancelación, instantáneas y observación proyectada.

El ejemplo Goal se ejecuta como código local de primer plano de confianza sobre
un proceso Headless hijo privado de solo lectura con recuperación revisada
explícita y rotación de contexto. No es un sandbox ni un componente incluido, y
los ayudantes de manifiesto/evidencia son bloques de construcción respaldados
por pruebas en lugar de un cargador automático de terceros. Consulta el
[diseño de extensibilidad](../design/17-extensibility.md), el
[contrato de control](../contracts/07-extension-control.md) y el
[registro de tareas](../tasks/20-extensibility.md).

## Pruebas y evidencia

- **CI:** pruebas del workspace en macOS y Ubuntu, además de formato, Clippy,
  documentación y comprobaciones sin conexión de las herramientas de benchmark.
- **Comprobaciones separadas:** regresiones de Web, pruebas de plugins de
  comandos de Node y de extensiones de TypeScript, pruebas del SDK de Python,
  pruebas sin conexión de empaquetado de versiones y pruebas de humo del
  lanzador de macOS. Las comprobaciones de Docker que requieren un entorno
  aprovisionado son opcionales. Consulta la [guía de pruebas](../testing.md).
- **Cargas de trabajo medidas:** [evidencia de referencia M0](../tasks/04-m0-gates.md),
  [historial de ejecuciones de SWE-bench](../research/agent-benchmarks.md) y el
  [experimento de contexto de 16K](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments).
  Son resultados con alcance limitado, no una tasa de éxito global.

## Seguridad y confianza

El servidor se enlaza a loopback. Los proveedores configurados y las herramientas
reales requieren autenticación; la ejecución de comandos locales requiere un
sandbox del sistema operativo. El modo de desarrollo permite operaciones de
proyecto/temporales y pregunta antes del acceso externo; `--strict-tools`
también confirma mutaciones y comandos. Las aprobaciones de plugins por tarea y
por sesión están en memoria, tienen alcance a una sola herramienta y nunca se
restauran desde el historial. El control de extensiones a nivel de aplicación
está instalado por el host y es opcional: las concesiones son opacas, están
vinculadas a proyecto/modelo, caducan y se vuelven a comprobar antes del despacho
y la entrega; los eventos, el texto del modelo y las observaciones no pueden
instalar ni elevar una extensión, y no existe una superficie de aprobación de
extensiones. El host Goal es código de confianza del lado del operador, no un
sandbox para código hostil. La red de las herramientas está activada de forma
predeterminada y puede desactivarse independientemente del acceso del proveedor.
La cancelación no es una reversión, y la ejecución experimental en contenedores
no es un límite de aislamiento aprobado. Consulta [Seguridad](../../SECURITY.md)
y el [diseño de seguridad](../design/06-security.md).

## Estado del proyecto

**0.5.1-beta.2.** Las puertas M0–M4 con alcance definido están completas para sus
entornos de referencia registrados. La porción de extensibilidad M5 impulsada
por la demanda es experimental y opcional: el control de extensiones con alcance
instalado por el host, los fixtures de protocolo/SDK y el piloto Goal en
TypeScript y el SDK de Python están implementados y verificados localmente, no
un mercado de extensiones de terceros ni una garantía de aislamiento. No se
declara preparación para producción ni para seguridad.
[Estado de la migración](../tasks/08-architecture-migration.md) · [Contribuir](../../CONTRIBUTING.md)

### Visión

Mantén pequeño el núcleo de ejecución y da a los modelos la evidencia que
necesitan sin reproducir una transcripción cada vez mayor. La estimación y la
compactación de contexto están implementadas; la
[IR semántica y memoria inspirada en compiladores](../research/task-context-compiler.md)
siguen siendo investigación.

## Licencia

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
