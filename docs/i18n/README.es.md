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
  <strong>Ejecuta agentes donde quieras.</strong><br />
  De computadoras pequeñas a los navegadores.
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">Prueba el Playground</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">Descargar</a> ·
  <a href="#primeros-pasos">Instalar la CLI</a> ·
  <a href="../index.md">Documentación</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="disquete nxa etiquetado 1.44 MB" width="216" /><br />
  <strong>Un agente de programación que cabe en un disquete.</strong><br />
  Una imagen de disco para Mac de 1.39 MiB. Cinco formas de ejecutarlo.<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Licencia: MIT" /></a>
  <a href="../releases/v0.6.0-beta.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="Etapa: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <a href="README.fr.md">Français</a> · <strong>Español</strong> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

Pide a nxa que rastree un error, explique un código base o haga un cambio y
ejecute las comprobaciones. En la terminal, pulsa **Tab** para alternar entre
**Plan** y **Build**. En el cliente Web, elige **Solo lectura** para investigar
sin ediciones ni comandos. El mismo runtime de Rust impulsa ambas interfaces y
las aplicaciones de escritorio.

**[v0.6.0-beta está publicada](https://github.com/immane/nxa/releases/tag/v0.6.0-beta).** En macOS y Linux, puedes
inspeccionar un proyecto, editar varios archivos, ejecutar comprobaciones y
corregir fallos sin instalar Docker, plugins ni un SDK. Actualizar desde la
v0.5.4-beta.1 conserva tu configuración, tus sesiones guardadas y tus permisos
de plugins.

## Véalo en acción

<p align="center">
  <img src="../images/demo.gif" alt="demostración de la terminal de nxa" width="45%" /> &nbsp; <img src="../images/tui.png" alt="espacio de trabajo de terminal de nxa" width="45%" />
  <br />
  <strong>Terminal</strong> — Un espacio de trabajo centrado en el teclado para programar y revisar cambios.
</p>

<p align="center">
  <img src="../images/web.png" alt="cliente web embebido de nxa" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="ajustes de apariencia de nxa" width="45%" />
  <br />
  <strong>Web &amp; escritorio</strong> — Un espacio de trabajo visual para proyectos, conversaciones y ajustes.
</p>

## Prueba el Playground

**[Abrir el Playground →](https://nxa.lam.wiki/#demo)** · No requiere instalación.

Una VM de Linux arranca en tu pestaña del navegador. **App**, **Terminal**,
**Archivos**, **Shell** y **Vista previa** comparten un mismo espacio de
trabajo. En App o Terminal, elige **Free (Auto)** para empezar sin clave de API
y luego pega esta indicación:

> Crea un temporizador de concentración en `site/index.html` con una cuenta
> atrás de 25 minutos, botones de inicio, pausa y reinicio, y un anillo de
> progreso. Usa un solo archivo HTML.

Abre **Vista previa** para probar el temporizador, inspecciona el código en
**Archivos** y luego pide a nxa que añada un descanso de cinco minutos. Como
ejemplo del lado del servidor, pídele que guarde las sesiones completadas con
un [endpoint `.qjs` de QuickJS](../../website/README.md). Usa **Guardar** en la
barra de herramientas del Playground para conservar un punto de control en
este navegador.

El código se ejecuta en la VM del navegador. Las solicitudes al modelo van al
proveedor seleccionado. [Free (Auto)](../../QUICKSTART.md#free-auto) envía el
contexto de la conversación, el código y los resultados de las herramientas a
Kilo o Vireonix, que pueden registrarlos o usarlos para entrenar modelos.

<details>
<summary>Arquitectura del Playground · ¿Qué se ejecuta en tu navegador?</summary>

```mermaid
flowchart TB
    subgraph Browser["Pestaña del navegador"]
        Views["App · Terminal · Archivos · Shell · Vista previa"]
        Worker["Worker de WebVM · v86"]
        Storage[("Puntos de control locales<br/>OPFS + IndexedDB")]
        Bridge["Puente del proveedor"]

        subgraph Linux["Linux invitado"]
            Agent["nxa-webvm-agent"]
            NXA["nxa server · TUI + Headless"]
            Shell["Shell"]
            Site["Servidor de vista previa · QuickJS"]
            Files[("Archivos compartidos · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"Solicitudes de la interfaz y E/S de terminal"| Worker
        Worker <-->|"Guardar y restaurar"| Storage
        Worker <-->|"Canales de consola virtual"| Agent
        Worker <-->|"Solicitudes y respuestas del modelo"| Bridge
    end

    Bridge <-->|"HTTPS · streaming"| Provider["Proveedor de modelo seleccionado"]
```

[Explora los canales de WebVM y los límites del runtime](../../website/README.md#runtime-boundaries)

</details>

## Rápido y pequeño

| Medición | Resultado |
| --- | --- |
| [DMG de Apple Silicon, v0.6.0-beta publicada](https://github.com/immane/nxa/releases/tag/v0.6.0-beta) | **1,453,034 bytes** — la App, el cliente Web, el servidor, la CLI y la TUI caben en un disquete de 1.44 MB. |
| [Servidor local, medición del candidato 0.6.0-beta](../measurements.md#task-25-combined-macos-builds) | **18.5 ms** de mediana desde el lanzamiento hasta la primera comprobación de estado satisfactoria en siete inicios · **7.53 MiB** de RSS mediana en reposo. No se configuró ningún proveedor de modelo. |
| [Arranque en caliente de la terminal, compilaciones de referencia M0](../tasks/04-m0-gates.md) | **12.4 ms** en Linux x86_64 · **32.3 ms** en macOS arm64. Mediana del tiempo hasta la primera respuesta de entrada en 30 lanzamientos por host, sin incluir la latencia del modelo. |
| TUI + Headless tras 10 turnos en una VM local del Playground | **3.35 MiB** de tamaño de conjunto proporcional (PSS) · **7.63 MiB** de tamaño de conjunto residente (RSS) sumado. |

<details>
<summary>Qué incluyen las cifras de memoria</summary>

Ejecutamos nxa v0.5.2-beta.0 en una WebVM Linux de 128 MiB en Chrome usando el
modelo `kilo-auto/free` de Kilo. Después de nueve indicaciones aritméticas breves
y una tarea de lectura de archivos, `/proc/<pid>/smaps_rollup` informó de
1,794 KiB de PSS para la TUI y 1,634 KiB para su proceso hijo Headless. Eso es
**230 KiB más** en total que justo después de seleccionar el modelo.

PSS divide las páginas compartidas entre procesos. Sumar RSS cuenta las páginas
compartidas más de una vez. Son lecturas al final de la ejecución de esos dos
procesos, no el uso máximo ni el coste de memoria de Chrome, el emulador o el
servidor Web. Historiales más largos y herramientas más grandes pueden usar más
memoria.

[Más mediciones y metodología](../measurements.md)

</details>

## Teléfonos y computadoras pequeñas

**Teléfonos y tabletas.** En pantallas estrechas, el cliente Web guarda la
barra lateral en un cajón y te permite cambiar de proyecto desde el cuadro de
mensaje. Para acceder a nxa ejecutándose en otra máquina, necesitarás un túnel
seguro hasta ese host. El [servidor local](#ejecuta-el-cliente-web-en-local)
solo escucha en loopback.

**Raspberry Pi.** Hemos probado nxa tanto en la **Raspberry Pi Zero W v1.1**
como en la **Raspberry Pi 3 B+**. Las versiones actuales no incluyen un binario
para Raspberry Pi.

En nuestra [prueba con la Pi 3 B+](../measurements.md#raspberry-pi-3-compatibility-probe),
una compilación personalizada de ARMv7 de la v0.3.0-alpha completó una
ejecución de 11 turnos con 13 llamadas a herramientas en una placa con 927 MiB
de RAM. La Pi ejecutó el agente y las herramientas mientras un proveedor remoto
ejecutaba el modelo. El servidor usó **3.58 MiB de RSS en reposo**.

En la Pi Zero W, dos sesiones en vivo construyeron y localizaron
[Microcosm](https://github.com/immane/microcosm), una simulación de civilización inspirada en WorldBox
con un motor C++17 sin dependencias y un cliente Canvas/Web. La
[sesión original de programación en vivo de 201 turnos](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)
tardó 6h15m (6h47m de tiempo total de sesión tras reanudarla manualmente una vez después de un tiempo
de espera del proveedor), con la TUI cerca de 10.6 MiB RSS y el servicio del juego en 4.9 MiB.

<details>
<summary>Un segundo seguimiento de i18n · Métricas, hallazgos y video de demostración</summary>

Un segundo [seguimiento de i18n](../measurements.md#i18n-follow-up-2026-12-26) añadió una interfaz en
inglés por defecto y conmutable al chino en 2h32m52s (289 turnos, más una continuación de reinicio de
2m57s para ponerla en producción), lo que llevó el proyecto a ~11.3k líneas de código C++ y Web y el
costo total estimado del proveedor para ambas sesiones a ~$1.10 a precios de lista. Las mediciones
también registran la presión de swap por compilación en el dispositivo, las comprobaciones con
navegador headless y los problemas del harness que revelaron estas ejecuciones: un tiempo de espera
de 600 s sin reintento automático, un servicio en vivo desactualizado tras la ejecución de i18n y una
prueba smoke con DOM falso que quedó colgada unos 32 minutos.

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — creado y localizado por nxa en una Raspberry Pi Zero W · <a href="https://github.com/immane/microcosm">código fuente</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">MP4 1080p (48.8 s)</a></sub>
</p>

</details>

## Qué puedes hacer

- **Revisa un cambio.** Busca en un proyecto, sigue una llamada entre archivos
  y ejecuta comprobaciones con comandos en sandbox. Pide a nxa que explique el
  diff antes de editar.
- **Elige tu modelo.** Usa Free, conecta un proveedor como DeepSeek, OpenAI,
  Anthropic u OpenRouter, o ejecuta [Ollama en local](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end).
- **Sigue trabajando durante una ejecución.** En Web y escritorio, pon en cola
  una indicación de seguimiento, orienta el siguiente turno o haz una pregunta
  independiente con `/btw`. En proyectos locales compatibles, los Helpers pueden
  explorar en paralelo o editar archivos distintos.
- **Comprueba un comando en segundo plano.** En una nueva sesión de desarrollo
  local en macOS o Linux, usa `/tasks` en Web o en la TUI empaquetada para leer
  la salida reciente o detener un comando. Esta versión corrige un error que
  podía perder bytes cuando varios comandos producían salida a la vez.
- **Retoma donde lo dejaste.** En macOS, cierra una conversación en la App y
  continúa en la TUI. Restaurar una sesión nunca repite llamadas a herramientas.
- **Automatiza una tarea.** Envía una [indicación sin herramientas](../../QUICKSTART.md#run-one-prompt-from-the-command-line)
  con `nxa run "Explain HTTP 429"`, o controla una sesión Headless desde [Python](../../extensions/sdk/python/README.md), [Rust](../../extensions/sdk/rust/README.md)
  o [TypeScript](../../extensions/sdk/typescript/README.md).

## Primeros pasos

**¿Actualizas en macOS o Linux?** [Lee primero las notas de la versión](../releases/v0.6.0-beta.md).
Los instaladores de abajo descargan `v0.6.0-beta` y conservan tu configuración,
tus sesiones guardadas y tus permisos de plugins desde la v0.5.4-beta.1. Si
actualizas desde la v0.5.2-beta.4 o una versión anterior, lee primero la
[guía de actualización](../releases/v0.5.2-beta.1.md). El script de migración
independiente era solo para macOS y ya se ha eliminado.
Para la revisión 5 o anterior, [haz una copia de seguridad de las sesiones y empieza de cero](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion).
Las instantáneas antiguas no se importan ni se convierten.

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

En macOS y Linux, el instalador coloca `nxa` en `~/.local/bin`. Antes de
iniciar la TUI, registra la carpeta de tu proyecto en el catálogo de proyectos
del servidor o [asigna el espacio de trabajo predeterminado en `tui.json`](../../QUICKSTART.md#tui-shared-and-local-saved-sessions).
La TUI necesita esta asignación para abrir el historial compartido.

Ejecuta `nxa` en tu proyecto, elige **Free (Auto)** o conecta un proveedor y
luego prueba: *“Rastrea cómo arranca este proyecto y muéstrame dónde añadir una prueba.”*
Usa `:connect` o `/connect` para añadir un proveedor y `:model` para cambiar de
modelo. En macOS y Linux, `nxa sessions list` muestra las sesiones guardadas.

[Detalles del instalador y alternativa para la beta](../../QUICKSTART.md#install-the-terminal) ·
[Compilar desde código fuente](../../QUICKSTART.md#start-from-source)

### Descargas de escritorio y manuales

Elige el paquete de abajo en [GitHub Releases](https://github.com/immane/nxa/releases).
Cada uno incluye la terminal, el servidor con el cliente Web embebido y Headless.

| Plataforma | Descarga | Inicio |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | Arrastra `nxa.app` a Aplicaciones. Para la terminal, ejecuta `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| Linux, x86_64 | `.tar.gz` | En el directorio extraído `nxa-…`, ejecuta `python3 install.py "$HOME/.local/bin"`. Inicia `nxa tui` desde tu carpeta de proyecto asignada. |
| Windows 11, x64 | `.zip` | Extrae todo el ZIP. Ejecuta `.\nxa-cli.exe tui` en PowerShell o abre `nxa.exe` para la beta de escritorio con [WebView2 y MXC](../../packaging/windows/README.md). |

**Beta de Windows:** usa la terminal en una instalación nueva. El lanzador de
escritorio requiere WebView2 y un componente MXC verificado. La descarga fijada
de MXC aún no está publicada. La terminal funciona sin MXC.

### Ejecuta el cliente Web en local

Ejecuta `nxa server` (`.\nxa-cli.exe server` en el ZIP de Windows) y abre
[http://127.0.0.1:8471/](http://127.0.0.1:8471/) para explorar la interfaz.
El servidor incluye el cliente Web. De forma predeterminada, las herramientas
del espacio de trabajo están desactivadas.

Para chatear, incluido con **Free (Auto)**, define `NXA_SERVER_TOKEN` como un
token hexadecimal aleatorio de 64 caracteres. Inicia `nxa server --auth-token-env NXA_SERVER_TOKEN`
e introduce el mismo token en **Ajustes**.
Esto autentica tu navegador ante el servidor local, no ante el proveedor del modelo.
Consulta [Configuración de Web](../design/14-web-client.md) para las
herramientas de proyecto y los permisos.

## Arquitectura

La terminal empaquetada se comunica con un proceso hijo Headless privado mediante
stdio. El navegador y las aplicaciones de escritorio usan el servidor HTTP/SSE de
loopback. Ambas rutas usan `nxa-bootstrap` para ensamblar el mismo runtime, que
posee la ejecución, la política y la cancelación.
[Cómo comparten un mismo motor los transportes](../tasks/17-shared-engine-bootstrap.md)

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
    App["Host de aplicación opcional / SDK<br/>Python · Rust · TypeScript"]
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

La ejecución local es el modo predeterminado. Los paquetes para macOS y Linux
incluyen el backend de contenedores para proyectos que seleccionan Docker
explícitamente. El diagrama muestra esta ruta integrada. Un [complemento experimental](../../extensions/apps/container/README.md#local-container-backend-companion)
requiere una compilación del host que coincida y una ruta explícita al backend.
Si ese backend no está disponible, nxa se detiene en lugar de ejecutar el comando
localmente.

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

- **Añade herramientas a nxa.** Importa un manifiesto de comando local en
  **Ajustes → Plugins** en Web o escritorio. Los [plugins opcionales](../../plugins/README.md)
  añaden revisión de Git, comprobaciones de proyecto, consulta de documentación,
  navegación LSP y un puente para herramientas MCP stdio seleccionadas.
  [Guía de plugins](../design/04-tool-plugins.md)
- **Construye una aplicación en torno a nxa.** Los
  [SDK de Python, Rust y TypeScript](../../extensions/README.md) usan el mismo
  [protocolo](../../extensions/protocol/). Inicia un proceso hijo Headless privado
  o conéctate a un host de confianza que habilite explícitamente el
  [control HTTP/SSE con alcance](../contracts/07-extension-control.md). El host
  conserva el control de las credenciales, los permisos y las aprobaciones.
- **Prueba una aplicación independiente.** [Goal](../../extensions/apps/goal/README.md)
  pide a un modelo que seleccione pruebas y verifica que la selección cubra tus
  etiquetas. No ejecuta las pruebas. Instala el
  [paquete experimental Goal 1.0.0](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)
  de forma independiente de nxa o vuelve a una versión anterior. Requiere
  Node.js 22.18.0 o posterior en macOS o Linux.

## Seguridad y confianza

El servidor se enlaza a loopback. Los proveedores configurados y las herramientas
reales requieren autenticación. Los comandos locales requieren un sandbox del
sistema operativo. Usa `--strict-tools` para confirmar mutaciones y comandos.
La red de las herramientas está activada de forma predeterminada y puede
desactivarse independientemente del acceso del proveedor. La cancelación no
deshace los cambios. La ejecución en contenedores es experimental.
[Seguridad](../../SECURITY.md) · [Diseño de seguridad](../design/06-security.md)

## Estado del proyecto

**v0.7.0-beta.0.** La serie `0.6.x` se centra en
correcciones y compatibilidad. El control de extensiones a nivel de aplicación
sigue siendo experimental y opcional. Consulta las
[notas de la versión](../releases/v0.6.0-beta.md), las
[comprobaciones de plataforma y el registro del lanzamiento](../tasks/25-core-stabilization-and-modularization.md#25h--release-060-beta-and-freeze-criteria)
y la [guía de contribución](../../CONTRIBUTING.md).

### Pruebas y evidencia

[Guía de pruebas](../testing.md) · [Mediciones de rendimiento](../measurements.md) ·
[Historial de ejecuciones de SWE-bench](../research/agent-benchmarks.md) ·
[Experimento de contexto de 16K](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### Visión

Mantén pequeño el núcleo de ejecución y da a los modelos la evidencia que
necesitan sin reproducir una transcripción cada vez mayor. La estimación y la
compactación de contexto están implementadas; la
[IR semántica y memoria inspirada en compiladores](../research/task-context-compiler.md)
siguen siendo investigación.

## Licencia

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
