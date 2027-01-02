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
  <strong>Exécutez vos agents partout.</strong><br />
  Des petits ordinateurs jusqu'aux navigateurs.
</p>

<p align="center">
  <strong><a href="https://nxa.lam.wiki/#demo">Essayer le Playground</a></strong> ·
  <a href="https://github.com/immane/nxa/releases">Télécharger</a> ·
  <a href="#premiers-pas">Installer la CLI</a> ·
  <a href="../index.md">Documentation</a>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="disquette nxa étiquetée 1,44 Mo" width="216" /><br />
  <strong>Un agent de codage qui tient sur une disquette.</strong><br />
  Une seule image disque Mac de 1,37 MiB. Cinq façons de l'utiliser.<br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Licence : MIT" /></a>
  <a href="../tasks/26-final-core-boundary-and-freeze.md"><img src="https://img.shields.io/badge/Stage-0.7.0--beta.0-orange.svg" alt="Phase : Bêta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <strong>Français</strong> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

Demandez à nxa de tracer un bug, d'expliquer une base de code ou d'apporter une
modification et d'exécuter les vérifications. Dans le terminal, appuyez sur
**Tab** pour basculer entre **Plan** et **Build**. Dans le client Web, choisissez
**Read only** pour investiguer sans effectuer de modification ni exécuter de
commande. Le même runtime Rust propulse ces deux interfaces et les applications
de bureau.

