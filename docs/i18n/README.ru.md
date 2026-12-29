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
  <strong>Запускайте агентов где угодно.</strong><br />
  От маленьких компьютеров до браузеров.
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">Попробуйте Playground</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">Скачать</a> ·
  <a href="#начало-работы">Установить CLI</a> ·
  <a href="../index.md">Документация</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="дискета nxa с надписью 1.44 MB" width="216" /><br />
  <strong>Агент для написания кода, который помещается на дискету.</strong><br />
  Один образ диска для Mac размером 1.39 MiB. Пять способов запуска.<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Лицензия: MIT" /></a>
  <a href="../releases/v0.6.0-beta.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="Стадия: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.es.md">Español</a> ·
  <strong>Русский</strong> ·
  <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

Попросите nxa отследить ошибку, объяснить кодовую базу или внести изменение и
запустить проверки. В терминале нажмите **Tab**, чтобы переключаться между
режимами **Plan** и **Build**. В веб-клиенте выберите **Read only**, чтобы
исследовать проект без изменений и команд. Одна и та же среда выполнения на Rust
приводит в действие оба интерфейса и настольные приложения.

**[v0.6.0-beta выпущена](https://github.com/immane/nxa/releases/tag/v0.6.0-beta).** В macOS и Linux можно
исследовать проект, редактировать несколько файлов, запускать проверки и
исправлять ошибки без установки Docker, плагинов или SDK. При обновлении с
v0.5.4-beta.1 сохраняются ваша конфигурация, сохранённые сессии и разрешения
плагинов.

## Посмотрите в действии

<p align="center">
  <img src="../images/demo.gif" alt="демонстрация терминала nxa" width="45%" /> &nbsp; <img src="../images/tui.png" alt="рабочее пространство терминала nxa" width="45%" />
  <br />
  <strong>Терминал</strong> — рабочее пространство с управлением с клавиатуры для написания кода и ревью изменений.
</p>

<p align="center">
  <img src="../images/web.png" alt="встроенный веб-клиент nxa" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="настройки внешнего вида nxa" width="45%" />
  <br />
  <strong>Web и desktop</strong> — визуальное рабочее пространство для проектов, бесед и настроек.
</p>

## Попробуйте Playground

**[Откройте Playground →](https://nxa.lam.wiki/#demo)** · Установка не требуется.

Во вкладке браузера загружается виртуальная машина Linux. **Приложение**,
**Терминал**, **Файлы**, **Оболочка** и **Предпросмотр** используют одно рабочее
пространство. В разделах **Приложение** или **Терминал** выберите **Free (Auto)**,
чтобы начать без API-ключа, затем вставьте этот запрос:

> Сделай таймер фокуса в `site/index.html` с 25-минутным обратным отсчётом,
> кнопками запуска, паузы и сброса и кольцом прогресса. Используй один HTML-файл.

Откройте **Предпросмотр**, чтобы испытать таймер, посмотрите код в **Файлах**,
затем попросите nxa добавить пятиминутный перерыв. Для серверного примера
попросите его сохранять завершённые сессии через [эндпоинт QuickJS
`.qjs`](../../website/README.md). Нажмите **Сохранить** на панели инструментов
Playground, чтобы сохранить контрольную точку в этом браузере.

Код выполняется в виртуальной машине браузера. Запросы к модели отправляются
выбранному провайдеру. [Free (Auto)](../../QUICKSTART.md#free-auto) отправляет
контекст беседы, код и результаты инструментов в Kilo или Vireonix, которые могут
записывать их или использовать для обучения моделей.

<details>
<summary>Архитектура Playground · Что выполняется в вашем браузере?</summary>

```mermaid
flowchart TB
    subgraph Browser["Вкладка браузера"]
        Views["Приложение · Терминал · Файлы · Оболочка · Предпросмотр"]
        Worker["Воркер WebVM · v86"]
        Storage[("Локальные контрольные точки<br/>OPFS + IndexedDB")]
        Bridge["Мост провайдера"]

        subgraph Linux["Гостевая система Linux"]
            Agent["nxa-webvm-agent"]
            NXA["nxa server · TUI + Headless"]
            Shell["Оболочка"]
            Site["Сервер предпросмотра · QuickJS"]
            Files[("Общие файлы · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"Запросы интерфейса и ввод-вывод терминала"| Worker
        Worker <-->|"Сохранение и восстановление"| Storage
        Worker <-->|"Каналы виртуальной консоли"| Agent
        Worker <-->|"Запросы и ответы модели"| Bridge
    end

    Bridge <-->|"HTTPS · потоковая передача"| Provider["Выбранный провайдер модели"]
```

[Изучите каналы WebVM и границы среды выполнения](../../website/README.md#runtime-boundaries)

</details>

## Быстро и компактно

| Что мы измеряли | Результат |
| --- | --- |
| [DMG для Apple Silicon, выпущенная v0.6.0-beta](https://github.com/immane/nxa/releases/tag/v0.6.0-beta) | **1,453,034 байт** — приложение, веб-клиент, сервер, CLI и TUI помещаются на дискету 1.44 MB. |
| [Локальный сервер, измерение кандидата 0.6.0-beta](../measurements.md#task-25-combined-macos-builds) | **18.5 ms** — медиана от запуска до первой успешной проверки состояния по семи запускам · **7.53 MiB** — медианный RSS в состоянии простоя. Провайдер модели не настраивался. |
| [Тёплый запуск терминала, эталонные сборки M0](../tasks/04-m0-gates.md) | **12.4 ms** на Linux x86_64 · **32.3 ms** на macOS arm64. Медиана времени до первого отклика ввода по 30 запускам на каждый хост, без учёта задержки модели. |
| TUI + Headless после 10 ходов в локальной виртуальной машине Playground | **3.35 MiB** — пропорциональный размер набора (PSS) · **7.63 MiB** — суммарный размер резидентного набора (RSS). |

<details>
<summary>Что включают показатели памяти</summary>

Мы запускали nxa v0.5.2-beta.0 в Linux WebVM с 128 MiB в Chrome, используя модель
Kilo `kilo-auto/free`. После девяти коротких запросов на арифметику и одной задачи
на чтение файла `/proc/<pid>/smaps_rollup` показал 1,794 KiB PSS для TUI и
1,634 KiB для его дочернего процесса Headless. Это в сумме на **230 KiB больше**,
чем сразу после выбора модели.

PSS делит общие страницы между процессами. При суммировании RSS общие страницы
учитываются более одного раза. Это показания на момент завершения для этих двух
процессов, а не пиковое потребление и не затраты памяти Chrome, эмулятора или
веб-сервера. Более длинная история и более крупные инструменты могут занимать
больше памяти.

[Другие измерения и методология](../measurements.md)

</details>

## Телефоны и небольшие компьютеры

**Телефоны и планшеты.** На узких экранах веб-клиент прячет боковую панель в
выдвижной ящик и позволяет переключать проекты из поля ввода сообщения. Чтобы
подключиться к nxa, запущенному на другой машине, понадобится защищённый
туннель к этому хосту. [Локальный сервер](#запуск-веб-клиента-локально)
слушает только loopback.

**Raspberry Pi.** Мы тестировали nxa на **Raspberry Pi Zero W v1.1** и
**Raspberry Pi 3 B+**. Текущие релизы не включают бинарный файл для Raspberry
Pi.

В нашем [тесте на Pi 3 B+](../measurements.md#raspberry-pi-3-compatibility-probe)
пользовательская сборка ARMv7 версии v0.3.0-alpha завершила прогон из 11 ходов
с 13 вызовами инструментов на плате с 927 MiB ОЗУ. Pi запускала агента и
инструменты, а удалённый провайдер — модель. Сервер использовал
**3.58 MiB RSS в состоянии простоя**.

На Pi Zero W две живые сессии собрали и локализовали
[Microcosm](https://github.com/immane/microcosm) — симуляцию цивилизации, вдохновлённую WorldBox,
с движком на C++17 без внешних зависимостей и Canvas/Web-клиентом.
[Исходная 201-ходовая сессия живого программирования](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)
заняла 6h15m (6h47m общего времени сессии после одного ручного возобновления после тайм-аута
провайдера); TUI занимала около 10.6 MiB RSS, а игровой сервис — 4.9 MiB.

<details>
<summary>Второе продолжение i18n · Метрики, выводы и демо-видео</summary>

Второе [продолжение i18n](../measurements.md#i18n-follow-up-2026-12-26) добавило интерфейс с английским языком
по умолчанию и переключением на китайский за 2h32m52s (289 ходов плюс 2m57s на последующий
перезапуск для публикации), доведя проект до ~11.3k строк исходного кода на C++ и Web, а общие
расчётные затраты на провайдера для обеих сессий — до ~$1.10 по прайс-листу. В измерениях также
зафиксированы давление на swap из-за компиляции на устройстве, проверки в headless-браузере и
проблемы harness, выявленные этими запусками: тайм-аут 600 с без автоматического повтора,
устаревший живой сервис после запуска i18n и smoke-тест с поддельным DOM, зависший примерно на
32 минуты.

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — создан и локализован nxa на Raspberry Pi Zero W · <a href="https://github.com/immane/microcosm">исходный код</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">1080p MP4 (48.8 с)</a></sub>
</p>

</details>

## Что вы можете делать

- **Проверяйте изменения.** Ищите по проекту, прослеживайте вызовы между файлами
  и запускайте проверки командами в песочнице. Попросите nxa объяснить diff перед
  редактированием.
- **Выбирайте модель.** Используйте Free, подключите провайдера, например
  DeepSeek, OpenAI, Anthropic или OpenRouter, или запустите [Ollama
  локально](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end).
- **Продолжайте работать во время выполнения.** В Web и desktop ставьте
  продолжение в очередь, направляйте следующий ход или задавайте отдельный вопрос
  через `/btw`. В поддерживаемых локальных проектах Helpers могут исследовать
  проект параллельно или редактировать разные файлы.
- **Проверяйте фоновую команду.** В новой локальной сессии разработки в macOS
  или Linux используйте `/tasks` в Web или в упакованной TUI, чтобы посмотреть
  последний вывод или остановить команду. В этом выпуске исправлена ошибка,
  из-за которой могли теряться байты, когда несколько команд одновременно
  выводили данные.
- **Возвращайтесь к работе с того места, где остановились.** В macOS закройте
  беседу в приложении и продолжите её в TUI. Восстановление сессии никогда не
  воспроизводит вызовы инструментов.
- **Автоматизируйте задачи.** Отправьте [запрос без
  инструментов](../../QUICKSTART.md#run-one-prompt-from-the-command-line) с помощью
  `nxa run "Explain HTTP 429"` или управляйте сессией Headless из
  [Python](../../extensions/sdk/python/README.md), [Rust](../../extensions/sdk/rust/README.md) или
  [TypeScript](../../extensions/sdk/typescript/README.md).

## Начало работы

**Обновляетесь в macOS или Linux?** [Сначала прочитайте примечания к выпуску](../releases/v0.6.0-beta.md).
Установщики ниже загружают `v0.6.0-beta` и сохраняют вашу конфигурацию,
сохранённые сессии и разрешения плагинов из v0.5.4-beta.1. Если вы
обновляетесь с v0.5.2-beta.4 или более ранней версии, сначала прочитайте
[руководство по обновлению](../releases/v0.5.2-beta.1.md). Отдельный скрипт
миграции был доступен только для macOS и с тех пор удалён.
Для формата версии 5 и ниже [сделайте резервную копию сессий и начните заново](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion).
Старые снимки не импортируются и не преобразуются.

**Терминал · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

В macOS и Linux установщик помещает `nxa` в `~/.local/bin`. Перед запуском TUI
зарегистрируйте папку проекта в каталоге проектов сервера или [укажите рабочее
пространство по умолчанию в
`tui.json`](../../QUICKSTART.md#tui-shared-and-local-saved-sessions). TUI нужна эта
привязка, чтобы открыть общую историю.

Запустите `nxa` в своём проекте, выберите **Free (Auto)** или подключите
провайдера, затем попробуйте: *«Проследи, как запускается этот проект, и покажи,
где добавить тест»*. Используйте `:connect` или `/connect`, чтобы добавить
провайдера, и `:model` для переключения моделей. В macOS и Linux команда
`nxa sessions list` показывает сохранённые сессии.

[Подробности об установщике и запасной вариант для
беты](../../QUICKSTART.md#install-the-terminal) · [Сборка из
исходников](../../QUICKSTART.md#start-from-source)

### Настольные приложения и ручная загрузка

Выберите один из пакетов ниже на [GitHub Releases](https://github.com/immane/nxa/releases).
Каждый включает терминал, сервер со встроенным веб-клиентом и Headless.

| Платформа | Загрузка | Запуск |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | Перетащите `nxa.app` в папку Applications. Для терминала запустите `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| Linux, x86_64 | `.tar.gz` | В распакованном каталоге `nxa-…` выполните `python3 install.py "$HOME/.local/bin"`. Запустите `nxa tui` из привязанной папки проекта. |
| Windows 11, x64 | `.zip` | Распакуйте весь ZIP-архив. Запустите `.\nxa-cli.exe tui` в PowerShell или откройте `nxa.exe` для настольной беты с [WebView2 и MXC](../../packaging/windows/README.md). |

**Бета для Windows:** при чистой установке используйте терминал. Настольному
лаунчеру требуются WebView2 и проверенный компонент MXC. Закреплённая загрузка
MXC ещё не опубликована. Терминал работает без MXC.

### Запуск веб-клиента локально

Запустите `nxa server` (`.\nxa-cli.exe server` в Windows ZIP) и откройте
[http://127.0.0.1:8471/](http://127.0.0.1:8471/), чтобы ознакомиться с
интерфейсом. Сервер включает веб-клиент. По умолчанию инструменты рабочего
пространства отключены.

Чтобы общаться с моделью, в том числе через **Free (Auto)**, задайте для
`NXA_SERVER_TOKEN` случайный 64-символьный шестнадцатеричный токен. Запустите
`nxa server --auth-token-env NXA_SERVER_TOKEN` и введите тот же токен в разделе
**Настройки**. Это аутентифицирует браузер на локальном сервере, а не у
провайдера модели. См. [Настройку Web](../design/14-web-client.md), чтобы узнать
о проектных инструментах и разрешениях.

## Архитектура

Упакованный терминал общается с приватным дочерним процессом Headless через
stdio. Браузер и настольные приложения используют HTTP/SSE-сервер на loopback.
Оба пути задействуют `nxa-bootstrap` для сборки одной и той же среды выполнения,
которая отвечает за исполнение, политику и отмену. [Как транспорты используют
общий движок](../tasks/17-shared-engine-bootstrap.md)

```mermaid
flowchart TB
    TUI["TUI<br/>Представление в терминале"]
    Web["Web / настольное приложение<br/>Браузер или системный webview"]

    subgraph Transports["Транспортные адаптеры"]
        Headless["Адаптер stdio Headless<br/>Приватные каналы + кадры nxa-wire"]
        Server["Адаптер HTTP/SSE Server<br/>Loopback, аутентификация, статические ресурсы Web"]
    end

    Bootstrap["nxa-bootstrap<br/>Конфигурация, учётные данные, инструменты, политика, хранилище"]
    Core["Ядро домена<br/>Типы, переходы, контракты"]
    Runtime["Среда выполнения агента<br/>Политика, жизненный цикл, отмена"]
    Context["Движок контекста: nxa-context<br/>Оценка, безопасное сокращение, проекция памяти"]
    Provider["Адаптеры провайдеров<br/>Протокол и прямая/ретрансляционная маршрутизация"]
    Tools["Адаптеры выполнения инструментов"]
    Container["Крейт среды контейнеров<br/>Шлюз, воркер, выделение, жизненный цикл"]
    Store["nxa-session<br/>По умолчанию в TUI; опционально в Server"]
    Builtin["Встроенные инструменты для написания кода на Rust"]
    Bridge["Адаптер командных плагинов<br/>Манифест + среда выполнения в песочнице"]
    Plugins["Устанавливаемые пользователем локальные команды<br/>проверки, LSP, мост MCP"]
    App["Опциональный хост приложений / SDK<br/>Python · Rust · TypeScript"]
    Extension["nxa-extensions<br/>Ограниченные гранты, квитанции, наблюдение, протокол"]

    TUI <-->|Команды / события| Headless
    TUI -. "внутрипроцессный бэкенд разработки" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Сборка сессии| Runtime
    Bootstrap -. "опциональная композиция контейнеров" .-> Container
    Bootstrap -->|"Открывает выбранное хранилище"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|Порт провайдера| Provider
    Runtime <-->|Порт инструментов| Tools
    Container -. "Исполнители файлов и команд" .-> Tools
    Runtime <-->|Порт хранилища| Store
    Tools -->|Прямые вызовы| Builtin
    Tools --> Bridge
    Bridge -->|"Ограниченные argv или stdin"| Plugins
    App -. "приватный дочерний процесс stdio + SDK" .-> Headless
    App -. "ограниченный HTTP/SSE" .-> Server
    Server -. "устанавливаемый хостом адаптер<br/>отключён по умолчанию" .-> Extension
    Extension -.-> Core
```

<details>
<summary>Топология контейнеров</summary>

По умолчанию используется локальное выполнение. Пакеты для macOS и Linux
включают бэкенд контейнеров для проектов, которые явно выбирают Docker. На
схеме показан этот интегрированный путь. [Экспериментальный вспомогательный компонент](../../extensions/apps/container/README.md#local-container-backend-companion)
требует соответствующей сборки хоста и явного пути к бэкенду. Если этот бэкенд
недоступен, nxa останавливается, а не выполняет команду локально.

```mermaid
flowchart LR
    Runtime["Bootstrap / среда выполнения<br/>локальные или опциональные контейнерные инструменты"]
    ContainerTools["Адаптеры контейнеров за feature-флагами<br/>файловые инструменты + host_exec"]
    Session["Одноразовое или управляемое выделение<br/>аренды запусков, Plan / Build, карантин"]
    Transport["Ограниченный транспорт Docker CLI"]
    Owner["Запись состояния только для владельца<br/>отказ при обнаружении остатков"]
    Daemon["Локальный Docker Engine<br/>или виртуальная машина Docker Desktop"]
    Gateway["Контейнер шлюза<br/>nftables + DNS"]
    Workload["Рабочий контейнер Build или Plan<br/>keeper + worker"]
    Workspace["Выбранные проекты хоста<br/>основной + явные дополнительные монтирования"]

    Runtime -->|"явный выбор контейнера"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "разделяет сетевое пространство имён" .-> Gateway
    Workspace -->|"bind только для чтения или чтения/записи"| Workload
```

</details>

<details>
<summary>Последовательность выполнения агентом</summary>

Последовательность показана при включённом сохранении; финальная контрольная
точка не подразумевает возобновление выполнения после сбоя.

```mermaid
sequenceDiagram
    autonumber
    participant UI as Фронтенд
    participant Runtime
    participant Provider
    participant Tool
    participant Store as Хранилище сессий

    UI->>Runtime: Отправить задачу
    Runtime-->>UI: RunStarted

    loop Цикл модели/инструментов в пределах лимитов
        Runtime->>Provider: Запросить ограниченный ход
        loop Фрагменты потока
            Provider-->>Runtime: Нормализованные дельты
            Runtime-->>UI: Сгруппированный текст / предпросмотры
        end
        Provider-->>Runtime: Завершённый ход

        opt Завершённый ход запрашивает инструменты
            loop Каждый вызов в объявленном порядке
                Runtime->>Runtime: Проверить и авторизовать
                opt Требуется одобрение
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Одобрить конкретный вызов
                end
                opt Персистентный вызов с побочными эффектами
                    Runtime->>Store: Записать намерение операции
                    Store-->>Runtime: Долговечность подтверждена
                end
                Runtime->>Tool: Выполнить ограниченный вызов
                Tool-->>Runtime: Исход и состояние эффектов
                Runtime->>Store: Записать ход и исход
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: Сохранить финальную контрольную точку
    Store-->>Runtime: Статус сохранения
    Runtime-->>UI: RunFinished
```

</details>

### Расширения

- **Добавляйте инструменты в nxa.** Импортируйте манифест локальной команды в
  разделе **Настройки → Плагины** в Web или desktop. [Дополнительные
  плагины](../../plugins/README.md) добавляют ревью Git, проверки проекта,
  загрузку документации, навигацию LSP и мост для выбранных stdio-инструментов
  MCP. [Руководство по плагинам](../design/04-tool-plugins.md)
- **Стройте приложение вокруг nxa.** [SDK для Python, Rust и TypeScript](../../extensions/README.md)
  используют один и тот же [протокол](../../extensions/protocol/). Запустите
  приватный дочерний процесс Headless или подключитесь к доверенному хосту,
  который явно включает [ограниченное управление HTTP/SSE](../contracts/07-extension-control.md).
  Хост сохраняет контроль над учётными данными, разрешениями и одобрениями.
- **Попробуйте отдельное приложение.** [Goal](../../extensions/apps/goal/README.md)
  просит модель выбрать тесты и проверяет, что выбор покрывает ваши метки.
  Тесты при этом не запускаются. Установите или откатите экспериментальный
  [пакет Goal 1.0.0](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)
  независимо от nxa. Для него требуется Node.js 22.18.0 или новее в macOS или Linux.

## Безопасность и доверие

Сервер привязан к loopback. Настроенные провайдеры и настоящие инструменты
требуют аутентификации. Локальные команды требуют песочницы ОС. Используйте
`--strict-tools`, чтобы подтверждать изменения и команды. Сетевой доступ
инструментов включён по умолчанию и может быть отключён независимо от доступа к
провайдерам. Отмена не откатывает изменения. Выполнение в контейнерах
экспериментально. [Безопасность](../../SECURITY.md) · [Дизайн
безопасности](../design/06-security.md)

## Статус проекта

**v0.7.0-beta.0.** Серия `0.6.x` сосредоточена на
исправлениях и совместимости. Управление расширениями на уровне приложений
остаётся экспериментальным и включается по желанию. См. [примечания к
выпуску](../releases/v0.6.0-beta.md), [проверки платформ и отчёт о
выпуске](../tasks/25-core-stabilization-and-modularization.md#25h--release-060-beta-and-freeze-criteria)
и [руководство по участию в проекте](../../CONTRIBUTING.md).

### Тесты и подтверждения

[Руководство по тестированию](../testing.md) · [Измерения
производительности](../measurements.md) · [История запусков
SWE-bench](../research/agent-benchmarks.md) · [Эксперимент с контекстом
16K](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### Видение

Сохраняйте ядро выполнения небольшим и предоставляйте моделям необходимые
свидетельства без воспроизведения постоянно растущей истории. Оценка и сжатие
контекста реализованы; [семантическое IR и память, вдохновлённая
компиляторами](../research/task-context-compiler.md) остаются исследовательской
областью.

## Лицензия

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
