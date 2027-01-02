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
  <strong>Führe Agenten überall aus.</strong><br />
  Von kleinen Computern bis zu Browsern.
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">Playground ausprobieren</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">Herunterladen</a> ·
  <a href="#erste-schritte">CLI installieren</a> ·
  <a href="../index.md">Dokumentation</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="nxa-Diskette mit der Beschriftung 1,44 MB" width="216" /><br />
  <strong>Ein Coding-Agent, der auf eine Diskette passt.</strong><br />
  Ein Mac-Disk-Image mit 1,37 MiB. Fünf Arten zu starten.<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Lizenz: MIT" /></a>
  <a href="../tasks/26-final-core-boundary-and-freeze.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="Phase: Beta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <strong>Deutsch</strong> · <a href="README.fr.md">Français</a> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

Bitte nxa, einen Fehler zu verfolgen, eine Codebasis zu erklären oder eine
Änderung vorzunehmen und die Prüfungen auszuführen. Drücke im Terminal **Tab**,
um zwischen **Plan** und **Build** zu wechseln. Wähle im Web-Client **Nur lesen**,
um ohne Änderungen oder Befehle zu untersuchen. Dieselbe Rust-Runtime treibt
beide Oberflächen und die Desktop-Apps an.

**[v0.7.0-beta.0 ist die veröffentlichte Task-26-Beta/Vorabversion](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0).**
Sie ergänzt die eingefrorene Kern-/Erweiterungsgrenze, die drei lokalen
Berechtigungsmodi (Strict, Development und vom Bediener ausgewähltes
Unrestricted) sowie die 0.7-Beta-Paketmatrix; eine stabile Version `0.7.0` ist
nicht geplant. GitHub Latest bleibt `v0.6.1-beta` (keine Vorabversion), daher
lädt der Standard-curl-/PowerShell-Installer weiterhin `v0.6.1-beta`; lade
`v0.7.0-beta.0` von seiner Release-Seite herunter oder installiere es über
Homebrew. Unter macOS und Linux kannst du ein Projekt untersuchen, mehrere
Dateien bearbeiten, Prüfungen ausführen und Fehler beheben, ohne Docker, Plugins
oder ein SDK zu installieren. Ein Upgrade von v0.6.0-beta behält deine
Konfiguration, deine gespeicherten Revision-6-Sitzungen und deine
Plugin-Berechtigungen bei. Siehe die
[Versionshinweise zu v0.7.0-beta.0](../releases/v0.7.0-beta.0.md).

> **Windows Beta:** Natives Windows x64 ist weiterhin eine eingeschränkte Beta:
> TUI- und Headless-Sitzungen können nur lesen und auflisten; der Desktop- /
> Windows-Beta-Server ergänzt begrenzte Suche, das Anlegen neuer Dateien und
> MXC-PowerShell mit festem Aufrufmuster. Es gibt kein `host_patch`, kein
> Überschreiben, keine Skills, Helpers, Plugins, Hintergrundaufgaben, Container,
> Peer-Runtime oder Modi Development/Unrestricted. Der Desktop-Launcher benötigt
> außerdem WebView2 und die separat verteilte, gepinnte MXC-Komponente. Die
> native Windows-Parität mit macOS/Linux ist ein Plattform-Arbeitspaket nach dem
> Freeze und bleibt der Weg zum vollen Funktionsumfang für NTFS-Checkouts direkt
> am Ort. Die Windows Beta arbeitet mit dem oben beschriebenen eingeschränkten
> Toolset direkt auf NTFS. Für den vollständigen Funktionsumfang nutze heute die
> macOS-/Linux-Pakete; WSL2 kann das Linux-x86_64-Paket für Repositories im
> WSL-ext4-Dateisystem ausführen, aber NTFS-Checkouts unter `/mnt/c` sind kein
> validierter Weg zum vollen Funktionsumfang. Siehe
> [Details zum Windows-Paket](../../packaging/windows/README.md).

## In Aktion

<p align="center">
  <img src="../images/demo.gif" alt="nxa-Terminal-Demo" width="45%" /> &nbsp; <img src="../images/tui.png" alt="nxa-Terminal-Arbeitsbereich" width="45%" />
  <br />
  <strong>Terminal</strong> — Ein tastaturzentrierter Arbeitsbereich zum Programmieren und Prüfen von Änderungen.
</p>

<p align="center">
  <img src="../images/web.png" alt="eingebetteter nxa-Web-Client" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="nxa-Darstellungseinstellungen" width="45%" />
  <br />
  <strong>Web &amp; Desktop</strong> — Ein visueller Arbeitsbereich für Projekte, Unterhaltungen und Einstellungen.
</p>

## Playground ausprobieren

