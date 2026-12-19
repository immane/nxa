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
  <em>Petit par conception.</em>
</p>

<p align="center">
  <img src="../icons/nxa-floppy.svg" alt="disquette nxa étiquetée 1,44 Mo" width="216" /><br />
  <strong>Un seul téléchargement Mac. Cinq façons de l'utiliser.</strong><br />
  <sub>App · Web · Server · CLI · TUI</sub>
</p>

<p align="center">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Licence : MIT" /></a>
  <a href="../tasks/08-architecture-migration.md"><img src="https://img.shields.io/badge/Stage-0.5.1--beta.2-orange.svg" alt="Phase : Bêta" /></a>
  <a href="https://github.com/immane/nxa/actions/workflows/ci.yml"><img src="https://github.com/immane/nxa/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

<p align="center">
  <a href="../../README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.de.md">Deutsch</a> · <strong>Français</strong> · <a href="README.es.md">Español</a> · <a href="README.ru.md">Русский</a> · <a href="README.pt-BR.md">Português (Brasil)</a>
</p>

# nxa

Un seul runtime Rust propulse un terminal natif, un client Web embarqué et des
lanceurs de bureau natifs pour macOS et Windows. Diffusez les réponses des
modèles, travaillez dans des projets locaux et reprenez les conversations
enregistrées sans build frontend séparé.

