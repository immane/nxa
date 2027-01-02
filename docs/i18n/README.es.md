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
  Una imagen de disco para Mac de 1.38 MiB. Cinco formas de ejecutarlo.<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Licencia: MIT" /></a>
  <a href="../tasks/26-final-core-boundary-and-freeze.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="Etapa: Beta" /></a>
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

**[v0.7.0-beta.0 es la beta/preversión publicada de la Tarea 26](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0).**
Añade el núcleo congelado y el límite de extensiones, los tres modos de permiso
locales (Strict, Development y Unrestricted seleccionado por el operador) y la
matriz de paquetes de la beta 0.7; no se planea una versión estable `0.7.0`.
GitHub Latest sigue siendo `v0.6.1-beta` (no preversión), por lo que el
instalador predeterminado de curl/PowerShell continúa descargando
`v0.6.1-beta`; descarga `v0.7.0-beta.0` desde su página de lanzamiento o
instálala con Homebrew. En macOS y Linux, puedes inspeccionar un proyecto, editar
varios archivos, ejecutar comprobaciones y corregir fallos sin instalar Docker,
plugins ni un SDK. Actualizar desde la v0.6.0-beta conserva tu configuración,
tus sesiones guardadas de revisión 6 y tus permisos de plugins. Consulta las
[notas de la versión v0.7.0-beta.0](../releases/v0.7.0-beta.0.md).

> **Windows Beta:** El Windows x64 nativo sigue siendo una Beta restringida: las
> sesiones de TUI y Headless solo leen y listan; el servidor de escritorio/Windows
> Beta añade búsqueda acotada, creación de archivos nuevos y PowerShell de MXC
> con forma fija; no tiene `host_patch`, sobrescritura, Skills, Helpers, plugins,
> tareas en segundo plano, contenedor, runtime peer ni modos
> Development/Unrestricted. El lanzador de escritorio también requiere WebView2
> y el componente MXC fijado distribuido por separado. La paridad nativa de
> Windows con macOS/Linux es una línea de trabajo de plataforma posterior al
> congelamiento y sigue siendo la vía para disfrutar de todas las funciones
> directamente sobre checkouts NTFS. La Windows Beta trabaja en el lugar sobre
> NTFS con el conjunto restringido de herramientas indicado arriba. Para el
> conjunto completo de funciones hoy, usa los paquetes de macOS/Linux; WSL2
> puede ejecutar el paquete Linux x86_64 para repositorios guardados en el
> sistema de archivos ext4 de WSL, pero los checkouts NTFS en `/mnt/c` no son
> una vía validada para todas las funciones. Consulta
> [detalles del paquete de Windows](../../packaging/windows/README.md).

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
| [Verificación beta del DMG Full de la Tarea 26](../tasks/evidence/26m-release.md) | **1,436,998 bytes** — la App, el cliente Web, el servidor, la CLI y la TUI caben en un disquete de 1.44 MB, 37,562 bytes por debajo del límite estricto. Solo el DMG Full está sujeto al límite de tamaño. |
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
  y ejecuta comprobaciones mediante el modo de permiso seleccionado: Development
  en sandbox (el predeterminado), Strict o Unrestricted seleccionado por el
  operador para entornos donde una VM externa aporta el aislamiento. Pide a nxa
  que explique el diff antes de editar.
- **Elige tu modelo.** Usa Free, conecta un proveedor como DeepSeek, OpenAI,
  Anthropic u OpenRouter, o ejecuta [Ollama en local](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end).
- **Sigue trabajando durante una ejecución.** En Web y escritorio, pon en cola
  una indicación de seguimiento, orienta el siguiente turno o haz una pregunta
  independiente con `/btw`. En proyectos locales compatibles, los Helpers pueden
  explorar en paralelo o editar archivos distintos.
- **Comprueba un comando en segundo plano.** En una nueva sesión de desarrollo
  local en macOS o Linux, usa `/tasks` en Web o en la TUI empaquetada para leer
  la salida reciente o detener un comando. La línea v0.6.1-beta corrigió un error
  que podía perder bytes cuando varios comandos producían salida a la vez.
