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
  <em>Bewusst klein.</em>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="nxa-Diskette mit der Beschriftung 1,44 MB" width="216" /><br />
  <strong>Ein Mac-Download. Fünf Arten zu starten.</strong><br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Lizenz: MIT" /></a>
  <a href="../tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.1--beta.2-orange.svg" alt="Phase: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <strong>Deutsch</strong> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

Eine Rust-Runtime treibt ein natives Terminal, einen eingebetteten Web-Client und
native Desktop-Launcher für macOS und Windows an. Streame Modellantworten,
arbeite in lokalen Projekten und setze gespeicherte Unterhaltungen fort – ohne
einen separaten Frontend-Build.

[Herunterladen](https://github.com/immane/nxa/releases) · [Schnellstart](../../QUICKSTART.md) · [Dokumentation](../index.md) · [Tests](../testing.md)

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

Mit [Free (Auto)](../../QUICKSTART.md#free-auto) kannst du Online-Modelle ohne API-Schlüssel nutzen.
Der Kontext geht an Vireonix oder OVHcloud. Vireonix kann ihn zum Training verwenden.

Führe `nxa` in deinem Projekt aus. Wenn du einen eigenen Anbieter nutzen möchtest, wähle ihn aus, füge deinen API-Schlüssel
ein und drücke die Eingabetaste. Lokales Ollama benötigt keinen Schlüssel. Mit
`/connect` fügst du einen weiteren Anbieter hinzu, mit `:model` wechselst du das
Modell. [Details zum Installer und Beta-Fallback](../../QUICKSTART.md#install-the-terminal).

> Optionale eigenständige Kommandozeilenwerkzeuge für Git-Review,
> Projektprüfungen, das Abrufen von Dokumentation, mehrsprachige Codenavigation
> und eine MCP-Brücke findest du in [`plugins/`](../../plugins/README.md).
> Experimentelle Erweiterungen auf Anwendungsebene, der Goal-Referenzhost und
> TypeScript-/Python-SDKs findest du in [`extensions/`](../../extensions/README.md).

## In Aktion

<p align="center">
  <img src="../images/demo.gif" alt="nxa-Terminal-Demo" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa-Terminal-Demo" width="45%" />
  <br />
  <strong>Terminal</strong> — Ein tastaturzentrierter Arbeitsbereich zum Programmieren und Prüfen von Änderungen.
</p>

<p align="center">
  <img src="../images/web.png" alt="eingebetteter nxa-Web-Client" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="eingebetteter nxa-Web-Client" width="45%" />
  <br />
  <strong>Web &amp; Desktop</strong> — Ein visueller Arbeitsbereich für Projekte, Unterhaltungen und Einstellungen.
</p>

## Schnell und schlank

| Was wir gemessen haben | Ergebnis |
| --- | --- |
| Aufwärmstart der TUI bis zur Eingabereaktion des Composers, Median | **32,3 ms** auf macOS arm64 · **12,4 ms** auf Linux x86_64 |
| Lokaler integrierter macOS-arm64-Build | **1.426.561 Bytes** (~1,36 MiB) DMG, inklusive APP / WEB / SERVER / CLI / TUI |

Die Startzeiten stammen aus 30 Läufen pro Referenzhost und schließen die
Modelllatenz aus. Der Sicherheitsscan bei der ersten Ausführung unter macOS wird
separat ausgewiesen. Die DMG-Größe ist eine lokale Messung und keine Garantie
für jeden Release-Build.
[Belege zu den Startzeiten](../tasks/04-m0-gates.md) · [Paketgrößen und Kompatibilitätsmessungen](../measurements.md)

## Was du tun kannst

- **Verbinde ein Modell.** Streame mit Chat Completions, OpenAI Responses oder
  Anthropic Messages. Web-Presets umfassen OpenCode Go, DeepSeek, OpenAI, Ollama,
  Anthropic und OpenRouter.
- **Arbeite in einem Projekt.** Lies, durchsuche und bearbeite Dateien; führe
  sandboxisierte lokale Befehle aus. Wechsle in den schreibgeschützten Plan-Modus
  für die Untersuchung.
- **Behalte eine Unterhaltung.** Stelle gespeicherten Verlauf in der TUI oder in
  Web/Desktop mit aktivierter Server-Persistenz wieder her. Das Wiederherstellen
  des Verlaufs setzt niemals die Ausführung fort und spielt keine Tool-Aufrufe
  erneut ab.
- **Arbeite weiter, während der Agent läuft.** In Web/Desktop kannst du
  Aufforderungen in die Warteschlange einreihen, am nächsten sicheren
  Modellanfrage-Grenzpunkt steuern oder eine eigenständige `/btw`-Frage stellen.
  Geeignete lokale Web-/Desktop-Build-Sitzungen können schreibgeschützte
  Erkundung delegieren und standardmäßig Edit Helpers einsetzen, die disjunkte
  Dateien mit vom Host durchgesetzter Eigentümerschaft patchen; die TUI sammelt
  Ergebnisse schreibgeschützter Helfer explizit ein.
- **Erweitere mit lokalen Tools.** Web und Desktop können JSON-Manifeste lokaler
  Befehle unter Einstellungen → Plugins importieren. Aktivierte Tools laufen in
  der vorhandenen Projektsandbox; Aufrufe erfordern standardmäßig eine
  Genehmigung, und sitzungsbasierte Tools können für eine Aufgabe oder die
  laufende Sitzung genehmigt werden.
- **Füge Codenavigation und MCP-Tools hinzu.** Optionale Node.js-Tools ergänzen
  Git-Review, Projektprüfungen, das Abrufen von Dokumentation, mehrsprachige
  LSP-Navigation und eine Brücke für ausgewählte stdio-MCP-Tools, einmalig oder
  sitzungsbasiert. Sie werden nicht mitgeliefert und nicht automatisch geladen.
- **Bette nxa in eine vertrauenswürdige Anwendung ein.** Eine vom Host
  installierte, optionale Extension-Kontrollfläche (`nxa-extensions` plus der
  optionale Server-HTTP/SSE-Adapter) bietet undurchsichtige, projekt- und
  modellgebundene Grants, begrenzte Quittungen, Snapshots, Queue/Steer/Cancel,
  explizite Wiederherstellung und projizierte Ereignisbeobachtung. Sie ist
  standardmäßig deaktiviert, ist kein modellseitiges Tool und bietet keine
  Genehmigungsoberfläche.
- **Nutze Container bei Bedarf.** Container-Ausführung ist optional und
  experimentell. Lokale Ausführung ist die Standardeinstellung.

## Erste Schritte

Für die manuelle Installation wähle ein Paket aus den [GitHub Releases](https://github.com/immane/nxa/releases).
Alle drei umfassen das Terminal, Server mit eingebettetem Web und Headless.

| Plattform | Download | Start |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | Ziehe `nxa.app` in den Ordner Programme. Für das Terminal führe `/Applications/nxa.app/Contents/Resources/nxa tui` aus. |
| Linux, x86_64 | `.tar.gz` | Entpacke es, führe `python3 install.py "$HOME/.local/bin"` aus und starte dann `nxa tui`. Kein Desktop-Launcher. |
| Windows 11, x64 | `.zip` | Entpacke die gesamte ZIP-Datei. Führe `.\nxa-cli.exe tui` in PowerShell aus oder öffne `nxa.exe` für die Desktop-Beta mit [WebView2 und MXC](../../packaging/windows/README.md). |

**Windows-Beta:** Verwende bei einer Neuinstallation das Terminal. Der angeheftete
MXC-Download des Desktop-Clients ist noch nicht veröffentlicht, daher setzt der
Desktop-Start eine bereits vorhandene verifizierte Installation dieser Komponente
voraus.

Quellarchive und die SHA-256-Hashes der Pakete sind auf der Release-Seite
aufgeführt. Siehe den [Schnellstart](../../QUICKSTART.md) für Builds aus dem
Quellcode und die Einrichtung. Unter Unix öffnet `nxa config` den Assistenten für
Anbieter und Modell. Um den Browser-Client zu nutzen, starte `nxa server`
(Windows: `.\nxa-cli.exe server`) und öffne `http://127.0.0.1:8471/`. Echte
Projekt-Tools erfordern eine explizite Konfiguration; siehe
[Web-Einrichtung](../design/14-web-client.md).

## Architektur

Eine Engine bedient zwei Transports. `nxa-bootstrap` löst Konfiguration,
Anmeldedaten, Tools, Richtlinien und den ausgewählten Session-Store auf, setzt
dann eine Sitzung zusammen und gibt deren `nxa-runtime`-Handle zurück. Der
Loopback-Server-Adapter für HTTP/SSE bedient den Browser und die Desktop-App.
Gepackte TUI-Builds steuern einen privaten Headless-Kindprozess über das
stdio-Protokoll in `nxa-wire`; normale Cargo-Builds behalten das
In-Process-Backend für die Entwicklung.

Der Kern definiert Typen und Verträge. Die Runtime besitzt Ausführung und
Richtlinien; Transports, Anbieter, Tools und Speicherung werden über schmale
Schnittstellen angebunden. Das optionale Crate `nxa-extensions` besitzt die
transportneutrale Extension-Domäne: vom Host ausgestellte bereichsgebundene
Grants und Quittungen, begrenzte Ereignisprojektion, Abgleich und abgeschlossene
Protokollhelfer. Sein HTTP/SSE-Adapter ist im Server isoliert und nur über eine
explizite Host-API aktiviert; `nxa-headless` behält sein separates
v1-stdio-Profil und installiert diese Kontrollfläche niemals. Aktuelle
Multicall-Releases bieten ein Live-[`nxa run`](../../QUICKSTART.md#run-one-prompt-from-the-command-line)
ohne Tools; ältere Pakete nicht. Der ältere Einstieg `nxa headless TASK` bleibt
ein skriptgesteuerter Testläufer. Die [Shared-Engine-Aufgabe](../tasks/17-shared-engine-bootstrap.md)
dokumentiert die Transportaufteilung und die Paketierungsstufen.

```mermaid
flowchart TB
    TUI["TUI<br/>Terminalpräsentation"]
    Web["Web / Desktop-App<br/>Browser oder System-Webview"]

    subgraph Transports["Transport-Adapter"]
        Headless["Headless-stdio-Adapter<br/>Private Pipes + nxa-wire-Frames"]
        Server["Server-HTTP/SSE-Adapter<br/>Loopback, Authentifizierung, statische Web-Assets"]
    end

    Bootstrap["nxa-bootstrap<br/>Konfiguration, Anmeldedaten, Tools, Richtlinien, Store"]
    Core["Domänenkern<br/>Typen, Übergänge, Verträge"]
    Runtime["Agent-Runtime<br/>Richtlinien, Lebenszyklus, Abbruch"]
    Context["Kontext-Engine: nxa-context<br/>Schätzung, sichere Reduktion, Speicherprojektion"]
    Provider["Anbieter-Adapter<br/>Protokoll und Direkt-/Relay-Routing"]
    Tools["Tool-Ausführungsadapter"]
    Container["Container-Umgebungs-Crate<br/>Gateway, Worker, Zuordnung, Lebenszyklus"]
    Store["nxa-session<br/>TUI-Standard; Server optional"]
    Builtin["Eingebaute Rust-Coding-Tools"]
    Bridge["Befehls-Plugin-Adapter<br/>Manifest + sandboxisierte Laufzeit"]
    Plugins["Vom Benutzer installierte lokale Befehle<br/>Prüfungen, LSP, MCP-Brücke"]
    App["Optionaler Anwendungs-Host / SDK<br/>TypeScript oder Python, privater Kindprozess oder bereichsgebundenes HTTP"]
    Extension["nxa-extensions<br/>Bereichsgebundene Grants, Quittungen, Beobachtung, Protokoll"]

    TUI <-->|Befehle / Ereignisse| Headless
    TUI -. "In-Process-Entwicklungs-Backend" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Sitzungsaufbau| Runtime
    Bootstrap -. "optionale Container-Komposition" .-> Container
    Bootstrap -->|"Öffnet ausgewählten Store"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|Anbieter-Port| Provider
    Runtime <-->|Tool-Port| Tools
    Container -. "Datei- und Befehlsausführer" .-> Tools
    Runtime <-->|Store-Port| Store
    Tools -->|Direkte Aufrufe| Builtin
    Tools --> Bridge
    Bridge -->|"Begrenzte argv- oder stdin-Übergabe"| Plugins
    App -. "privater stdio-Kindprozess + SDK" .-> Headless
    App -. "bereichsgebundenes HTTP/SSE" .-> Server
    Server -. "vom Host installierter Adapter<br/>standardmäßig deaktiviert" .-> Extension
    Extension -.-> Core
```

<details>
<summary>Container-Topologie</summary>

```mermaid
flowchart LR
    Runtime["Bootstrap / Runtime<br/>lokale oder optionale Container-Tools"]
    ContainerTools["Feature-gesteuerte Container-Adapter<br/>Datei-Tools + host_exec"]
    Session["Vergängliche oder verwaltete Zuordnung<br/>Run-Leases, Plan / Build, Quarantäne"]
    Transport["Begrenzter Docker-CLI-Transport"]
    Owner["Zustandsdatensatz nur für den Eigentümer<br/>fail-closed bei Überbleibseln"]
    Daemon["Lokale Docker Engine<br/>oder Docker Desktop VM"]
    Gateway["Gateway-Container<br/>nftables + DNS"]
    Workload["Build- oder Plan-Workload-Container<br/>Keeper + Worker"]
    Workspace["Ausgewählte Host-Projekte<br/>primär + explizite zusätzliche Mounts"]

    Runtime -->|"explizite Container-Auswahl"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "teilt den Netzwerk-Namespace" .-> Gateway
    Workspace -->|"schreibgeschützter oder Lese-/Schreib-Bind"| Workload
```

</details>

<details>
<summary>Ablauf der Agent-Ausführung</summary>

Die Abfolge zeigt aktivierte Persistenz; der abschließende Checkpoint bedeutet
nicht, dass die Ausführung nach einem Absturz fortgesetzt werden kann.

```mermaid
sequenceDiagram
    autonumber
    participant UI as Oberfläche
    participant Runtime
    participant Provider
    participant Tool
    participant Store as Sitzungsspeicher

    UI->>Runtime: Aufgabe übermitteln
    Runtime-->>UI: RunStarted

    loop Modell-/Tool-Zyklus innerhalb der Grenzen
        Runtime->>Provider: Begrenzte Runde anfordern
        loop Stream-Fragmente
            Provider-->>Runtime: Normalisierte Deltas
            Runtime-->>UI: Gebündelter Text / Vorschauen
        end
        Provider-->>Runtime: Vollständige Runde

        opt Vollständige Runde fordert Tools an
            loop Jeder Aufruf in deklarierter Reihenfolge
                Runtime->>Runtime: Validieren und autorisieren
                opt Genehmigung erforderlich
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Genauen Aufruf genehmigen
                end
                opt Persistenter Aufruf mit Seiteneffekten
                    Runtime->>Store: Operationsabsicht aufzeichnen
                    Store-->>Runtime: Dauerhaftigkeit bestätigt
                end
                Runtime->>Tool: Bereichsgebundenen Aufruf ausführen
                Tool-->>Runtime: Ergebnis und Effektzustand
                Runtime->>Store: Runde und Ergebnis aufzeichnen
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: Abschließenden Checkpoint speichern
    Store-->>Runtime: Persistenzstatus
    Runtime-->>UI: RunFinished
```

</details>

### Erweiterungen

Eingebaute Tools laufen im Prozess oder innerhalb der Workload, wenn
Container-Ausführung ausgewählt ist. Web und Desktop können lokale
Befehls-Tool-Manifeste unter **Einstellungen → Plugins** importieren.
v2-Manifeste erhalten schemavalidierte JSON-Daten über stdin, Plugins laufen mit
einem privaten `TMPDIR` und `HOME`, und macOS kann einem v2-Plugin ein
schreibgeschütztes Laufzeitverzeichnis gewähren. Sitzungsbasierte Tools können
einmal, für die Aufgabe oder für die laufende Sitzung genehmigt werden. Grants
sind auf ein Tool begrenzt und werden nicht aus dem Verlauf wiederhergestellt.

Die optionalen Node.js-Tools in [`plugins/`](../../plugins/README.md) ergänzen
Git-Review, Projektprüfungen, das Abrufen von Dokumentation, mehrsprachige
LSP-Navigation und eine Brücke für ausgewählte stdio-MCP-Tools. Der Kern
implementiert keine allgemeine MCP-Unterstützung, und es gibt keine
Plugin-API für Browser-Code; Browserautomatisierung ist über einen ausgewählten
MCP-Dienst verfügbar. Siehe den [Plugin-Leitfaden](../design/04-tool-plugins.md).

Für die Steuerung auf Anwendungsebene trennt [`extensions/`](../../extensions/README.md)
das gemeinsame sprachneutrale Protokoll vom sprachspezifischen Code:

- [`extensions/protocol/`](../../extensions/protocol/) enthält das versionierte
  Schema und Konformitäts-/Wire-Fixtures.
- [`extensions/typescript/`](../../extensions/typescript/README.md) enthält das
  TypeScript-SDK, den Goal-Referenzhost samt Richtlinie, deterministische
  Programmiernachweis-/Verifizierer-Helfer und Node-Tests.
- [`extensions/python/`](../../extensions/python/README.md) enthält das
  abhängigkeitsfreie Python-Paket `nxa_sdk` für private
  stdio-Kindprozesssitzungen und bereichsgebundenes HTTP/SSE, mit Tests
  ausschließlich auf Basis der Standardbibliothek.

Das experimentelle Crate `nxa-extensions` ist eine transportneutrale Domäne für
vom Host ausgestellte, projekt- und modellgebundene Grants, begrenzte Quittungen
und ein optionales privates dauerhaftes Ledger, Ereignisprojektion und Abgleich
sowie abgeschlossene Protokollhelfer. Der Server besitzt nur den optionalen
HTTP/SSE-Adapter, der über eine explizite Host-API aktiviert wird; er ist
standardmäßig deaktiviert, hat keinen CLI-, Konfigurations- oder
Modell-Tool-Aktivierungspfad und bietet keine Genehmigungsoberfläche.
`nxa-headless` behält sein separates v1-stdio-Profil. Grants und Tokens bleiben
nur im Speicher; ein vertrauenswürdiger Host kann optional ein privates
dauerhaftes Ledger für begrenzte Quittungen und Generationsuntergrenzen öffnen.
Getestete Operationen umfassen Sitzungserstellung/-wiederherstellung,
schreibgeschütztes Absenden, Queue/Steer/Cancel, Snapshots und projizierte
Beobachtung.

Das Goal-Beispiel läuft als vertrauenswürdiger lokaler Vordergrundcode über einen
privaten schreibgeschützten Headless-Kindprozess mit explizit geprüfter
Wiederherstellung und Kontextrotation. Es ist keine Sandbox und keine
mitgelieferte Komponente, und die Manifest-/Beleg-Helfer sind testgestützte
Bausteine und kein automatischer Drittanbieter-Loader. Siehe das
[Erweiterungsdesign](../design/17-extensibility.md), den
[Kontrollvertrag](../contracts/07-extension-control.md) und den
[Aufgabeneintrag](../tasks/20-extensibility.md).

## Tests und Belege

- **CI:** Workspace-Tests unter macOS und Ubuntu sowie Formatierung, Clippy,
  Dokumentation und Offline-Prüfungen der Benchmark-Tools.
- **Separate Prüfungen:** Web-Regressionstests, Tests für Node-Befehls-Plugins
  und TypeScript-Erweiterungen, Python-SDK-Tests, Offline-Release-Packaging-Tests
  und macOS-Launcher-Smoke-Tests. Docker-Prüfungen, die eine bereitgestellte
  Umgebung benötigen, sind optional. Siehe den [Testleitfaden](../testing.md).
- **Gemessene Workloads:** [M0-Referenzbelege](../tasks/04-m0-gates.md),
  [SWE-bench-Laufhistorie](../research/agent-benchmarks.md) und das
  [16K-Kontext-Experiment](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments).
  Dies sind eingegrenzte Ergebnisse, keine Gesamterfolgsquote.

## Sicherheit und Vertrauen

Der Server bindet an Loopback. Konfigurierte Anbieter und echte Tools erfordern
eine Authentifizierung; lokale Befehlsausführung erfordert eine
Betriebssystem-Sandbox. Der Entwicklungsmodus erlaubt Projekt-/Temporär-Operationen
und fragt vor externem Zugriff nach; `--strict-tools` bestätigt zusätzlich
Änderungen und Befehle. Plugin-Genehmigungen für Aufgaben und Sitzungen liegen
nur im Speicher, sind auf ein Tool begrenzt und werden niemals aus dem Verlauf
wiederhergestellt. Die Erweiterungskontrolle auf Anwendungsebene wird vom Host
installiert und ist optional: Grants sind undurchsichtig, projekt- und
modellgebunden, laufen ab und werden vor Versand und Zustellung erneut geprüft;
Ereignisse, Modelltext und Beobachtungen können keine Erweiterung installieren
oder hochstufen, und es gibt keine Genehmigungsoberfläche für Erweiterungen. Der
Goal-Host ist vertrauenswürdiger Code auf Betreiberseite, keine Sandbox für
feindlichen Code. Tool-Netzwerkzugriff ist standardmäßig aktiviert und kann
unabhängig vom Anbieterzugriff deaktiviert werden. Abbruch ist kein Rollback,
und die experimentelle Container-Ausführung ist keine genehmigte
Isolationsgrenze. Siehe [Sicherheit](../../SECURITY.md) und das
[Sicherheitsdesign](../design/06-security.md).

## Projektstatus

**0.5.1-beta.2.** Die abgegrenzten M0–M4-Gates sind für ihre dokumentierten
Referenzumgebungen abgeschlossen. Der bedarfsgesteuerte
M5-Erweiterbarkeitsausschnitt ist experimentell und optional: vom Host
installierte bereichsgebundene Erweiterungskontrolle, Protokoll-/SDK-Fixtures
sowie der TypeScript-Goal-Pilot und das Python-SDK sind implementiert und lokal
verifiziert – kein Drittanbieter-Erweiterungsmarktplatz und keine
Isolationsgarantie. Produktions- und Sicherheitsreife werden nicht beansprucht.
[Migrationsstatus](../tasks/08-architecture-migration.md) · [Mitwirken](../../CONTRIBUTING.md)

### Vision

Halte den Ausführungskern klein und gib Modellen die Belege, die sie brauchen,
ohne ein stetig wachsendes Transkript wiederzugeben. Kontextschätzung und
Kompaktierung sind implementiert; [Semantic IR und compiler-inspirierter Speicher](../research/task-context-compiler.md)
bleiben Forschung.

## Lizenz

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