[Télécharger](https://github.com/immane/nxa/releases) · [Démarrage rapide](../../QUICKSTART.md) · [Documentation](../index.md) · [Tests](../testing.md)

**Terminal · macOS Apple Silicon / Linux x86_64**

```sh
curl -fsSL https://raw.githubusercontent.com/immane/nxa/main/scripts/get.sh | sh
```

**Windows x64 · PowerShell**

```powershell
irm https://raw.githubusercontent.com/immane/nxa/main/scripts/get.ps1 | iex
```

[Free (Auto)](../../QUICKSTART.md#free-auto) permet d’utiliser des modèles en ligne sans clé.
Le contexte est envoyé à Vireonix ou à OVHcloud. Vireonix peut l’utiliser pour entraîner ses modèles.

Exécutez `nxa` dans votre projet. Pour utiliser votre propre fournisseur, sélectionnez-le, collez votre clé API
et appuyez sur Entrée. Ollama local n'a pas besoin de clé. Utilisez `/connect`
pour ajouter un autre fournisseur et `:model` pour changer de modèle.
[Détails de l'installateur et solution de repli bêta](../../QUICKSTART.md#install-the-terminal).

> Des outils en ligne de commande autonomes optionnels pour la revue Git, les
> vérifications de projet, la récupération de documentation, la navigation de
> code multilingue et un pont MCP se trouvent dans
> [`plugins/`](../../plugins/README.md). Le support expérimental d'extensions
> au niveau application, l'hôte de référence Goal et les SDK TypeScript/Python
> se trouvent dans [`extensions/`](../../extensions/README.md).

## En action

<p align="center">
  <img src="../images/demo.gif" alt="démo du terminal nxa" width="45%" /> &nbsp; <img src="../images/tui.png" alt="démo du terminal nxa" width="45%" />
  <br />
  <strong>Terminal</strong> — Un espace de travail piloté au clavier pour coder et relire les modifications.
</p>

<p align="center">
  <img src="../images/web.png" alt="client web embarqué nxa" width="45%" /> &nbsp; <img src="../images/appearance.png" alt="client web embarqué nxa" width="45%" />
  <br />
  <strong>Web &amp; bureau</strong> — Un espace de travail visuel pour projets, conversations et paramètres.
</p>

## Rapide et léger

| Ce que nous avons mesuré | Résultat |
| --- | --- |
| Temps de lancement de la TUI à chaud jusqu'à la réponse de saisie du compositeur, médiane | **32,3 ms** sur macOS arm64 · **12,4 ms** sur Linux x86_64 |
| Build macOS arm64 intégré local | **1 426 561 octets** (~1,36 MiB) DMG, incluant APP / WEB / SERVER / CLI / TUI |

Les chiffres de démarrage proviennent de 30 exécutions par hôte de référence et
excluent la latence du modèle. L'analyse de sécurité de première exécution sous
macOS est rapportée séparément. La taille du DMG est une mesure locale, pas une
garantie pour chaque build de version.
[Preuves de démarrage](../tasks/04-m0-gates.md) · [Tailles des paquets et mesures de compatibilité](../measurements.md)

## Ce que vous pouvez faire

- **Connecter un modèle.** Diffusez avec Chat Completions, OpenAI Responses ou
  Anthropic Messages. Les préréglages Web incluent OpenCode Go, DeepSeek,
  OpenAI, Ollama, Anthropic et OpenRouter.
- **Travailler dans un projet.** Lisez, recherchez et modifiez des fichiers ;
  exécutez des commandes locales isolées dans une sandbox. Passez en mode Plan
  en lecture seule pour l'investigation.
- **Conserver une conversation.** Restaurez l'historique enregistré dans la TUI
  ou dans Web/bureau avec la persistance serveur activée. La restauration de
  l'historique ne reprend jamais l'exécution et ne rejoue pas les appels
  d'outils.
- **Continuer à travailler pendant que l'agent s'exécute.** Dans Web/bureau,
  mettez des invites en file d'attente, orientez à la prochaine limite sûre de
  requête au modèle, ou posez une question autonome `/btw`. Les sessions Build
  locales Web/bureau éligibles peuvent déléguer l'exploration en lecture seule
  et, par défaut, des Edit Helpers qui corrigent des fichiers disjoints avec une
  propriété imposée par l'hôte ; la TUI collecte explicitement les résultats des
  assistants en lecture seule.
- **Étendre avec des outils locaux.** Web et bureau peuvent importer des
  manifestes JSON de commandes locales sous Paramètres → Plugins. Les outils
  activés s'exécutent dans la sandbox de projet existante ; les appels
  nécessitent une approbation par défaut, et les outils basés sur une session
  peuvent être approuvés pour une tâche ou pour la session active.
- **Ajouter la navigation de code et des outils MCP.** Des outils Node.js
  optionnels ajoutent la revue Git, les vérifications de projet, la récupération
  de documentation, la navigation LSP multilingue et un pont pour certains
  outils MCP stdio, en mode ponctuel ou par session. Ils ne sont ni inclus ni
  chargés automatiquement.
- **Intégrer nxa dans une application de confiance.** Un plan de contrôle
  d'extensions installé par l'hôte et optionnel (`nxa-extensions` plus
  l'adaptateur HTTP/SSE optionnel du serveur) fournit des grants opaques liés au
  projet/modèle, des reçus bornés, des instantanés, queue/steer/cancel, une
  restauration explicite et l'observation d'événements projetés. Il est désactivé
  par défaut, n'est pas un outil exposé au modèle et n'expose aucune surface
  d'approbation.
- **Utiliser des conteneurs au besoin.** L'exécution en conteneur est optionnelle
  et expérimentale. L'exécution locale est le comportement par défaut.

## Premiers pas

Pour une installation manuelle, choisissez un paquet dans les [GitHub Releases](https://github.com/immane/nxa/releases).
Les trois incluent le terminal, le serveur avec Web embarqué et Headless.

| Plateforme | Téléchargement | Démarrage |
| --- | --- | --- |
| macOS, Apple Silicon | `.dmg` | Glissez `nxa.app` dans Applications. Pour le terminal, exécutez `/Applications/nxa.app/Contents/Resources/nxa tui`. |
| Linux, x86_64 | `.tar.gz` | Décompressez-le, exécutez `python3 install.py "$HOME/.local/bin"`, puis lancez `nxa tui`. Pas de lanceur de bureau. |
| Windows 11, x64 | `.zip` | Décompressez tout le ZIP. Exécutez `.\nxa-cli.exe tui` dans PowerShell, ou ouvrez `nxa.exe` pour la bêta de bureau avec [WebView2 et MXC](../../packaging/windows/README.md). |

**Bêta Windows :** utilisez le terminal lors d'une nouvelle installation. Le
téléchargement MXC épinglé du bureau n'est pas encore publié, l'ouverture du
bureau exige donc une installation vérifiée existante de ce composant.

Les archives sources et les hachages SHA-256 des paquets sont listés sur la page
des versions. Consultez le [Démarrage rapide](../../QUICKSTART.md) pour les
builds depuis les sources et la configuration. Sous Unix, `nxa config` ouvre
l'assistant de fournisseur et de modèle. Pour utiliser le client navigateur,
exécutez `nxa server` (Windows : `.\nxa-cli.exe server`) et ouvrez
`http://127.0.0.1:8471/`. Les vrais outils de projet nécessitent une
configuration explicite ; voir [Configuration Web](../design/14-web-client.md).

## Architecture

Un seul moteur sert deux transports. `nxa-bootstrap` résout la configuration,
les identifiants, les outils, la politique et le stockage de session
sélectionné, puis assemble une session et renvoie son handle `nxa-runtime`.
L'adaptateur serveur HTTP/SSE en boucle locale sert le navigateur et
l'application de bureau. Les builds TUI empaquetés pilotent un processus enfant
Headless privé via le protocole stdio dans `nxa-wire` ; les builds Cargo
ordinaires conservent le backend en processus pour le développement.

Le cœur définit les types et les contrats. Le runtime possède l'exécution et la
politique ; transports, fournisseurs, outils et stockage se connectent via des
interfaces étroites. Le crate optionnel `nxa-extensions` possède le domaine
d'extension indépendant du transport : grants étendus émis par l'hôte et reçus,
projection d'événements bornée, réconciliation et utilitaires de protocole clos.
Son adaptateur HTTP/SSE est isolé dans le serveur et activé uniquement via une
API hôte explicite ; `nxa-headless` conserve son profil stdio v1 distinct et
n'installe jamais ce plan de contrôle. Les versions multicall actuelles exposent
un [`nxa run`](../../QUICKSTART.md#run-one-prompt-from-the-command-line) en
direct sans outils ; les anciens paquets non. L'ancienne entrée
`nxa headless TASK` reste un exécuteur de tests scripté. La
[tâche du moteur partagé](../tasks/17-shared-engine-bootstrap.md) consigne la
séparation des transports et les étapes d'empaquetage.

```mermaid
flowchart TB
    TUI["TUI<br/>Présentation en terminal"]
    Web["Web / application de bureau<br/>Navigateur ou webview système"]

    subgraph Transports["Adaptateurs de transport"]
        Headless["Adaptateur stdio Headless<br/>Pipes privés + trames nxa-wire"]
        Server["Adaptateur HTTP/SSE du serveur<br/>Boucle locale, authentification, ressources Web statiques"]
    end

    Bootstrap["nxa-bootstrap<br/>Configuration, identifiants, outils, politique, stockage"]
    Core["Cœur du domaine<br/>Types, transitions, contrats"]
    Runtime["Runtime d'agent<br/>Politique, cycle de vie, annulation"]
    Context["Moteur de contexte : nxa-context<br/>Estimation, réduction sûre, projection mémoire"]
    Provider["Adaptateurs de fournisseurs<br/>Protocole et routage direct/relais"]
    Tools["Adaptateurs d'exécution d'outils"]
    Container["Crate d'environnement conteneur<br/>Passerelle, worker, allocation, cycle de vie"]
    Store["nxa-session<br/>TUI par défaut ; serveur en option"]
    Builtin["Outils de codage Rust intégrés"]
    Bridge["Adaptateur de plugin de commande<br/>Manifeste + runtime sandboxé"]
    Plugins["Commandes locales installées par l'utilisateur<br/>vérifications, LSP, pont MCP"]
    App["Hôte d'application / SDK optionnel<br/>TypeScript ou Python, processus enfant privé ou HTTP étendu"]
    Extension["nxa-extensions<br/>Grants étendus, reçus, observation, protocole"]

    TUI <-->|Commandes / événements| Headless
    TUI -. "backend de développement en processus" .-> Bootstrap
    Web <-->|HTTP + SSE| Server
    Headless --> Bootstrap
    Server --> Bootstrap
    Bootstrap -->|Assemblage de session| Runtime
    Bootstrap -. "composition optionnelle de conteneurs" .-> Container
    Bootstrap -->|"Ouvre le stockage sélectionné"| Store
    Core --- Runtime
    Runtime --> Context
    Context --> Core
    Runtime <-->|Port fournisseur| Provider
    Runtime <-->|Port d'outils| Tools
    Container -. "Exécuteurs de fichiers et de commandes" .-> Tools
    Runtime <-->|Port de stockage| Store
    Tools -->|Appels directs| Builtin
    Tools --> Bridge
    Bridge -->|"argv ou stdin bornés"| Plugins
    App -. "processus enfant stdio privé + SDK" .-> Headless
    App -. "HTTP/SSE étendu" .-> Server
    Server -. "adaptateur installé par l'hôte<br/>désactivé par défaut" .-> Extension
    Extension -.-> Core
```

<details>
<summary>Topologie des conteneurs</summary>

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
    participant Store as Stockage de session

    UI->>Runtime: Soumettre la tâche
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
                Runtime->>Runtime: Valider et autoriser
                opt Approbation requise
                    Runtime-->>UI: ApprovalRequired
                    UI->>Runtime: Approuver l'appel exact
                end
                opt Appel persistant avec effets de bord
                    Runtime->>Store: Enregistrer l'intention d'opération
                    Store-->>Runtime: Durabilité confirmée
                end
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

Les outils intégrés s'exécutent dans le processus, ou dans la charge de travail
lorsque l'exécution en conteneur est sélectionnée. Web et bureau peuvent importer
des manifestes d'outils de commande locaux sous **Paramètres → Plugins**. Les
manifestes v2 reçoivent du JSON validé par schéma sur stdin, les plugins
s'exécutent avec un `TMPDIR` et un `HOME` privés, et macOS peut accorder à un
plugin v2 un répertoire d'exécution en lecture seule. Les outils basés sur une
session peuvent être approuvés une fois, pour la tâche ou pour la session
active. Les grants sont limités à un outil et ne sont pas restaurés depuis
l'historique.

Les outils Node.js optionnels dans [`plugins/`](../../plugins/README.md) ajoutent
la revue Git, les vérifications de projet, la récupération de documentation, la
navigation LSP multilingue et un pont pour certains outils MCP stdio. Le cœur
n'implémente pas de support MCP général, et il n'existe pas d'API de plugin pour
code navigateur ; l'automatisation du navigateur est disponible via un service
MCP sélectionné. Voir le [guide des plugins](../design/04-tool-plugins.md).

Pour le contrôle au niveau application, [`extensions/`](../../extensions/README.md)
sépare le protocole partagé indépendant du langage du code propre à chaque
langage :

- [`extensions/protocol/`](../../extensions/protocol/) contient le schéma
  versionné et les fixtures de conformité/protocole.
- [`extensions/typescript/`](../../extensions/typescript/README.md) contient le
  SDK TypeScript, l'hôte de référence Goal et sa politique, des utilitaires
  déterministes de preuve de code/vérificateur, et les tests Node.
- [`extensions/python/`](../../extensions/python/README.md) contient le paquet
  Python `nxa_sdk` sans dépendance pour les sessions enfants stdio privées et
  HTTP/SSE étendu, avec des tests reposant uniquement sur la bibliothèque
  standard.

Le crate expérimental `nxa-extensions` est un domaine indépendant du transport
pour les grants émis par l'hôte et liés au projet/modèle, les reçus bornés et un
registre durable privé optionnel, la projection et la réconciliation
d'événements, et des utilitaires de protocole clos. Le serveur ne possède que
l'adaptateur HTTP/SSE optionnel, activé via une API hôte explicite ; il est
désactivé par défaut, n'a aucun chemin d'activation CLI, configuration ou outil
modèle, et n'expose aucune surface d'approbation. `nxa-headless` conserve son
profil stdio v1 distinct. Les grants et jetons restent uniquement en mémoire ;
un hôte de confiance peut éventuellement ouvrir un registre durable privé pour
des reçus bornés et des planchers de génération. Les opérations testées couvrent
la création/restauration de session, la soumission en lecture seule,
queue/steer/cancel, les instantanés et l'observation projetée.

L'exemple Goal s'exécute comme du code local de premier plan de confiance
au-dessus d'un processus enfant Headless privé en lecture seule, avec récupération
revue explicite et rotation de contexte. Ce n'est pas une sandbox ni un composant
inclus, et les utilitaires de manifeste/preuve sont des briques validées par
tests plutôt qu'un chargeur automatique tiers. Voir la
[conception d'extensibilité](../design/17-extensibility.md), le
[contrat de contrôle](../contracts/07-extension-control.md) et
l'[enregistrement de tâche](../tasks/20-extensibility.md).

## Tests et preuves

- **CI :** tests du workspace sous macOS et Ubuntu, plus formatage, Clippy,
  documentation et vérifications hors ligne des outils de benchmark.
- **Vérifications séparées :** régressions Web, tests des plugins de commande
  Node et des extensions TypeScript, tests du SDK Python, tests d'empaquetage de
  version hors ligne et tests de fumée du lanceur macOS. Les vérifications
  Docker nécessitant un environnement provisionné sont optionnelles. Voir le
  [guide de test](../testing.md).
- **Charges de travail mesurées :** [preuves de référence M0](../tasks/04-m0-gates.md),
  [historique des exécutions SWE-bench](../research/agent-benchmarks.md) et
  l'[expérience de contexte 16K](../tasks/10-small-context-optimization.md#2-evidence-and-limits-of-the-existing-experiments).
  Ce sont des résultats circonscrits, pas un taux de réussite global.

## Sécurité et confiance

Le serveur écoute sur la boucle locale. Les fournisseurs configurés et les vrais
outils exigent une authentification ; l'exécution locale de commandes exige une
sandbox du système d'exploitation. Le mode développement autorise les opérations
de projet/temp et demande avant tout accès externe ; `--strict-tools` confirme
aussi les mutations et les commandes. Les approbations de plugins par tâche et
par session sont en mémoire, limitées à un outil, et jamais restaurées depuis
l'historique. Le contrôle d'extensions au niveau application est installé par
l'hôte et optionnel : les grants sont opaques, liés au projet/modèle, expirants
et revérifiés avant l'envoi et la livraison ; les événements, le texte du modèle
et les observations ne peuvent ni installer ni élever une extension, et il
n'existe aucune surface d'approbation d'extension. L'hôte Goal est du code de
confiance côté opérateur, pas une sandbox pour code hostile. Le réseau des outils
est activé par défaut et peut être désactivé indépendamment de l'accès aux
fournisseurs. L'annulation n'est pas un retour arrière, et l'exécution
expérimentale en conteneur n'est pas une frontière d'isolation approuvée. Voir
[Sécurité](../../SECURITY.md) et la [conception de sécurité](../design/06-security.md).

## État du projet

**0.5.1-beta.2.** Les jalons M0–M4 définis sont complets pour leurs environnements
de référence consignés. La tranche d'extensibilité M5 pilotée par la demande est
expérimentale et optionnelle : le contrôle d'extensions étendu installé par
l'hôte, les fixtures protocole/SDK, ainsi que le pilote Goal TypeScript et le
SDK Python sont implémentés et vérifiés localement, pas une place de marché
d'extensions tierces ni une garantie d'isolation. Aucune prétention de
préparation à la production ou à la sécurité n'est faite.
[État de la migration](../tasks/08-architecture-migration.md) · [Contribuer](../../CONTRIBUTING.md)

### Vision

Gardez le cœur d'exécution petit et donnez aux modèles les preuves dont ils ont
besoin sans rejouer une transcription sans cesse croissante. L'estimation et la
compaction du contexte sont implémentées ; [Semantic IR et mémoire d'inspiration compilateur](../research/task-context-compiler.md)
restent des sujets de recherche.

## Licence

[MIT](../../LICENSE) · Copyright (c) 2026 Lam K.