- **Retoma donde lo dejaste.** En macOS, cierra una conversación en la App y
  continúa en la TUI. En Windows, las sesiones de escritorio, TUI, Headless y CLI
  comparten un almacén de checkout privado de revisión 6. Restaurar una sesión
  nunca repite llamadas a herramientas.
- **Conecta una aplicación o un cliente independiente.** Los [SDK de Python, Rust y TypeScript](../../extensions/README.md)
  usan concesiones, observaciones y recibos con alcance sin recibir el bearer del
  operador ni el canal de aprobación; el contrato peer-v2 de la Tarea 26 y el
  host de referencia siguen siendo experimentales hasta el host de producción
  de la Tarea 27. Consulta [Extensiones](#extensiones).
- **Automatiza una tarea.** Envía una [indicación sin herramientas](../../QUICKSTART.md#run-one-prompt-from-the-command-line)
  con `nxa run "Explain HTTP 429"`, o controla una sesión Headless desde [Python](../../extensions/sdk/python/README.md), [Rust](../../extensions/sdk/rust/README.md)
  o [TypeScript](../../extensions/sdk/typescript/README.md).

## Primeros pasos

**¿Actualizas?** Lee las [notas de la versión v0.7.0-beta.0](../releases/v0.7.0-beta.0.md)
para la beta 0.7 y las [notas de la v0.6.1-beta](../releases/v0.6.1-beta.md) para
el canal GitHub Latest. Las sesiones existentes de revisión 6, la
configuración y los permisos de plugins siguen siendo compatibles desde la
v0.6.0-beta; los almacenes de sesiones antiguos, mezclados o marcados con
`.migration.json` se rechazan sin modificar:
[haz una copia de seguridad del almacén antiguo y empieza de cero](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion).
El almacén actual no importa ni convierte instantáneas antiguas, y el rechazo
deja los archivos antiguos intactos. La línea beta 0.7 sigue siendo preversión;
sus registros de extracción, compatibilidad y migración están en el
[registro de la versión 26M](../tasks/evidence/26m-release.md) y en la
[matriz de capacidades](../tasks/evidence/26m-capability-matrix.md).

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

Los instaladores descargan los últimos recursos de terminal que no son preversión
desde GitHub Latest (actualmente `v0.6.1-beta`) y verifican sus sumas de
comprobación SHA-256. Como `v0.7.0-beta.0` está marcado como preversión,
descarga sus recursos de terminal explícitamente desde la página de lanzamiento
o instálalos con Homebrew. En macOS y Linux, el instalador coloca `nxa` en
`~/.local/bin`. Antes de iniciar la TUI, registra la carpeta de tu proyecto en
el catálogo de proyectos del servidor o
[asigna el espacio de trabajo predeterminado en `tui.json`](../../QUICKSTART.md#tui-shared-and-local-saved-sessions).
La TUI necesita esta asignación para abrir el historial compartido.

Ejecuta `nxa` en tu proyecto, elige **Free (Auto)** o conecta un proveedor y
luego prueba: *“Rastrea cómo arranca este proyecto y muéstrame dónde añadir una prueba.”*
Usa `:connect` o `/connect` para añadir un proveedor y `:model` para cambiar de
modelo. `nxa sessions list` muestra las sesiones guardadas (en Windows usa
`.\nxa-cli.exe sessions list --project <checkout> --json`). En Windows, la TUI y
el escritorio usan el almacén de checkout privado de revisión 6; las
disposiciones de instantáneas antiguas, mezcladas o no compatibles se rechazan
sin modificar y pueden respaldarse y restablecerse.

[Detalles del instalador y alternativa para la beta](../../QUICKSTART.md#install-the-terminal) ·
[Compilar desde código fuente](../../QUICKSTART.md#start-from-source)

### Paquetes y descargas manuales

La matriz de paquetes de la beta `0.7` separa la App de escritorio completa, el
paquete server+web+tui de terminal/navegador y el paquete mínimo de
CLI/headless/Server API. Solo el DMG Full de macOS está sujeto al estricto límite
de disquete de `< 1,474,560` bytes; minimal y server+web+tui se miden sin él.
Los artefactos de `0.7.0-beta.0` están publicados en la
[página de lanzamiento](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)
y las fórmulas de Homebrew están publicadas en `immane/tap`; GitHub Latest sigue
siendo `v0.6.1-beta` porque el lanzamiento 0.7 es una preversión.

| Plataforma | Paquete | Contenido | Inicio |
| --- | --- | --- | --- |
| macOS, Apple Silicon | **Full** `.dmg` | App, Web embebida, Server, TUI, CLI y Headless | Arrastra `nxa.app` a Aplicaciones. Para la terminal, ejecuta `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| macOS, Apple Silicon | **server+web+tui** `.tar.gz` / Homebrew `nxa` | CLI, Headless, Server, Web embebida y TUI; sin App de escritorio | Extrae y ejecuta `python3 install.py "$HOME/.local/bin"`. Desde el [tap](https://github.com/immane/homebrew-tap): `brew install immane/tap/nxa`. |
| macOS, Apple Silicon | **minimal** `.tar.gz` / Homebrew `nxa-runtime` | CLI, `headless --stdio` y Server API; TUI/Web/App desactivadas | Extrae y ejecuta `python3 install.py "$HOME/.local/bin"`. Desde el [tap](https://github.com/immane/homebrew-tap): `brew install immane/tap/nxa-runtime`. |
| Linux, x86_64 | **minimal** / **server+web+tui** `.tar.gz` | La misma división minimal y server+web+tui sin la App de escritorio | Extrae y ejecuta `python3 install.py "$HOME/.local/bin"`; inicia `nxa` para la terminal o Server. |
| Windows 11, x64 | **minimal** `.tar.gz` | CLI, Headless y Server API (`nxa-cli.exe`) | Extrae y ejecuta `.\nxa-cli.exe` para CLI/Headless/Server; TUI/Web/App están desactivadas. |
| Windows 11, x64 | **Full** `.zip` | App de escritorio (`nxa.exe`) y consola/backend (`nxa-cli.exe`) con WebView2/MXC | Extrae el ZIP y ejecuta `.\nxa-cli.exe tui`, o abre `nxa.exe` para la beta de escritorio. |
| i686 WebVM | `nxa-i686-linux-musl` | Binario invitado del navegador; sin cambios en la Tarea 26 | Lo usa el [Playground](#prueba-el-playground); sin instalación nativa. |

Las fórmulas de Homebrew `nxa` y `nxa-runtime` instalan ambas el ejecutable
`nxa` y declaran un conflicto, así que instala solo una. El lanzador de
escritorio beta de Windows requiere WebView2 y el
[componente MXC](../../packaging/windows/README.md) fijado y publicado por
separado (`mxc-component-v1.1.0`); la terminal funciona sin MXC. Los paquetes
beta de macOS están firmados de forma ad-hoc: las descargas de Homebrew y `curl`
no tienen cuarentena y se ejecutan sin avisos de Gatekeeper, mientras que un DMG
o `.tar.gz` descargado desde el navegador queda en cuarentena y puede requerir
abrir explícitamente con **Abrir de todos modos**; la firma con Developer ID y
la notarización siguen siendo trabajo futuro para una versión estable.

### Ejecuta el cliente Web en local

Ejecuta `nxa server` (`.\nxa-cli.exe server` en el ZIP de Windows) y abre
[http://127.0.0.1:8471/](http://127.0.0.1:8471/) para explorar la interfaz.
El servidor incluye el cliente Web. De forma predeterminada, las herramientas
del espacio de trabajo y el catálogo de proyectos están desactivados
(`--tools none`); el eliminado `--tools fake` se rechaza con indicaciones para
usar `--tools none`. En macOS y Linux, con `--tools real`, las herramientas
locales usan Development de forma predeterminada y aceptan
`--permission-mode strict|development|unrestricted`; solo el operador puede
seleccionar Unrestricted, y la falta del sandbox nunca hace que Strict o
Development vuelvan a la ejecución nativa. En Linux y macOS, un `nxa server`
independiente iniciado con `--tools real` y su token de autenticación obligatorio
crea o reutiliza `~/nxa-workspace` como su espacio de trabajo predeterminado
cuando no se selecciona ninguna raíz de herramientas, en lugar del directorio
actual. Un `--tools-root` explícito sustituye a `defaults.launch.tools_root`, y
una raíz explícita no disponible hace fallar el inicio sin alternativa; quienes
necesiten el directorio actual deben pasar `--tools-root "$PWD"`. TUI/Headless,
WebVM, la autorización explícita de contenedores y la Beta independiente de
Windows mantienen sus restricciones existentes; la app de escritorio reutiliza
el directorio de inicio que seleccionó. Este comportamiento de espacio de
trabajo predeterminado forma parte de la beta publicada `0.7.0-beta.0`.

Para chatear, incluido con **Free (Auto)**, define `NXA_SERVER_TOKEN` como un
token hexadecimal aleatorio de 64 caracteres. Inicia `nxa server --auth-token-env NXA_SERVER_TOKEN`
e introduce el mismo token en **Ajustes**.
Esto autentica tu navegador ante el servidor local, no ante el proveedor del modelo.
Con un modelo configurado, el cliente abre directamente el espacio de trabajo
real; sin un modelo configurado, abre la configuración de proveedor mientras
**Free (Auto)** con consentimiento sigue disponible, y nunca inicia una
conversación simulada.
Consulta [Configuración de Web](../design/14-web-client.md) para las
herramientas de proyecto y los permisos.

## Arquitectura

La terminal empaquetada se comunica con un proceso hijo Headless privado mediante
stdio. El navegador y las aplicaciones de escritorio usan el servidor HTTP/SSE de
loopback. Ambas rutas usan `nxa-bootstrap` para ensamblar el mismo runtime, que
posee la ejecución, la admisión, los permisos, la aprobación humana, las
credenciales, el aislamiento del espacio de trabajo, los presupuestos, la
cancelación y la consistencia duradera. Ve un par autenticado y solicitudes con
alcance, no un registro de extensiones; los pares externos nunca reciben el
bearer del operador, el canal de aprobación humana ni una tubería privada sin
restricciones.
[Cómo comparten un mismo motor los transportes](../tasks/17-shared-engine-bootstrap.md) ·
[Límite de extensiones de la Tarea 26](../tasks/26-final-core-boundary-and-freeze.md)

```mermaid
flowchart TB
    TUI["TUI<br/>Presentación de terminal"]
    Web["Web / aplicación de escritorio<br/>Navegador o webview del sistema"]
    CLI["CLI / un solo uso"]

    subgraph Transports["Adaptadores de transporte"]
        Headless["Adaptador stdio de Headless<br/>Tuberías privadas + tramas de nxa-wire"]
        Server["Adaptador HTTP/SSE de Server<br/>Loopback, autenticación, recursos Web estáticos"]
    end

    Bootstrap["nxa-bootstrap<br/>Configuración, credenciales, herramientas, política, almacén"]
    Core["Núcleo de dominio<br/>Tipos, transiciones, contratos"]
    Runtime["Runtime del agente<br/>Admisión, ejecuciones, presupuestos, cancelación"]
    Modes["Política de ejecución<br/>Development con sandbox · aprobaciones Strict<br/>Unrestricted solo para el operador (VM externa)"]
    Context["Motor de contexto: nxa-context<br/>Estimación, reducción segura, proyección de memoria"]
    Provider["Adaptadores de proveedor<br/>Protocolo y enrutamiento directo/relay"]
    Tools["Adaptadores de ejecución de herramientas"]
    Container["Crate de entorno de contenedores<br/>Compilación explícita de feature<br/>omitido en los paquetes predeterminados de la beta 0.7"]
    Store["nxa-session<br/>TUI predeterminada; servidor opcional"]
    Builtin["Herramientas de programación Rust integradas"]
    Bridge["Adaptador de plugins de comandos<br/>Manifiesto + runtime en sandbox"]
    Plugins["Comandos locales instalados por el usuario<br/>comprobaciones, LSP, puente MCP"]
    Client["SDK / clientes independientes / par de referencia<br/>Python · Rust · TypeScript · host de prueba"]
    Boundary["Límite nxa-extensions<br/>Concesiones con alcance, observaciones, callbacks, recibos<br/>sin bearer, canal de aprobación ni tubería sin restricciones"]

    TUI <-->|Comandos / eventos| Headless
    CLI -->|un solo uso| Bootstrap
    TUI -. "backend de desarrollo en proceso" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Ensamblaje de sesión| Runtime
    Bootstrap -. "composición explícita de contenedores" .-> Container
    Bootstrap -->|"Abre el almacén seleccionado"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime --> Modes
    Modes --> Tools
    Runtime <-->|Puerto de proveedor| Provider
    Runtime <-->|"Puerto de herramientas + comprobaciones de despacho/entrega"| Tools
    Container -. "Ejecutores de archivos y comandos" .-> Tools
    Runtime <-->|Puerto de almacén| Store
    Tools -->|Llamadas directas| Builtin
    Tools --> Bridge
    Bridge -->|"argv acotado o stdin"| Plugins
    Client -. "hijo stdio privado + SDK" .-> Headless
    Client -. "HTTP/SSE con alcance (opcional)" .-> Server
    Client -. "comprobación de transporte peer-v2 por Unix" .-> Boundary
    Server -. "adaptador instalado por el host<br/>deshabilitado de forma predeterminada" .-> Boundary
    Boundary -. "operaciones del host con alcance<br/>recomprobadas al despachar/entregar" .-> Runtime
```

<details>
<summary>Topología de contenedores</summary>

La ejecución local es el modo predeterminado. Los paquetes predeterminados de la
beta `0.7` omiten la feature Container; las compilaciones explícitas desde
código fuente aún pueden habilitar `container`, y su distribución compatible
está planeada para restaurarse en la Tarea 29. El diagrama muestra esta ruta
integrada de compilación explícita. Un [complemento experimental](../../extensions/apps/container/README.md#local-container-backend-companion)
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
    participant Peer as Par / extensión opcional
    participant Store as Almacén de sesiones

    UI->>Runtime: Enviar tarea
    Runtime->>Runtime: Resolver modo de permiso efectivo y perfil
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
                Runtime->>Runtime: Validar modo, alcance, autoridad y despacho
                opt Proveedor de decisión externo configurado
                    Runtime-->>Peer: Solicitud u observación con alcance
                    Peer-->>Runtime: Respuesta tipada, denegación o rechazo
                end
                opt Se requiere aprobación
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Aprobar la llamada exacta
                end
                opt Llamada persistente con efectos secundarios
                    Runtime->>Store: Registrar intención de la operación
                    Store-->>Runtime: Durabilidad confirmada
                end
                Runtime->>Runtime: Recomprobar autoridad al entregar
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
  navegación LSP y un puente para herramientas MCP stdio seleccionadas. Cada
  llamada permanece bajo el modo de permiso efectivo y la política de aprobación
  de llamada exacta. [Guía de plugins](../design/04-tool-plugins.md)
- **Construye una aplicación en torno a nxa.** Los
  [SDK de Python, Rust y TypeScript](../../extensions/README.md) usan el
  [protocolo](../../extensions/protocol/) compartido para sesiones de proceso hijo
  Headless privadas y el [control HTTP/SSE con alcance](../contracts/07-extension-control.md)
  opcional. Un host de confianza aplica concesiones, observaciones, callbacks y
  recibos con alcance; conserva el bearer del operador, las credenciales, los
  permisos y el canal de aprobación humana. La Tarea 26 añade el contrato de
  negociación peer-v2
  ([contrato](../contracts/08-peer-negotiation.md),
  [esquema](../../extensions/protocol/peer-v2.schema.json)) y una comprobación
  experimental de transporte Unix (`nxa headless --peer-stdio` / `nxa server --peer-runtime`)
  ejercitada por el mínimo [host de referencia](../../extensions/reference-host/README.md)
  fuera de proceso. Es un host de prueba, no el host de producción de la Tarea 27.
  El núcleo ve pares autenticados con alcance, no un registro de extensiones, y
  nunca expone una tubería privada sin restricciones.
- **Prueba una aplicación independiente.** [Goal](../../extensions/apps/goal/README.md)
  pide a un modelo que seleccione pruebas y verifica que la selección cubra tus
  etiquetas. No ejecuta las pruebas. Instala el
  [paquete experimental Goal 1.0.0](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)
  de forma independiente de nxa o vuelve a una versión anterior. Requiere
  Node.js 22.18.0 o posterior en macOS o Linux.

El control de extensiones a nivel de aplicación sigue siendo experimental y
opcional. Los paquetes predeterminados de la beta `0.7` omiten Container y no
incluyen un Extension Host de producción;
la [Tarea 27](../tasks/27-external-extension-host-and-ecosystem.md) proporciona
el host y los paquetes de producción, y la
[Tarea 29](../tasks/29-external-feature-parity.md) restaura las features de
primera parte externalizadas.

## Seguridad y confianza

El servidor se enlaza a loopback. Los proveedores configurados y las herramientas
reales requieren autenticación. Los comandos locales siguen el modo de permiso
seleccionado: Development usa el sandbox obligatorio del sistema operativo
(`sandbox-exec` en macOS, `bwrap` en Linux) y pregunta antes de acceder a
archivos fuera del alcance; Strict añade confirmación por llamada para
mutaciones y comandos; Unrestricted es ejecución nativa solo para el operador en
entornos donde una VM externa aporta el aislamiento. La falta de soporte del
sandbox o un modo no disponible falla de forma cerrada y nunca degrada un modo
restringido a Unrestricted. La red de las herramientas está activada de forma
predeterminada y puede desactivarse independientemente del acceso del proveedor.
La cancelación no deshace los cambios. Los pares y extensiones externos están
autenticados, tienen alcance y son opcionales; nunca reciben el bearer del
operador, el canal de aprobación ni una tubería privada sin restricciones. Los
paquetes predeterminados de la beta `0.7` omiten Container; las compilaciones
explícitas de Container siguen siendo experimentales.
[Seguridad](../../SECURITY.md) · [Diseño de seguridad](../design/06-security.md)

## Estado del proyecto

**v0.7.0-beta.0 publicada (beta/preversión de la Tarea 26).** La Tarea 26 está
completa hasta 26M; la línea `0.7` sigue siendo beta/preversión y no se planea
una versión estable `0.7.0`. La línea congela el modelo de permisos locales
(Strict, Development y Unrestricted seleccionado por el operador), el límite
núcleo/extensiones y el contrato peer-v2 con un host de referencia, y la matriz
de paquetes de la beta 0.7 (DMG Full de macOS más paquetes
minimal/server+web+tui con fórmulas de Homebrew en `immane/tap`, `.tar.gz`
minimal/server+web+tui de Linux, `.tar.gz` minimal más ZIP portátil Full de
Windows, e i686 WebVM sin cambios; Container omitido de los paquetes
predeterminados hasta la Tarea 29). GitHub Latest sigue siendo `v0.6.1-beta`
(no preversión) para los instaladores predeterminados; `v0.7.0-beta.0` es una
descarga explícita de preversión y una instalación con Homebrew. El control de
extensiones a nivel de aplicación sigue siendo experimental y opcional; el host
de producción y los paquetes de primera parte pertenecen a las Tareas 27+, con
la paridad de Windows transferida a la Tarea 26W. Consulta el
[estado de la Tarea 26](../tasks/26-final-core-boundary-and-freeze.md), el
[registro de la versión 26M](../tasks/evidence/26m-release.md), la
[matriz de capacidades](../tasks/evidence/26m-capability-matrix.md), las
[notas de la versión publicada más reciente](../releases/v0.7.0-beta.0.md) y la
[guía de contribución](../../CONTRIBUTING.md).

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