**[Den Playground öffnen →](https://nxa.lam.wiki/#demo)** · Keine Installation erforderlich.

Eine Linux-VM startet in deinem Browser-Tab. **App**, **Terminal**, **Dateien**,
**Shell** und **Vorschau** teilen sich einen Arbeitsbereich. Wähle in der App oder
im Terminal **Free (Auto)**, um ohne API-Schlüssel zu starten, und füge dann diese
Aufforderung ein:

> Baue einen Fokus-Timer in `site/index.html` mit einem 25-Minuten-Countdown,
> Start-, Pause- und Reset-Schaltflächen und einem Fortschrittsring. Verwende
> eine einzelne HTML-Datei.

Öffne **Vorschau**, um den Timer auszuprobieren, sieh dir den Code in **Dateien**
an und bitte nxa dann, eine fünfminütige Pause hinzuzufügen. Für ein serverseitiges
Beispiel bitte nxa, abgeschlossene Sitzungen mit einem [QuickJS-`.qjs`-Endpunkt](../../website/README.md)
zu speichern. Verwende **Speichern** in der Playground-Symbolleiste, um einen
Checkpoint in diesem Browser zu behalten.

Der Code läuft in der Browser-VM. Modellanfragen gehen an den ausgewählten Anbieter.
[Free (Auto)](../../QUICKSTART.md#free-auto) sendet Unterhaltungskontext, Code und
Tool-Ergebnisse an Kilo oder Vireonix, die diese protokollieren oder zum Training
verwenden können.

<details>
<summary>Playground-Architektur · Was läuft in deinem Browser?</summary>

```mermaid
flowchart TB
    subgraph Browser["Browser-Tab"]
        Views["App · Terminal · Dateien · Shell · Vorschau"]
        Worker["WebVM-Worker · v86"]
        Storage[("Lokale Checkpoints<br/>OPFS + IndexedDB")]
        Bridge["Anbieter-Brücke"]

        subgraph Linux["Linux-Gast"]
            Agent["nxa-webvm-agent"]
            NXA["nxa-Server · TUI + Headless"]
            Shell["Shell"]
            Site["Vorschau-Server · QuickJS"]
            Files[("Gemeinsame Dateien · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"UI-Anfragen und Terminal-E/A"| Worker
        Worker <-->|"Speichern und Wiederherstellen"| Storage
        Worker <-->|"Virtuelle Konsolenkanäle"| Agent
        Worker <-->|"Modellanfragen und -antworten"| Bridge
    end

    Bridge <-->|"HTTPS · Streaming"| Provider["Ausgewählter Modellanbieter"]
```

[Die WebVM-Kanäle und Runtime-Grenzen erkunden](../../website/README.md#runtime-boundaries)

</details>

## Schnell und schlank

| Messung | Ergebnis |
| --- | --- |
| [Task-26-Beta-Verifikation des Full-DMG](../tasks/evidence/26m-release.md) | **1,436,998 Bytes** — die App, Web-Client, Server, CLI und TUI passen auf eine 1,44-MB-Diskette, 37,562 Bytes unter dem strengen Grenzwert. Nur das Full-DMG unterliegt der Größenbeschränkung. |
| [Lokaler Server, Messung des 0.6.0-beta-Kandidaten](../measurements.md#task-25-combined-macos-builds) | **18.5 ms** Median vom Start bis zum ersten erfolgreichen Healthcheck über sieben Starts · **7.53 MiB** Median-RSS im Leerlauf. Es wurde kein Modellanbieter konfiguriert. |
| [Aufwärmstart des Terminals, M0-Referenz-Builds](../tasks/04-m0-gates.md) | **12.4 ms** auf Linux x86_64 · **32.3 ms** auf macOS arm64. Median der Zeit bis zur ersten Eingabereaktion über 30 Starts pro Host, ohne Modelllatenz. |
| TUI + Headless nach 10 Runden in einer lokalen Playground-VM | **3.35 MiB** Proportional Set Size (PSS) · **7.63 MiB** summierte Resident Set Size (RSS). |

<details>
<summary>Was die Speicherwerte umfassen</summary>

Wir haben nxa v0.5.2-beta.0 in einer 128-MiB-Linux-WebVM in Chrome mit dem
Modell `kilo-auto/free` von Kilo ausgeführt. Nach neun kurzen Aufforderungen zum
Rechnen und einer Aufgabe zum Lesen einer Datei meldete `/proc/<pid>/smaps_rollup`
1,794 KiB PSS für die TUI und 1,634 KiB für ihren Headless-Kindprozess. Das sind
insgesamt **230 KiB mehr** als direkt nach der Modellauswahl.

PSS teilt gemeinsam genutzte Seiten auf Prozesse auf. Beim Summieren von RSS
werden gemeinsam genutzte Seiten mehrfach gezählt. Dies sind Messwerte vom Ende
des Laufs für diese beiden Prozesse, nicht die Spitzenauslastung oder der
Speicherbedarf von Chrome, dem Emulator oder dem Webserver. Längere Verläufe und
größere Tools können mehr Speicher benötigen.

[Weitere Messungen und Methodik](../measurements.md)

</details>

## Telefone und kleine Computer

**Telefone und Tablets.** Auf schmalen Bildschirmen schiebt der Web-Client die
Seitenleiste in eine Schublade und lässt dich Projekte über das
Nachrichten-Eingabefeld wechseln. Um nxa auf einem anderen Rechner zu erreichen,
brauchst du einen sicheren Tunnel zu diesem Host. Der
[lokale Server](#den-web-client-lokal-ausführen) lauscht nur auf der
Loopback-Schnittstelle.

**Raspberry Pi.** Wir haben nxa sowohl auf dem **Raspberry Pi Zero W v1.1**
als auch auf dem **Raspberry Pi 3 B+** getestet. Aktuelle Releases enthalten
keine Raspberry-Pi-Binärdatei.

In unserem [Pi-3-B+-Test](../measurements.md#raspberry-pi-3-compatibility-probe)
absolvierte ein benutzerdefinierter ARMv7-Build von v0.3.0-alpha einen Lauf über
11 Runden mit 13 Tool-Aufrufen auf einer Platine mit 927 MiB RAM. Der Pi führte
den Agenten und die Tools aus, während ein Remote-Anbieter das Modell ausführte.
Der Server verwendete im Leerlauf **3.58 MiB RSS**.

Auf dem Pi Zero W haben zwei Live-Sitzungen
[Microcosm](https://github.com/immane/microcosm) gebaut und lokalisiert – eine von WorldBox inspirierte
Zivilisationssimulation mit einer abhängigkeitsfreien C++17-Engine und einem Canvas/Web-Client.
Die [ursprüngliche Live-Coding-Sitzung mit 201 Runden](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)
dauerte 6h15m (6h47m gesamte Sitzungszeit nach einem manuellen Resume nach einem Provider-Timeout),
mit der TUI bei etwa 10.6 MiB RSS und dem Spielservice bei 4.9 MiB.

<details>
<summary>Ein zweites i18n-Follow-up · Messwerte, Erkenntnisse und Demo-Video</summary>

Ein zweites [i18n-Follow-up](../measurements.md#i18n-follow-up-2026-12-26) fügte in 2h32m52s (289 Runden,
plus ein 2m57s langes Neustart-Follow-up für den Livegang) eine standardmäßig englische, auf
Chinesisch umschaltbare Benutzeroberfläche hinzu. Damit wuchs das Projekt auf ~11.3k Zeilen C++- und
Web-Quellcode, und die geschätzten Provider-Gesamtkosten beider Sitzungen lagen zu Listenpreisen bei
~$1.10. Die Messungen dokumentieren außerdem Swap-Druck durch Kompilierung auf dem Gerät,
Headless-Browser-Prüfungen und die Harness-Probleme, die diese Läufe aufdeckten: ein 600-s-Timeout
ohne automatische Wiederholung, ein veralteter Live-Service nach dem i18n-Lauf und ein
Fake-DOM-Smoke-Test, der rund 32 Minuten lang hing.

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — von nxa auf einem Raspberry Pi Zero W gebaut und lokalisiert · <a href="https://github.com/immane/microcosm">Quellcode</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">1080p-MP4 (48.8 s)</a></sub>
</p>

</details>

## Was du tun kannst

- **Prüfe eine Änderung.** Durchsuche ein Projekt, folge einem Aufruf über
  Dateien hinweg und führe Prüfungen im ausgewählten Berechtigungsmodus aus:
  sandboxisiertes Development (Standard), Strict oder vom Bediener
  ausgewähltes Unrestricted für Umgebungen, in denen eine externe VM die
  Isolierung übernimmt. Bitte nxa, den Diff zu erklären, bevor du Änderungen
  vornimmst.
- **Wähle dein Modell.** Nutze Free, verbinde einen Anbieter wie DeepSeek,
  OpenAI, Anthropic oder OpenRouter oder führe [Ollama lokal aus](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end).
- **Arbeite weiter, während der Agent läuft.** In Web und Desktop kannst du
  eine Folgeaufforderung in die Warteschlange einreihen, die nächste Runde
  steuern oder eine separate `/btw`-Frage stellen. In unterstützten lokalen
  Projekten können Helpers parallel erkunden oder separate Dateien bearbeiten.
- **Prüfe einen Hintergrundbefehl.** In einer neuen lokalen Entwicklungssitzung
  unter macOS oder Linux kannst du mit `/tasks` in Web oder der gepackten TUI
  die neueste Ausgabe lesen oder einen Befehl stoppen. Die Linie v0.6.1-beta hat
  einen Fehler behoben, bei dem Bytes verloren gehen konnten, wenn mehrere
  Befehle gleichzeitig Ausgaben erzeugten.
- **Mach dort weiter, wo du aufgehört hast.** Schließe unter macOS eine
  Unterhaltung in der App und setze sie in der TUI fort. Unter Windows teilen
  sich Desktop-, TUI-, Headless- und CLI-Sitzungen einen privaten
  Revision-6-Checkout-Store. Das Wiederherstellen einer Sitzung spielt niemals
  Tool-Aufrufe erneut ab.
- **Verbinde eine Anwendung oder einen unabhängigen Client.** Die
  [Python-, Rust- und TypeScript-SDKs](../../extensions/README.md) verwenden
  bereichsgebundene Grants, Beobachtungen und Quittungen, ohne den Bearer des
  Bedieners oder den Genehmigungskanal zu erhalten; der Peer-v2-Vertrag und der
  Referenz-Host aus Task 26 bleiben bis zum Produktions-Host aus Task 27
  experimentell. Siehe [Erweiterungen](#erweiterungen).
- **Automatisiere eine Aufgabe.** Sende eine [Aufforderung ohne Tools](../../QUICKSTART.md#run-one-prompt-from-the-command-line)
  mit `nxa run "Explain HTTP 429"` oder steuere eine Headless-Sitzung aus [Python](../../extensions/sdk/python/README.md), [Rust](../../extensions/sdk/rust/README.md)
  oder [TypeScript](../../extensions/sdk/typescript/README.md).

## Erste Schritte

**Du aktualisierst?** Lies die [Versionshinweise zu v0.7.0-beta.0](../releases/v0.7.0-beta.0.md)
für die 0.7-Beta und die [v0.6.1-beta-Hinweise](../releases/v0.6.1-beta.md) für
den GitHub-Latest-Kanal. Bestehende Revision-6-Sitzungen, Konfiguration und
Plugin-Berechtigungen bleiben ab v0.6.0-beta kompatibel; alte, gemischte oder
mit `.migration.json` markierte Sitzungsspeicher werden unverändert abgelehnt:
[sichere den alten Speicher und beginne neu](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion).
Der aktuelle Speicher importiert oder konvertiert keine alten Snapshots, und die
Ablehnung lässt die alten Dateien unangetastet. Die 0.7-Beta-Linie bleibt
Vorabversion; ihre Extraktions-, Kompatibilitäts- und Migrationsprotokolle
stehen im [26M-Release-Protokoll](../tasks/evidence/26m-release.md) und in der
[Capability-Matrix](../tasks/evidence/26m-capability-matrix.md).

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

Die Installer laden die neuesten Terminal-Artefakte ohne Vorabversion von
GitHub Latest (derzeit `v0.6.1-beta`) herunter und überprüfen deren
SHA-256-Prüfsummen. Da `v0.7.0-beta.0` als Vorabversion markiert ist, lade seine
Terminal-Artefakte ausdrücklich von der Release-Seite herunter oder installiere
es über Homebrew. Unter macOS und Linux legt der Installer `nxa` in
`~/.local/bin` ab. Bevor du die TUI startest,
registriere deinen Projektordner im Projektkatalog des Servers oder
[ordne den Standard-Arbeitsbereich in `tui.json` zu](../../QUICKSTART.md#tui-shared-and-local-saved-sessions).
Die TUI benötigt diese Zuordnung, um den gemeinsamen Verlauf zu öffnen.

Führe `nxa` in deinem Projekt aus, wähle **Free (Auto)** oder verbinde einen
Anbieter und versuche dann: *„Verfolge, wie dieses Projekt startet, und zeig mir,
wo ich einen Test hinzufügen kann.“*
Mit `:connect` oder `/connect` fügst du einen Anbieter hinzu, mit `:model`
wechselst du Modelle. `nxa sessions list` zeigt gespeicherte Sitzungen an (unter
Windows verwende `.\nxa-cli.exe sessions list --project <checkout> --json`).
Unter Windows nutzen TUI und Desktop den privaten Revision-6-Checkout-Store;
alte, gemischte oder nicht unterstützte Snapshot-Layouts werden unverändert
abgelehnt und können gesichert und zurückgesetzt werden.

[Details zum Installer und Beta-Fallback](../../QUICKSTART.md#install-the-terminal) ·
[Aus dem Quellcode bauen](../../QUICKSTART.md#start-from-source)

### Pakete und manuelle Downloads

Die 0.7-Beta-Paketmatrix trennt die vollständige Desktop-App, das
Terminal-/Browser-Paket server+web+tui und das minimale
CLI-/Headless-/Server-API-Paket. Nur das macOS-Full-DMG unterliegt der strengen
Disketten-Grenze von `< 1,474,560` Bytes; minimale Pakete und server+web+tui
werden ohne diese gemessen. Die `0.7.0-beta.0`-Artefakte sind auf der
[Release-Seite](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0)
veröffentlicht und die Homebrew-Formeln in `immane/tap`; GitHub Latest bleibt
`v0.6.1-beta`, da die 0.7-Version eine Vorabversion ist.

| Plattform | Paket | Inhalt | Start |
| --- | --- | --- | --- |
| macOS, Apple Silicon | **Full** `.dmg` | App, eingebettetes Web, Server, TUI, CLI und Headless | Ziehe `nxa.app` in den Ordner Programme. Für das Terminal führe `/Applications/nxa.app/Contents/Resources/nxa tui` aus. |
| macOS, Apple Silicon | **server+web+tui** `.tar.gz` / Homebrew `nxa` | CLI, Headless, Server, eingebettetes Web und TUI; keine Desktop-App | Entpacke und führe `python3 install.py "$HOME/.local/bin"` aus. Aus dem [Tap](https://github.com/immane/homebrew-tap): `brew install immane/tap/nxa`. |
| macOS, Apple Silicon | **minimal** `.tar.gz` / Homebrew `nxa-runtime` | CLI, `headless --stdio` und Server-API; TUI/Web/App deaktiviert | Entpacke und führe `python3 install.py "$HOME/.local/bin"` aus. Aus dem [Tap](https://github.com/immane/homebrew-tap): `brew install immane/tap/nxa-runtime`. |
| Linux, x86_64 | **minimal** / **server+web+tui** `.tar.gz` | Dieselbe Aufteilung in minimal und server+web+tui ohne Desktop-App | Entpacke und führe `python3 install.py "$HOME/.local/bin"` aus; starte `nxa` für das Terminal oder den Server. |
| Windows 11, x64 | **minimal** `.tar.gz` | CLI, Headless und Server-API (`nxa-cli.exe`) | Entpacke und führe `.\nxa-cli.exe` für CLI/Headless/Server aus; TUI/Web/App sind deaktiviert. |
| Windows 11, x64 | **Full** `.zip` | Desktop-App (`nxa.exe`) und Konsole/Backend (`nxa-cli.exe`) mit WebView2/MXC | Entpacke die ZIP-Datei und führe `.\nxa-cli.exe tui` aus, oder öffne `nxa.exe` für die Desktop-Beta. |
| i686 WebVM | `nxa-i686-linux-musl` | Browser-Gastbinärdatei; unverändert durch Task 26 | Wird vom [Playground](#playground-ausprobieren) verwendet; keine native Installation. |

Die Homebrew-Formeln `nxa` und `nxa-runtime` installieren beide die ausführbare
Datei `nxa` und erklären einen Konflikt, installiere daher nur eine davon. Der
Windows-Beta-Desktop-Launcher erfordert WebView2 und die separat veröffentlichte
angeheftete [MXC-Komponente](../../packaging/windows/README.md)
(`mxc-component-v1.1.0`); das Terminal läuft ohne MXC. Die macOS-Beta-Pakete
sind ad-hoc signiert: Homebrew- und `curl`-Downloads sind nicht unter Quarantäne
gestellt und laufen ohne Gatekeeper-Abfragen, während eine im Browser
heruntergeladene DMG- oder `.tar.gz`-Datei unter Quarantäne gestellt ist und
möglicherweise ausdrücklich über „Trotzdem öffnen“ geöffnet werden muss;
Developer-ID-Signierung und Notarisierung bleiben künftige Arbeit für stabile
Releases.

### Den Web-Client lokal ausführen

Führe `nxa server` aus (`.\nxa-cli.exe server` in der Windows-ZIP) und öffne
[http://127.0.0.1:8471/](http://127.0.0.1:8471/), um die Oberfläche zu erkunden.
Der Server enthält den Web-Client. Standardmäßig sind Arbeitsbereichs-Tools und
der Projektkatalog deaktiviert (`--tools none`); das entfernte `--tools fake`
wird mit dem Hinweis abgelehnt, `--tools none` zu verwenden. Unter macOS und
Linux verwenden lokale Tools mit `--tools real` standardmäßig Development und
akzeptieren `--permission-mode strict|development|unrestricted`; nur der
Bediener darf Unrestricted auswählen, und eine fehlende Sandbox fällt niemals
von Strict oder Development auf native Ausführung zurück. Unter Linux und macOS
erstellt oder verwendet ein eigenständiger `nxa server`, der mit `--tools real`
und seinem erforderlichen Authentifizierungstoken gestartet wurde, bei fehlender
Tools-Wurzel `~/nxa-workspace` als Standard-Arbeitsbereich anstelle des aktuellen
Verzeichnisses. Ein explizites `--tools-root` überschreibt
`defaults.launch.tools_root`, und eine nicht verfügbare explizite Wurzel lässt
den Start ohne Fallback fehlschlagen; Aufrufer, die das aktuelle Verzeichnis
benötigen, müssen `--tools-root "$PWD"` übergeben. TUI/Headless, WebVM, die
explizite Container-Autorisierung und die eigenständige Windows-Beta behalten
ihre bestehenden Einschränkungen; die Desktop-App verwendet ihr ausgewähltes
Startverzeichnis weiter. Dieses Standard-Arbeitsbereichsverhalten ist Teil der
veröffentlichten Beta `0.7.0-beta.0`.

Um zu chatten, auch mit **Free (Auto)**, lege `NXA_SERVER_TOKEN` auf ein zufälliges
hexadezimales Token mit 64 Zeichen fest. Starte `nxa server --auth-token-env NXA_SERVER_TOKEN`
und gib dasselbe Token in **Einstellungen** ein.
Damit authentifiziert sich dein Browser beim lokalen Server, nicht beim Modellanbieter.
Mit einem konfigurierten Modell öffnet der Client direkt den echten Arbeitsbereich;
ohne konfiguriertes Modell öffnet er die Anbieter-Einrichtung, während
zustimmungsgebundenes Free (Auto) verfügbar bleibt, und er startet niemals eine
simulierte Unterhaltung.
Siehe [Web-Einrichtung](../design/14-web-client.md) für Projekt-Tools und Berechtigungen.

## Architektur

Das gepackte Terminal spricht über stdio mit einem privaten Headless-Kindprozess.
Browser und Desktop-Apps verwenden den Loopback-HTTP/SSE-Server. Beide Pfade
nutzen `nxa-bootstrap`, um dieselbe Runtime zusammenzusetzen, die für Ausführung,
Zulassung, Berechtigungen, menschliche Genehmigung, Anmeldedaten,
Arbeitsbereichsisolierung, Budgets, Abbruch und dauerhafte Konsistenz zuständig
ist. Sie sieht einen authentifizierten Peer und bereichsgebundene Anfragen, keine
Erweiterungsregistrierung; externe Peers erhalten niemals den Bearer des
Bedieners, den menschlichen Genehmigungskanal oder eine uneingeschränkte private
Pipe.
[Wie die Transporte sich eine Engine teilen](../tasks/17-shared-engine-bootstrap.md) ·
[Task-26-Erweiterungsgrenze](../tasks/26-final-core-boundary-and-freeze.md)

```mermaid
flowchart TB
    TUI["TUI<br/>Terminalpräsentation"]
    Web["Web / Desktop-App<br/>Browser oder System-Webview"]
    CLI["CLI / One-Shot"]

    subgraph Transports["Transport-Adapter"]
        Headless["Headless-stdio-Adapter<br/>Private Pipes + nxa-wire-Frames"]
        Server["Server-HTTP/SSE-Adapter<br/>Loopback, Authentifizierung, statische Web-Assets"]
    end

    Bootstrap["nxa-bootstrap<br/>Konfiguration, Anmeldedaten, Tools, Richtlinien, Store"]
    Core["Domänenkern<br/>Typen, Übergänge, Verträge"]
    Runtime["Agent-Runtime<br/>Zulassung, Läufe, Budgets, Abbruch"]
    Modes["Ausführungsrichtlinie<br/>Development-Sandbox · Strict-Genehmigungen<br/>Unrestricted nur für Bediener (externe VM)"]
    Context["Kontext-Engine: nxa-context<br/>Schätzung, sichere Reduktion, Speicherprojektion"]
    Provider["Anbieter-Adapter<br/>Protokoll und Direkt-/Relay-Routing"]
    Tools["Tool-Ausführungsadapter"]
    Container["Container-Umgebungs-Crate<br/>Explizites Feature-Build<br/>in 0.7-Beta-Standardpaketen nicht enthalten"]
    Store["nxa-session<br/>TUI-Standard; Server optional"]
    Builtin["Eingebaute Rust-Coding-Tools"]
    Bridge["Befehls-Plugin-Adapter<br/>Manifest + sandboxisierte Laufzeit"]
    Plugins["Vom Benutzer installierte lokale Befehle<br/>Prüfungen, LSP, MCP-Brücke"]
    Client["SDKs / unabhängige Clients / Referenz-Peer<br/>Python · Rust · TypeScript · Test-Host"]
    Boundary["nxa-extensions-Grenze<br/>Bereichsgebundene Grants, Beobachtungen, Callbacks, Quittungen<br/>kein Bearer, Genehmigungskanal oder uneingeschränkte Pipe"]

    TUI <-->|Befehle / Ereignisse| Headless
    CLI -->|One-Shot| Bootstrap
    TUI -. "In-Process-Entwicklungs-Backend" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Sitzungsaufbau| Runtime
    Bootstrap -. "explizite Container-Komposition" .-> Container
    Bootstrap -->|"Öffnet ausgewählten Store"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime --> Modes
    Modes --> Tools
    Runtime <-->|Anbieter-Port| Provider
    Runtime <-->|"Tool-Port + Prüfungen bei Dispatch/Zustellung"| Tools
    Container -. "Datei- und Befehlsausführer" .-> Tools
    Runtime <-->|Store-Port| Store
    Tools -->|Direkte Aufrufe| Builtin
    Tools --> Bridge
    Bridge -->|"Begrenzte argv- oder stdin-Übergabe"| Plugins
    Client -. "privater stdio-Kindprozess + SDK" .-> Headless
    Client -. "bereichsgebundenes HTTP/SSE (Opt-in)" .-> Server
    Client -. "peer-v2-Unix-Transportprüfung" .-> Boundary
    Server -. "vom Host installierter Adapter<br/>standardmäßig deaktiviert" .-> Boundary
    Boundary -. "bereichsgebundene Host-Operationen<br/>bei Dispatch/Zustellung erneut geprüft" .-> Runtime
```

<details>
<summary>Container-Topologie</summary>

Lokale Ausführung ist der Standard. Standardpakete der 0.7-Beta enthalten das
Container-Feature nicht; explizite Quellcode-Builds können `container` weiterhin
aktivieren, und seine unterstützte Verteilung ist zur Wiederherstellung unter
Task 29 geplant. Das Diagramm zeigt diesen integrierten expliziten Build-Pfad.
Eine [experimentelle Begleitkomponente](../../extensions/apps/container/README.md#local-container-backend-companion)
erfordert einen passenden Host-Build und einen expliziten Backend-Pfad. Ist
dieses Backend nicht verfügbar, stoppt nxa, anstatt den Befehl lokal auszuführen.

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
    participant Peer as Optionaler Peer / Erweiterung
    participant Store as Sitzungsspeicher

    UI->>Runtime: Aufgabe übermitteln
    Runtime->>Runtime: Effektiven Berechtigungsmodus und Profil auflösen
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
                Runtime->>Runtime: Modus, Bereich, Befugnis und Dispatch validieren
                opt Externer Entscheidungs-Provider konfiguriert
                    Runtime-->>Peer: Bereichsgebundene Anfrage oder Beobachtung
                    Peer-->>Runtime: Typisierte Antwort, Ablehnung oder Verweigerung
                end
                opt Genehmigung erforderlich
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Genauen Aufruf genehmigen
                end
                opt Persistenter Aufruf mit Seiteneffekten
                    Runtime->>Store: Operationsabsicht aufzeichnen
                    Store-->>Runtime: Dauerhaftigkeit bestätigt
                end
                Runtime->>Runtime: Befugnis bei Zustellung erneut prüfen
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

- **Füge Tools zu nxa hinzu.** Importiere ein lokales Befehlsmanifest in
  **Einstellungen → Plugins** unter Web oder Desktop. [Optionale Plugins](../../plugins/README.md)
  ergänzen Git-Review, Projektprüfungen, Dokumentationsabruf, LSP-Navigation und
  eine Brücke für ausgewählte stdio-MCP-Tools. Jeder Aufruf bleibt unter dem
  effektiven Berechtigungsmodus und der Genehmigungsrichtlinie für den genauen
  Aufruf. [Plugin-Leitfaden](../design/04-tool-plugins.md)
- **Baue eine Anwendung rund um nxa.** Die [Python-, Rust- und TypeScript-SDKs](../../extensions/README.md)
  verwenden das gemeinsame [Protokoll](../../extensions/protocol/) für private
  Headless-Kindprozess-Sitzungen und optionale
  [bereichsgebundene HTTP/SSE-Steuerung](../contracts/07-extension-control.md).
  Ein vertrauenswürdiger Host wendet bereichsgebundene Grants, Beobachtungen,
  Callbacks und Quittungen an; er behält den Bearer des Bedieners, Anmeldedaten,
  Berechtigungen und den menschlichen Genehmigungskanal. Task 26 ergänzt den
  Peer-v2-Verhandlungsvertrag
  ([Vertrag](../contracts/08-peer-negotiation.md),
  [Schema](../../extensions/protocol/peer-v2.schema.json)) und eine experimentelle
  Unix-Transportprüfung (`nxa headless --peer-stdio` / `nxa server --peer-runtime`),
  die vom minimalen prozessexternen
  [Referenz-Host](../../extensions/reference-host/README.md) ausgeführt wird. Er ist
  ein Test-Host, nicht der Task-27-Produktions-Host. Der Kern sieht authentifizierte
  bereichsgebundene Peers, keine Erweiterungsregistrierung, und stellt niemals eine
  uneingeschränkte private Pipe bereit.
- **Probiere eine eigenständige App aus.** [Goal](../../extensions/apps/goal/README.md)
  bittet ein Modell, Tests auszuwählen, und prüft, ob die Auswahl deine Labels
  abdeckt. Die Tests werden nicht ausgeführt. Installiere das experimentelle
  [Goal-1.0.0-Paket](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)
  unabhängig von nxa oder rolle es zurück. Es erfordert Node.js 22.18.0 oder
  neuer unter macOS oder Linux.

Die Erweiterungskontrolle auf Anwendungsebene bleibt experimentell und optional.
Standardpakete der `0.7`-Beta enthalten Container nicht und liefern keinen
Produktions-Extension-Host; [Task 27](../tasks/27-external-extension-host-and-ecosystem.md)
liefert den Produktions-Host und die Pakete, und
[Task 29](../tasks/29-external-feature-parity.md) stellt die externalisierten
First-Party-Funktionen wieder her.

## Sicherheit und Vertrauen

Der Server bindet an Loopback. Konfigurierte Anbieter und echte Tools erfordern
eine Authentifizierung. Lokale Befehle folgen dem ausgewählten
Berechtigungsmodus: Development verwendet die obligatorische OS-Sandbox
(`sandbox-exec` unter macOS, `bwrap` unter Linux) und fragt vor Dateizugriffen
außerhalb des Bereichs; Strict ergänzt eine Bestätigung pro Aufruf für Mutationen
und Befehle; Unrestricted ist native Ausführung nur für den Bediener in
Umgebungen, in denen eine externe VM die Isolierung übernimmt. Fehlende
Sandbox-Unterstützung oder ein nicht verfügbarer Modus schlägt fail-closed fehl
und stuft einen eingeschränkten Modus niemals auf Unrestricted herab.
Tool-Netzwerkzugriff ist standardmäßig aktiviert und kann unabhängig vom
Anbieterzugriff deaktiviert werden. Ein Abbruch macht Änderungen nicht rückgängig.
Externe Peers und Erweiterungen sind authentifiziert, bereichsgebunden und
optional; sie erhalten niemals den Bearer des Bedieners, den Genehmigungskanal
oder eine uneingeschränkte private Pipe. Standardpakete der `0.7`-Beta enthalten
Container nicht; explizite Container-Builds bleiben experimentell.
[Sicherheit](../../SECURITY.md) · [Sicherheitsdesign](../design/06-security.md)

## Projektstatus

**v0.7.0-beta.0 veröffentlicht (Task-26-Beta/Vorabversion).** Task 26 ist
durch 26M abgeschlossen; die Linie `0.7` bleibt Beta/Vorabversion und keine
stabile Version `0.7.0` ist geplant. Die Linie friert das lokale
Berechtigungsmodell (Strict, Development und vom Bediener ausgewähltes
Unrestricted), die Kern-/Erweiterungsgrenze und den Peer-v2-Vertrag mit einem
Referenz-Host sowie die 0.7-Beta-Paketmatrix ein (macOS-Full-DMG plus
minimale/server+web+tui-Pakete mit Homebrew-Formeln unter `immane/tap`,
Linux-minimal/server+web+tui-`.tar.gz`, Windows-minimal-`.tar.gz` plus Full-Portable-ZIP
und unveränderte i686-WebVM; Container bis Task 29 aus den Standardpaketen
ausgelassen). GitHub Latest bleibt `v0.6.1-beta` (keine Vorabversion) für die
Standard-Installer; `v0.7.0-beta.0` ist ein ausdrücklicher Vorabversions-Download
und eine Homebrew-Installation. Die Erweiterungskontrolle auf Anwendungsebene
bleibt experimentell und optional; Produktions-Host und First-Party-Pakete
gehören zu Tasks 27+, wobei die Windows-Parität an Task 26W übergeben wurde.
Siehe [Task-26-Status](../tasks/26-final-core-boundary-and-freeze.md),
[26M-Release-Protokoll](../tasks/evidence/26m-release.md),
[Capability-Matrix](../tasks/evidence/26m-capability-matrix.md),
[Versionshinweise zur neuesten veröffentlichten Version](../releases/v0.7.0-beta.0.md)
und den [Leitfaden für Mitwirkende](../../CONTRIBUTING.md).

### Tests und Belege

[Testleitfaden](../testing.md) · [Leistungsmessungen](../measurements.md) ·
[SWE-bench-Laufhistorie](../research/agent-benchmarks.md) ·
[16K-Kontext-Experiment](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### Vision

Halte den Ausführungskern klein und gib Modellen die Belege, die sie brauchen,
ohne ein stetig wachsendes Transkript wiederzugeben. Kontextschätzung und
Kompaktierung sind implementiert; [Semantic IR und compiler-inspirierter Speicher](../research/task-context-compiler.md)
bleiben Forschung.

## Lizenz

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