**[La v0.7.0-beta.0 est la bêta/préversion publiée de la Task 26](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0).**
Elle ajoute la frontière figée entre cœur et extensions, les trois modes de
permission locaux (Strict, Development et Unrestricted sélectionné par
l'opérateur) ainsi que la matrice de paquets de la bêta 0.7 ; aucune version
stable `0.7.0` n'est prévue. GitHub Latest reste `v0.6.1-beta` (non-préversion),
donc l'installateur curl/PowerShell par défaut continue de récupérer
`v0.6.1-beta` ; téléchargez `v0.7.0-beta.0` depuis sa page de version ou
installez-le via Homebrew. Sous macOS et Linux, vous pouvez inspecter un
projet, modifier plusieurs fichiers, exécuter des vérifications et corriger les
échecs sans installer Docker, ni plugins, ni SDK. Une mise à niveau depuis la
v0.6.0-beta conserve votre configuration, vos sessions revision-6 enregistrées
et vos autorisations de plugins. Voir les
[notes de version v0.7.0-beta.0](../releases/v0.7.0-beta.0.md).

> **Windows Beta :** Windows x64 natif reste une bêta restreinte : les sessions
> TUI et Headless se limitent à la lecture et au listage ; le serveur
> bureau/Windows Beta ajoute une recherche bornée, la création de nouveaux
> fichiers et PowerShell via MXC avec une forme fixe ; il n'offre ni `host_patch`,
> ni écrasement, ni Skills, Helpers, plugins, tâches en arrière-plan, conteneur,
> runtime pair, ni modes Development/Unrestricted. Le lanceur de bureau exige
> aussi WebView2 et le composant MXC épinglé distribué séparément. La parité
> native Windows avec macOS/Linux est un chantier plateforme post-freeze et
> reste la voie vers l'ensemble des fonctionnalités pour les checkouts NTFS
> travaillés sur place. La Windows Beta fonctionne sur place sur NTFS avec
> l'ensemble d'outils restreint décrit ci-dessus. Pour disposer aujourd'hui de
> l'ensemble des fonctionnalités, utilisez les paquets macOS/Linux ; WSL2 peut
> exécuter le paquet Linux x86_64 pour des dépôts conservés sur le système de
> fichiers ext4 de WSL, mais les checkouts NTFS sous `/mnt/c` ne constituent pas
> une voie validée vers l'ensemble des fonctionnalités. Voir
> [détails du paquet Windows](../../packaging/windows/README.md).

## En action

<p align="center">
  <img src="../images/demo.gif" alt="démo du terminal nxa" width="45%" /> &nbsp; <img src="../images/tui.png" alt="espace de travail du terminal nxa" width="45%" />
  <br />
  <strong>Terminal</strong> — Un espace de travail piloté au clavier pour coder et relire les modifications.
</p>

<p align="center">
  <img src="../images/web.png" alt="client Web embarqué nxa" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="paramètres d'apparence nxa" width="45%" />
  <br />
  <strong>Web &amp; bureau</strong> — Un espace de travail visuel pour projets, conversations et paramètres.
</p>

## Essayer le Playground

**[Ouvrir le Playground →](https://nxa.lam.wiki/#demo)** · Aucune installation requise.

Une VM Linux démarre dans l'onglet de votre navigateur. Les vues **App**,
**Terminal**, **Fichiers**, **Shell** et **Aperçu** partagent un même espace de
travail. Dans App ou Terminal, choisissez **Free (Auto)** pour démarrer sans clé
API, puis collez cette invite :

> Créez un minuteur de concentration dans `site/index.html` avec un compte à
> rebours de 25 minutes, des boutons Démarrer, Pause et Réinitialiser, et un
> anneau de progression. Utilisez un seul fichier HTML.

Ouvrez **Aperçu** pour essayer le minuteur, inspectez le code dans **Fichiers**,
puis demandez à nxa d'ajouter une pause de cinq minutes. Pour un exemple côté
serveur, demandez-lui d'enregistrer les sessions terminées avec un
[point de terminaison QuickJS `.qjs`](../../website/README.md). Utilisez
**Enregistrer** dans la barre d'outils du Playground pour conserver un point de
contrôle dans ce navigateur.

Le code s'exécute dans la VM du navigateur. Les requêtes de modèle sont envoyées
au fournisseur sélectionné. [Free (Auto)](../../QUICKSTART.md#free-auto) envoie
le contexte de conversation, le code et les résultats d'outils à Kilo ou
Vireonix, qui peuvent les journaliser ou les utiliser pour entraîner leurs
modèles.

<details>
<summary>Architecture du Playground · Qu'est-ce qui s'exécute dans votre navigateur ?</summary>

```mermaid
flowchart TB
    subgraph Browser["Onglet du navigateur"]
        Views["App · Terminal · Fichiers · Shell · Aperçu"]
        Worker["Worker WebVM · v86"]
        Storage[("Points de contrôle locaux<br/>OPFS + IndexedDB")]
        Bridge["Pont vers le fournisseur"]

        subgraph Linux["Invité Linux"]
            Agent["nxa-webvm-agent"]
            NXA["nxa server · TUI + Headless"]
            Shell["Shell"]
            Site["Serveur d'aperçu · QuickJS"]
            Files[("Fichiers partagés · /workspace")]

            Agent <--> NXA
            Agent <--> Shell
            Agent <--> Site
            NXA <--> Files
            Shell <--> Files
            Site <--> Files
        end

        Views <-->|"Requêtes de l'interface et E/S du terminal"| Worker
        Worker <-->|"Enregistrement et restauration"| Storage
        Worker <-->|"Canaux de console virtuelle"| Agent
        Worker <-->|"Requêtes et réponses du modèle"| Bridge
    end

    Bridge <-->|"HTTPS · streaming"| Provider["Fournisseur de modèle sélectionné"]
```

[Explorer les canaux WebVM et les frontières du runtime](../../website/README.md#runtime-boundaries)

</details>

## Rapide et léger

| Mesure | Résultat |
| --- | --- |
| [Vérification bêta du DMG Full de la Task 26](../tasks/evidence/26m-release.md) | **1 436 998 octets** — l'App, le client Web, le serveur, la CLI et la TUI tiennent sur une disquette de 1,44 Mo, soit 37 562 octets sous la limite stricte. Seul le DMG Full est soumis à la limite de taille. |
| [Serveur local, mesure du candidat 0.6.0-beta](../measurements.md#task-25-combined-macos-builds) | **18,5 ms** de médiane entre le lancement et le premier contrôle de santé réussi sur sept démarrages · **7,53 MiB** de RSS médian au repos. Aucun fournisseur de modèle n'était configuré. |
| [Démarrage à chaud du terminal, builds de référence M0](../tasks/04-m0-gates.md) | **12,4 ms** sous Linux x86_64 · **32,3 ms** sous macOS arm64. Temps médian jusqu'à la première réponse à la saisie sur 30 lancements par hôte, hors latence du modèle. |
| TUI + Headless après 10 tours dans une VM Playground locale | **3,35 MiB** de proportional set size (PSS) · **7,63 MiB** de resident set size (RSS) cumulé. |

<details>
<summary>Ce que comprennent les chiffres de mémoire</summary>

Nous avons exécuté nxa v0.5.2-beta.0 dans une WebVM Linux de 128 MiB sous Chrome
avec le modèle `kilo-auto/free` de Kilo. Après neuf courtes invites de calcul et
une tâche de lecture de fichier, `/proc/<pid>/smaps_rollup` indiquait 1 794 KiB
de PSS pour la TUI et 1 634 KiB pour son processus enfant Headless. Soit
**230 KiB de plus** au total qu'immédiatement après la sélection du modèle.

Le PSS répartit les pages partagées entre les processus. La somme des RSS compte
plusieurs fois les pages partagées. Il s'agit de relevés en fin d'exécution pour
ces deux processus, et non de l'utilisation maximale ni du coût mémoire de
Chrome, de l'émulateur ou du serveur Web. Des historiques plus longs et des
outils plus volumineux peuvent consommer plus de mémoire.

[Plus de mesures et la méthodologie](../measurements.md)

</details>

## Téléphones et petits ordinateurs

**Téléphones et tablettes.** Sur les écrans étroits, le client Web range la
barre latérale dans un tiroir et vous permet de changer de projet depuis la zone
de rédaction des messages. Pour joindre nxa exécuté sur une autre machine, vous
aurez besoin d'un tunnel sécurisé vers cet hôte. Le
[serveur local](#exécuter-le-client-web-localement) n'écoute que sur la boucle
locale.

**Raspberry Pi.** Nous avons testé nxa sur la **Raspberry Pi Zero W v1.1** et la
**Raspberry Pi 3 B+**. Les versions actuelles n'incluent pas de binaire
Raspberry Pi.

Lors de notre [test Pi 3 B+](../measurements.md#raspberry-pi-3-compatibility-probe),
une compilation ARMv7 personnalisée de v0.3.0-alpha a réalisé une exécution de
11 tours avec 13 appels d'outils sur une carte disposant de 927 MiB de RAM. La
Pi exécutait l'agent et les outils tandis qu'un fournisseur distant exécutait le
modèle. Le serveur utilisait **3.58 MiB RSS au repos**.

Sur la Pi Zero W, deux sessions en direct ont construit et localisé
[Microcosm](https://github.com/immane/microcosm), une simulation de civilisation inspirée de WorldBox
avec un moteur C++17 sans dépendances et un client Canvas/Web. La
[session de programmation en direct originale de 201 tours](../measurements.md#raspberry-pi-zero-w-live-coding-session-2026-12-26)
a duré 6h15m (6h47m de temps de session total après une reprise manuelle suivant un délai d'attente du
fournisseur), avec la TUI à environ 10.6 MiB RSS et le service de jeu à 4.9 MiB.

<details>
<summary>Un second suivi i18n · Mesures, constats et vidéo de démonstration</summary>

Un second [suivi i18n](../measurements.md#i18n-follow-up-2026-12-26) a ajouté une interface en anglais par
défaut et commutable en chinois en 2h32m52s (289 tours, plus un suivi de redémarrage de 2m57s pour la
mettre en ligne), portant le projet à ~11.3k lignes de code C++ et Web et le coût total estimé du
fournisseur pour les deux sessions à ~$1.10 aux tarifs catalogue. Les mesures consignent aussi la
pression sur le swap due à la compilation sur l'appareil, les vérifications dans un navigateur
headless et les problèmes de harness révélés par ces exécutions : un délai d'attente de 600 s sans
nouvelle tentative automatique, un service en direct resté obsolète après l'exécution i18n et un test
de smoke à faux DOM resté bloqué pendant ~32 minutes.

https://github.com/user-attachments/assets/5bc2164f-d3b6-4c6c-95a8-061459f012ad

<p align="center">
  <sub><strong>Microcosm</strong> — construit et localisé par nxa sur une Raspberry Pi Zero W · <a href="https://github.com/immane/microcosm">code source</a> · <a href="https://github.com/immane/microcosm/blob/main/media/microcosm-intro-16x9.mp4">MP4 1080p (48.8 s)</a></sub>
</p>

</details>

## Ce que vous pouvez faire

- **Relire une modification.** Recherchez dans un projet, suivez un appel d'un
  fichier à l'autre et exécutez des vérifications via le mode de permission
  sélectionné : Development sandboxé (par défaut), Strict, ou Unrestricted
  sélectionné par l'opérateur pour les environnements où une VM externe assure
  l'isolation. Demandez à nxa d'expliquer le diff avant de modifier.
- **Choisir votre modèle.** Utilisez Free, connectez un fournisseur tel que
  DeepSeek, OpenAI, Anthropic ou OpenRouter, ou exécutez
  [Ollama en local](../../QUICKSTART.md#test-a-real-llm-local-ollama-end-to-end).
- **Continuer à travailler pendant une exécution.** Dans Web/bureau, mettez une
  invite de suivi en file d'attente, orientez le tour suivant ou posez une
  question distincte `/btw`. Sur les projets locaux pris en charge, les Helpers
  peuvent explorer en parallèle ou modifier des fichiers distincts.
- **Vérifier une commande en arrière-plan.** Dans une nouvelle session de
  développement locale sous macOS ou Linux, utilisez `/tasks` dans Web ou dans la
  TUI empaquetée pour lire la sortie récente ou arrêter une commande. La ligne
  v0.6.1-beta a corrigé un bug qui pouvait perdre des octets lorsque plusieurs
  commandes produisaient une sortie en même temps.
- **Reprendre là où vous en étiez.** Sur macOS, fermez une conversation dans
  l'App et poursuivez-la dans la TUI. Sous Windows, les sessions du bureau, de la
  TUI, de Headless et de la CLI partagent un stockage privé de checkouts
  revision-6. La restauration d'une session ne rejoue jamais les appels d'outils.
- **Connecter une application ou un client indépendant.** Les
  [SDK Python, Rust et TypeScript](../../extensions/README.md) utilisent des
  grants à portée limitée, des observations et des reçus sans recevoir le jeton
  bearer de l'opérateur ni le canal d'approbation ; le contrat peer-v2 et l'hôte
  de référence de la Task 26 restent expérimentaux jusqu'à l'hôte de production
  de la Task 27. Voir [Extensions](#extensions).
- **Automatiser une tâche.** Envoyez une
  [invite sans outils](../../QUICKSTART.md#run-one-prompt-from-the-command-line)
  avec `nxa run "Explain HTTP 429"`, ou pilotez une session Headless depuis
  [Python](../../extensions/sdk/python/README.md), [Rust](../../extensions/sdk/rust/README.md) ou
  [TypeScript](../../extensions/sdk/typescript/README.md).

## Premiers pas

**Vous effectuez une mise à niveau ?** Lisez les [notes de version v0.7.0-beta.0](../releases/v0.7.0-beta.0.md)
pour la bêta 0.7 et les [notes v0.6.1-beta](../releases/v0.6.1-beta.md) pour le
canal GitHub Latest. Les sessions revision-6 existantes, la configuration et
les autorisations de plugins restent compatibles depuis la v0.6.0-beta ; les
stockages de sessions anciens, mixtes ou marqués `.migration.json` sont refusés
sans modification :
[sauvegardez l'ancien stockage et repartez de zéro](../contracts/04-session-store.md#clean-cut-reset-downgrade-and-deletion).
Le stockage actuel n'importe ni ne convertit les anciens instantanés, et le refus
laisse les anciens fichiers intacts. La ligne bêta 0.7 reste une préversion ;
ses relevés d'extraction, de compatibilité et de migration se trouvent dans le
[relevé de version 26M](../tasks/evidence/26m-release.md) et la
[matrice de capacités](../tasks/evidence/26m-capability-matrix.md).

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

Les installateurs récupèrent les derniers artefacts terminaux hors préversion
de GitHub Latest (actuellement `v0.6.1-beta`) et vérifient leurs sommes de
contrôle SHA-256. Comme `v0.7.0-beta.0` est marqué comme préversion, téléchargez
explicitement ses artefacts terminaux depuis la page de version ou installez-le
via Homebrew. Sous macOS et Linux, l'installateur place `nxa` dans
`~/.local/bin`. Avant de démarrer la TUI, enregistrez votre dossier de projet
dans le catalogue de projets du serveur ou
[associez l'espace de travail par défaut dans `tui.json`](../../QUICKSTART.md#tui-shared-and-local-saved-sessions).
La TUI a besoin de cette association pour ouvrir l'historique partagé.

Exécutez `nxa` dans votre projet, choisissez **Free (Auto)** ou connectez un
fournisseur, puis essayez : *« Tracez le démarrage de ce projet et montrez-moi
où ajouter un test. »* Utilisez `:connect` ou `/connect` pour ajouter un
fournisseur et `:model` pour changer de modèle. `nxa sessions list` affiche les
sessions enregistrées (sous Windows, utilisez
`.\nxa-cli.exe sessions list --project <checkout> --json`). Sous Windows, la TUI
et le bureau utilisent le stockage privé de checkouts revision-6 ; les
dispositions d'instantanés anciennes, mixtes ou non prises en charge sont
refusées sans modification et peuvent être sauvegardées puis réinitialisées.

[Détails de l'installateur et solution de repli bêta](../../QUICKSTART.md#install-the-terminal) ·
[Compiler depuis les sources](../../QUICKSTART.md#start-from-source)

### Paquets et téléchargements manuels

La matrice de paquets de la bêta `0.7` sépare l'application de bureau complète,
le paquet terminal/navigateur server+web+tui et le paquet minimal
CLI/headless/API Server. Seul le DMG Full macOS est soumis à la stricte limite
de disquette de `< 1 474 560` octets ; les paquets minimaux et server+web+tui
sont mesurés sans elle. Les artefacts `0.7.0-beta.0` sont publiés sur la
[page de version](https://github.com/immane/nxa/releases/tag/v0.7.0-beta.0) et
les formules Homebrew dans `immane/tap` ; GitHub Latest reste `v0.6.1-beta`
car la version 0.7 est une préversion.

| Plateforme | Paquet | Contenu | Démarrage |
| --- | --- | --- | --- |
| macOS, Apple Silicon | **Full** `.dmg` | App, Web embarqué, Server, TUI, CLI et Headless | Glissez `nxa.app` dans Applications. Pour le terminal, exécutez `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| macOS, Apple Silicon | **server+web+tui** `.tar.gz` / Homebrew `nxa` | CLI, Headless, Server, Web embarqué et TUI ; sans application de bureau | Extrayez et exécutez `python3 install.py "$HOME/.local/bin"`. Depuis le [tap](https://github.com/immane/homebrew-tap) : `brew install immane/tap/nxa`. |
| macOS, Apple Silicon | **minimal** `.tar.gz` / Homebrew `nxa-runtime` | CLI, `headless --stdio` et API Server ; TUI/Web/App désactivés | Extrayez et exécutez `python3 install.py "$HOME/.local/bin"`. Depuis le [tap](https://github.com/immane/homebrew-tap) : `brew install immane/tap/nxa-runtime`. |
| Linux, x86_64 | **minimal** / **server+web+tui** `.tar.gz` | Même séparation minimal et server+web+tui sans l'application de bureau | Extrayez et exécutez `python3 install.py "$HOME/.local/bin"` ; lancez `nxa` pour le terminal ou le Server. |
| Windows 11, x64 | **minimal** `.tar.gz` | CLI, Headless et API Server (`nxa-cli.exe`) | Extrayez et exécutez `.\nxa-cli.exe` pour CLI/Headless/Server ; TUI/Web/App sont désactivés. |
| Windows 11, x64 | **Full** `.zip` | Application de bureau (`nxa.exe`) et console/backend (`nxa-cli.exe`) avec WebView2/MXC | Décompressez le ZIP et exécutez `.\nxa-cli.exe tui`, ou ouvrez `nxa.exe` pour la bêta de bureau. |
| i686 WebVM | `nxa-i686-linux-musl` | Binaire invité navigateur ; inchangé par la Task 26 | Utilisé par le [Playground](#essayer-le-playground) ; aucune installation native. |

Les formules Homebrew `nxa` et `nxa-runtime` installent toutes deux l'exécutable
`nxa` et déclarent un conflit ; n'en installez donc qu'une seule. Le lanceur de
bureau bêta Windows exige WebView2 et le
[composant MXC](../../packaging/windows/README.md) épinglé publié séparément
(`mxc-component-v1.1.0`) ; le terminal fonctionne sans MXC. Les paquets bêta
macOS sont signés ad hoc : les téléchargements Homebrew et `curl` ne sont pas
mis en quarantaine et s'exécutent sans invite de Gatekeeper, tandis qu'un DMG
ou un `.tar.gz` téléchargé via un navigateur est mis en quarantaine et peut
nécessiter une action explicite « Ouvrir quand même » ; la signature Developer
ID et la notarisation restent des travaux futurs pour les versions stables.

### Exécuter le client Web localement

Exécutez `nxa server` (`.\nxa-cli.exe server` dans le ZIP Windows) et ouvrez
[http://127.0.0.1:8471/](http://127.0.0.1:8471/) pour explorer l'interface.
Le serveur inclut le client Web. Par défaut, les outils de l'espace de travail
et le catalogue de projets sont désactivés (`--tools none`) ; le `--tools fake`
supprimé est rejeté avec l'indication d'utiliser `--tools none`. Sous macOS et
Linux, avec `--tools real`, les outils locaux utilisent Development par défaut
et acceptent `--permission-mode strict|development|unrestricted` ; seul
l'opérateur peut sélectionner Unrestricted, et une sandbox absente ne se replie
jamais de Strict ou Development vers l'exécution native. Sous Linux et macOS, un
`nxa server` autonome démarré avec `--tools real` et son jeton
d'authentification requis crée ou réutilise `~/nxa-workspace` comme espace de
travail par défaut lorsqu'aucune racine d'outils n'est sélectionnée, au lieu du
répertoire courant. Un `--tools-root` explicite remplace
`defaults.launch.tools_root`, et une racine explicite indisponible fait échouer
le démarrage sans repli ; les appelants qui ont besoin du répertoire courant
doivent passer `--tools-root "$PWD"`. TUI/Headless, WebVM, l'autorisation
explicite des conteneurs et la bêta Windows autonome conservent leurs
contraintes existantes ; l'application de bureau réutilise son répertoire de
démarrage sélectionné. Ce comportement d'espace de travail par défaut fait
partie de la bêta publiée `0.7.0-beta.0`.

Pour discuter, y compris avec **Free (Auto)**, définissez `NXA_SERVER_TOKEN`
sur un jeton hexadécimal aléatoire de 64 caractères. Démarrez
`nxa server --auth-token-env NXA_SERVER_TOKEN` et saisissez le même jeton dans
**Paramètres**. Cela authentifie votre navigateur auprès du serveur local, pas
auprès du fournisseur de modèle. Avec un modèle configuré, le client ouvre
directement l'espace de travail réel ; sans modèle configuré, il ouvre la
configuration du fournisseur tandis que Free (Auto) soumis au consentement reste
disponible, et il ne démarre jamais de conversation simulée. Voir
[Configuration Web](../design/14-web-client.md) pour les outils de projet et les
autorisations.

## Architecture

Le terminal empaqueté dialogue avec un processus enfant Headless privé via stdio.
Le navigateur et les applications de bureau utilisent le serveur HTTP/SSE en
boucle locale. Les deux chemins passent par `nxa-bootstrap` pour assembler le
même runtime, qui possède l'exécution, l'admission, les permissions,
l'approbation humaine, les identifiants, l'isolation de l'espace de travail,
les budgets, l'annulation et la cohérence durable. Il voit un pair authentifié
et des requêtes à portée limitée, non un registre d'extensions ; les pairs
externes ne reçoivent jamais le jeton bearer de l'opérateur, le canal
d'approbation humaine ni un pipe privé non restreint.
[Comment les transports partagent un même moteur](../tasks/17-shared-engine-bootstrap.md) ·
[Frontière d'extension de la Task 26](../tasks/26-final-core-boundary-and-freeze.md)

```mermaid
flowchart TB
    TUI["TUI<br/>Présentation en terminal"]
    Web["Web / application de bureau<br/>Navigateur ou webview système"]
    CLI["CLI / exécution ponctuelle"]

    subgraph Transports["Adaptateurs de transport"]
        Headless["Adaptateur stdio Headless<br/>Pipes privés + trames nxa-wire"]
        Server["Adaptateur HTTP/SSE du serveur<br/>Boucle locale, authentification, ressources Web statiques"]
    end

    Bootstrap["nxa-bootstrap<br/>Configuration, identifiants, outils, politique, stockage"]
    Core["Cœur du domaine<br/>Types, transitions, contrats"]
    Runtime["Runtime d'agent<br/>Admission, exécutions, budgets, annulation"]
    Modes["Politique d'exécution<br/>Sandbox Development · Approbations Strict<br/>Unrestricted réservé à l'opérateur (VM externe)"]
    Context["Moteur de contexte : nxa-context<br/>Estimation, réduction sûre, projection mémoire"]
    Provider["Adaptateurs de fournisseurs<br/>Protocole et routage direct/relais"]
    Tools["Adaptateurs d'exécution d'outils"]
    Container["Crate d'environnement conteneur<br/>Build en fonctionnalité explicite<br/>omis des paquets par défaut de la bêta 0.7"]
    Store["nxa-session<br/>TUI par défaut ; serveur en option"]
    Builtin["Outils de codage Rust intégrés"]
    Bridge["Adaptateur de plugin de commande<br/>Manifeste + runtime sandboxé"]
    Plugins["Commandes locales installées par l'utilisateur<br/>vérifications, LSP, pont MCP"]
    Client["SDK / clients indépendants / pair de référence<br/>Python · Rust · TypeScript · hôte de test"]
    Boundary["Frontière nxa-extensions<br/>Grants à portée limitée, observations, callbacks, reçus<br/>sans bearer, canal d'approbation ni pipe non restreint"]

    TUI <-->|Commandes / événements| Headless
    CLI -->|exécution ponctuelle| Bootstrap
    TUI -. "backend de développement en processus" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Assemblage de session| Runtime
    Bootstrap -. "composition explicite de conteneurs" .-> Container
    Bootstrap -->|"Ouvre le stockage sélectionné"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime --> Modes
    Modes --> Tools
    Runtime <-->|Port fournisseur| Provider
    Runtime <-->|"Port d'outils + contrôles de dispatch/livraison"| Tools
    Container -. "Exécuteurs de fichiers et de commandes" .-> Tools
    Runtime <-->|Port de stockage| Store
    Tools -->|Appels directs| Builtin
    Tools --> Bridge
    Bridge -->|"argv ou stdin bornés"| Plugins
    Client -. "processus enfant stdio privé + SDK" .-> Headless
    Client -. "HTTP/SSE à portée limitée (opt-in)" .-> Server
    Client -. "contrôle du transport Unix peer-v2" .-> Boundary
    Server -. "adaptateur installé par l'hôte<br/>désactivé par défaut" .-> Boundary
    Boundary -. "opérations hôtes à portée limitée<br/>revérifiées au dispatch/livraison" .-> Runtime
```

<details>
<summary>Topologie des conteneurs</summary>

L'exécution locale est le mode par défaut. Les paquets par défaut de la bêta
`0.7` omettent la fonctionnalité Container ; les builds sources explicites
peuvent toujours activer `container`, et sa distribution prise en charge est
prévue pour être rétablie dans le cadre de la Task 29. Le diagramme montre ce
chemin intégré à build explicite. Un
[outil d'accompagnement expérimental](../../extensions/apps/container/README.md#local-container-backend-companion)
exige un build hôte correspondant et un chemin explicite vers le backend. Si ce
backend est indisponible, nxa s'arrête plutôt que d'exécuter la commande
localement.

```mermaid
flowchart LR
    Runtime["Bootstrap / runtime<br/>outils de conteneur locaux ou optionnels"]
    ContainerTools["Adaptateurs conteneur activés par fonctionnalité<br/>outils de fichiers + host_exec"]
    Session["Allocation jetable ou gérée<br/>baux d'exécution, Plan / Build, quarantaine"]
    Transport["Transport Docker CLI borné"]
    Owner["Enregistrement d'état réservé au propriétaire<br/>fail-closed en cas de résidus"]
    Daemon["Docker Engine local<br/>ou VM Docker Desktop"]
    Gateway["Conteneur passerelle<br/>nftables + DNS"]
    Workload["Conteneur de charge de travail Build ou Plan<br/>keeper + worker"]
    Workspace["Projets hôtes sélectionnés<br/>primaire + montages supplémentaires explicites"]

    Runtime -->|"sélection explicite de conteneur"| ContainerTools
    ContainerTools <--> Session
    Session --> Transport
    Session --> Owner
    Transport <--> Daemon
    Daemon --> Gateway
    Daemon --> Workload
    Workload -. "partage l'espace de noms réseau" .-> Gateway
    Workspace -->|"montage en lecture seule ou lecture/écriture"| Workload
```

</details>

<details>
<summary>Séquence d'exécution de l'agent</summary>

La séquence montre la persistance activée ; le point de contrôle final
n'implique pas une exécution reprenable après crash.

```mermaid
sequenceDiagram
    autonumber
    participant UI as Interface
    participant Runtime
    participant Provider
    participant Tool
    participant Peer as Pair facultatif / extension
    participant Store as Stockage de session

    UI->>Runtime: Soumettre la tâche
    Runtime->>Runtime: Résoudre le mode de permission effectif et le profil
    Runtime-->>UI: RunStarted

    loop Cycle modèle/outil dans les limites
        Runtime->>Provider: Demander un tour borné
        loop Fragments de flux
            Provider-->>Runtime: Deltas normalisés
            Runtime-->>UI: Texte / aperçus par lots
        end
        Provider-->>Runtime: Tour complet

        opt Un tour complet demande des outils
            loop Chaque appel dans l'ordre déclaré
                Runtime->>Runtime: Valider le mode, la portée, l'autorité et le dispatch
                opt Fournisseur de décision externe configuré
                    Runtime-->>Peer: Requête ou observation à portée limitée
                    Peer-->>Runtime: Réponse typée, refus ou rejet
                end
                opt Approbation requise
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Approuver l'appel exact
                end
                opt Appel persistant avec effets de bord
                    Runtime->>Store: Enregistrer l'intention d'opération
                    Store-->>Runtime: Durabilité confirmée
                end
                Runtime->>Runtime: Revérifier l'autorité à la livraison
                Runtime->>Tool: Exécuter l'appel ciblé
                Tool-->>Runtime: Résultat et état des effets
                Runtime->>Store: Enregistrer le tour et le résultat
                Runtime-->>UI: ToolFinished
            end
        end
    end

    Runtime->>Store: Enregistrer le point de contrôle final
    Store-->>Runtime: État de la persistance
    Runtime-->>UI: RunFinished
```

</details>

### Extensions

- **Ajouter des outils à nxa.** Importez un manifeste de commande locale dans
  **Paramètres → Plugins** sur Web ou bureau. Les
  [plugins optionnels](../../plugins/README.md) ajoutent la revue Git, les
  vérifications de projet, la récupération de documentation, la navigation LSP
  et un pont vers certains outils MCP stdio. Chaque appel reste soumis au mode
  de permission effectif et à la politique d'approbation par appel exact.
  [Guide des plugins](../design/04-tool-plugins.md)
- **Construire une application autour de nxa.** Les
  [SDK Python, Rust et TypeScript](../../extensions/README.md) utilisent le
  [protocole](../../extensions/protocol/) partagé pour les sessions enfants
  Headless privées et le
  [contrôle HTTP/SSE à portée limitée](../contracts/07-extension-control.md)
  optionnel. Un hôte de confiance applique des grants à portée limitée, des
  observations, des callbacks et des reçus ; il conserve le jeton bearer de
  l'opérateur, les identifiants, les permissions et le canal d'approbation
  humaine. La Task 26 ajoute le contrat de négociation peer-v2
  ([contrat](../contracts/08-peer-negotiation.md),
  [schéma](../../extensions/protocol/peer-v2.schema.json)) et un contrôle
  expérimental du transport Unix (`nxa headless --peer-stdio` /
  `nxa server --peer-runtime`) exercé par
  [l'hôte de référence](../../extensions/reference-host/README.md) minimal hors
  processus.
  C'est un hôte de test, pas l'hôte de production de la Task 27. Le cœur voit
  des pairs authentifiés à portée limitée, non un registre d'extensions, et
  n'expose jamais de pipe privé non restreint.
- **Essayer une application autonome.** [Goal](../../extensions/apps/goal/README.md)
  demande à un modèle de sélectionner des tests et vérifie que la sélection
  couvre vos étiquettes. Il n'exécute pas les tests. Installez le
  [paquet Goal 1.0.0 expérimental](../../extensions/apps/goal/README.md#independent-local-distribution-experimental)
  indépendamment de nxa ou revenez à une version antérieure. Il nécessite
  Node.js 22.18.0 ou version ultérieure sous macOS ou Linux.

Le contrôle d'extensions au niveau application reste expérimental et optionnel.
Les paquets par défaut de la bêta `0.7` omettent Container et ne livrent aucun
Extension Host de production ; la
[Task 27](../tasks/27-external-extension-host-and-ecosystem.md) fournit l'hôte
de production et les paquets, et la
[Task 29](../tasks/29-external-feature-parity.md) rétablit les fonctionnalités
first-party externalisées.

## Sécurité et confiance

Le serveur écoute sur la boucle locale. Les fournisseurs configurés et les vrais
outils exigent une authentification. Les commandes locales suivent le mode de
permission sélectionné : Development utilise la sandbox obligatoire du système
d'exploitation (`sandbox-exec` sous macOS, `bwrap` sous Linux) et demande
l'autorisation avant tout accès à des fichiers hors de sa portée ; Strict ajoute
une confirmation par appel pour les mutations et les commandes ; Unrestricted
est une exécution native réservée à l'opérateur pour les environnements où une
VM externe fournit l'isolation. L'absence de prise en charge de la sandbox ou un
mode indisponible échoue en mode fail-closed et ne dégrade jamais un mode
restreint vers Unrestricted. Le réseau des outils est activé par défaut et peut
être désactivé indépendamment de l'accès aux fournisseurs. L'annulation ne défait
pas les modifications. Les pairs et extensions externes sont authentifiés, à
portée limitée et optionnels ; ils ne reçoivent jamais le jeton bearer de
l'opérateur, le canal d'approbation ni un pipe privé non restreint. Les paquets
par défaut de la bêta `0.7` omettent Container ; les builds Container explicites
restent expérimentaux.
[Sécurité](../../SECURITY.md) · [Conception de la sécurité](../design/06-security.md)

## État du projet

**v0.7.0-beta.0 publiée (bêta/préversion de la Task 26).** La Task 26 est
complète jusqu'à 26M ; la ligne `0.7` reste bêta/préversion et aucune version
stable `0.7.0` n'est prévue. La ligne fige le modèle de permissions local
(Strict, Development et Unrestricted sélectionné par l'opérateur), la frontière
cœur/extensions et le contrat peer-v2 avec un hôte de référence, ainsi que la
matrice de paquets de la bêta 0.7 (DMG Full macOS plus paquets
minimal/server+web+tui avec formules Homebrew sur `immane/tap`, `.tar.gz`
minimal/server+web+tui Linux, `.tar.gz` minimal Windows plus ZIP portable Full,
et WebVM i686 inchangée ; Container omis des paquets par défaut jusqu'à la
Task 29). GitHub Latest reste `v0.6.1-beta` (non-préversion) pour les
installateurs par défaut ; `v0.7.0-beta.0` est un téléchargement explicite de
préversion et une installation Homebrew. Le contrôle d'extensions au niveau
application reste expérimental et optionnel ; l'hôte de production et les
paquets first-party relèvent des Tasks 27+, la parité Windows étant confiée à
la Task 26W. Voir [statut de la Task 26](../tasks/26-final-core-boundary-and-freeze.md),
[relevé de version 26M](../tasks/evidence/26m-release.md),
[matrice de capacités](../tasks/evidence/26m-capability-matrix.md),
[notes de version de la dernière version publiée](../releases/v0.7.0-beta.0.md) et
le [guide de contribution](../../CONTRIBUTING.md).

### Tests et preuves

[Guide de test](../testing.md) · [Mesures de performance](../measurements.md) ·
[Historique des exécutions SWE-bench](../research/agent-benchmarks.md) ·
[Expérience de contexte 16K](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments)

### Vision

Gardez le cœur d'exécution petit et donnez aux modèles les preuves dont ils ont
besoin sans rejouer une transcription sans cesse croissante. L'estimation et la
compaction du contexte sont implémentées ; [Semantic IR et mémoire d'inspiration compilateur](../research/task-context-compiler.md)
restent des sujets de recherche.

## Licence

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
