<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Logo d'Iris"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>L'explorateur de fichiers Windows qui ne se fige pas.</b><br>
Rendu par GPU en Rust, avec un lanceur global natif, des plugins en bac à sable et des API locales rapides — dans un seul exécutable compact.</p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Dernière version"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 et 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <b>Français</b> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/preview.png" alt="Iris affichant un dossier avec le volet d'aperçu ouvert"></p>

## Pourquoi Iris

**Ne se fige jamais.** Le listage, le tri, les miniatures, le calcul de taille des dossiers, la recherche et les opérations sur les fichiers s'exécutent tous hors du thread d'interface. Un partage réseau injoignable ou un dossier de 100 000 fichiers ne vous empêche jamais de faire défiler, de saisir du texte ou de changer d'onglet.

**Trouve tout, instantanément.** Iris maintient un index des noms de fichiers de vos disques avec prise en charge du pinyin chinois et du shuangpin. Avec son service de recherche en arrière-plan facultatif, il lit directement la table MFT (Master File Table) NTFS — indexant des millions de fichiers en quelques secondes — et suit le journal des modifications pour que l'index reste à jour dès le lancement.

**Lanceur global natif intégré (`Alt+Espace`).** Intégré directement dans Iris sans nécessiter d'outil externe ni de plugin. Invoquez-le n'importe où — même lorsque Iris reste dans la zone de notification en arrière-plan — pour rechercher des applications, des fichiers indexés et des outils Windows.

**Les opérations sur les fichiers ne vous font pas attendre.** Déplacer un dossier de 20 000 fichiers vers la Corbeille prend 0,2 seconde au lieu de 47 dans l'Explorateur de fichiers, tout en conservant une restauration identique. Les copies et déplacements affichent la progression, s'enchaînent en file d'attente par disque, se mettent en pause et peuvent être annulés.

**Confortable à travers de nombreux dossiers.** Les onglets vivent dans une barre latérale verticale, peuvent être épinglés et enregistrés dans des espaces de travail. Divisez n'importe quel onglet côte à côte tout en gardant le volet d'aperçu disponible, et comparez proprement des dossiers via des notifications toast en bas à droite.

**Laisse votre système tranquille.** Aucune télémétrie. Hormis le service de recherche facultatif, Iris ne touche au registre que si vous activez « Ouvrir les dossiers dans Iris » (limité à `HKEY_CURRENT_USER\Software\Classes` et rétabli automatiquement lors de la désactivation). Les extensions shell de menu contextuel tierces s'exécutent dans un processus séparé afin qu'une extension défaillante ne puisse pas faire planter Iris.

Si Iris vous est utile, une ⭐ sur GitHub aide d'autres personnes à le découvrir.

## Fonctionnalités

<table>
  <tr>
    <td width="50%"><img src=".github/assets/split-view.png" alt="Un onglet divisé en deux volets, Détails à gauche et Icônes à droite"></td>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Le menu contextuel d'Iris"></td>
  </tr>
  <tr>
    <td>Divisez n'importe quel onglet côte à côte pour parcourir deux emplacements ensemble, avec prise en charge complète du volet d'aperçu et notifications de comparaison de dossiers en bas à droite.</td>
    <td>Le menu contextuel natif et rapide d'Iris avec les éléments du sous-menu Windows « Nouveau » mis en cache au démarrage ; le menu shell complet de Windows reste toujours à un clic.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/quick-look.png" alt="Aperçu rapide affichant un fichier Markdown"></td>
    <td width="50%"><img src=".github/assets/properties.png" alt="La fenêtre Propriétés de dossier d'Iris"></td>
  </tr>
  <tr>
    <td>L'aperçu rapide (Espace) affiche le Markdown façon GitHub, les images, les PDF, les documents Office et le code avec coloration syntaxique.</td>
    <td>Fenêtre Propriétés personnalisée (Alt+Entrée) affichant la répartition de l'espace disque des dossiers, les sommes de contrôle SHA-256 et le déblocage de zone.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Vue Icônes dans le thème clair"></td>
    <td width="50%"><img src=".github/assets/themes.png" alt="Paramètres de thème et de couleur d'accentuation"></td>
  </tr>
  <tr>
    <td>Vues Détails, Icônes et Colonnes — la plupart des types de fichiers s'affichent directement dans le volet d'aperçu redimensionnable.</td>
    <td>Thèmes Clair, Sombre et Atténué avec couleurs d'accentuation personnalisables, matériaux d'arrière-plan translucides, teinte de fond ou images de fond d'écran.</td>
  </tr>
</table>

**Navigation et gestes**
- Trois vues : Détails (avec développement de dossiers en ligne, tri multi-colonnes, réorganisation des colonnes, cibles de liens et regroupement repliable), Icônes (redimensionnables jusqu'à 256 px avec `Ctrl+Molette`) et Colonnes (largeurs ajustables). Chaque dossier mémorise sa propre disposition et son ordre de tri.
- Sélection par rectangle compatible avec l'Explorateur : un cliquer-glisser gauche sur un élément non sélectionné trace proprement un cadre de sélection sans déclencher par erreur un glisser-déposer de fichier ; le cliquer-glisser droit prend en charge les gestes visuels de la souris lorsqu'ils sont activés, ou la sélection par rectangle lorsqu'ils sont désactivés.
- Page unifiée **Paramètres → Gestes** configurant à la fois les **gestes de souris au bouton droit** (avec un HUD de geste en direct et des actions personnalisables, dont l'accès direct à des dossiers spécifiques) et les **balayages à deux doigts sur pavé tactile de précision** (avec inversion facultative du sens de balayage).
- Onglets verticaux épinglés, espaces de travail enregistrés, vue divisée (incluant le volet d'aperçu et les notifications toast pour les comparaisons) et glisser-déposer sur les onglets, les favoris ou les segments de la barre de chemin.
- Barre latérale repliable (`Ctrl+B`) avec tiroir à ouverture au survol facultative, zoom d'interface ajustable (`80%`–`150%`) et palette de commandes (`Ctrl+Shift+P`) avec raccourcis personnalisables.

**Lanceur global natif (`Alt+Espace`)**
- Intégré directement dans Iris (aucun plugin requis) et présenté dans le guide de configuration animé au premier lancement.
- Recherche dans les applications installées, les fichiers et dossiers indexés et les outils système Windows. Configurez le raccourci global, les sources de résultats et le comportement d'affichage sous **Paramètres → Lanceur**.

**Aperçu et Aperçu rapide**
- Volet d'aperçu redimensionnable (conservé en vue divisée) et Aperçu rapide (`Espace`) prenant en charge les images (y compris SVG), les PDF, les documents Word/Excel/PowerPoint, le texte et le code avec coloration syntaxique, le Markdown, les archives, les fichiers `.gz` et les dossiers. Prend en charge des visionneuses externes facultatives telles que QuickLook.

**Recherche et Pinyin / Shuangpin**
- Recherche instantanée à la frappe limitée au dossier actif, aux sous-dossiers ou à Ce PC, avec correspondance floue, recherche dans le contenu (y compris le texte des fichiers PDF et Office) et syntaxe de requête `+` / `-` / `"phrase exacte"` / type regex.
- Indexation complète des noms de fichiers en pinyin chinois et par initiales prête à l'emploi, plus des dispositions shuangpin sélectionnables dans **Paramètres → Recherche → Saisie pinyin**.

**Renommage par lots et opérations sur les fichiers**
- Le **Renommage par lots** intégré prend en charge le rechercher/remplacer de texte, la numérotation séquentielle pure indépendante des noms d'origine et des jetons sélectionnables de date/heure et de métadonnées photo EXIF.
- Moteur de fichiers en file d'attente par disque avec progression, pause/reprise, annulation/rétablissement, vérification de copie, relais facultatif vers un copieur externe (p. ex. TeraCopy), « Déplacer vers un nouveau dossier » et menus déplacer/copier/raccourci au glisser-déposer droit.
- Les Propriétés intégrées (`Alt+Entrée`) calculent la taille de disques entiers en quelques secondes depuis l'index ou la MFT NTFS, calculent les empreintes SHA-256 et débloquent les fichiers téléchargés.

**Gestionnaire de favoris façon Chrome**
- **Paramètres → Favoris** propose une interface de gestionnaire de signets pour rechercher tous vos favoris, déplacer des éléments entre Tuiles, liste Épinglés et groupes personnalisés, réorganiser/renommer les éléments, attribuer des couleurs de dossier personnalisées par groupe créé par l'utilisateur et importer/exporter des sauvegardes JSON.

**Emplacements, archives et intégration Windows**
- Partages réseau (vue hors ligne en cache lorsqu'ils sont inaccessibles, listage des partages `\\server`), prise en charge expérimentale de SFTP et WebDAV avec alias personnalisés, badges de synchronisation OneDrive/cloud sans forcer le téléchargement des espaces réservés et périphériques USB MTP sous Ce PC.
- Aperçu et extraction d'archives `.zip`, `.7z` (y compris les archives chiffrées), `.tar` (`.gz`, `.xz`, `.bz2`, `.zst`) et `.rar`, plus création d'archives `.zip`.
- Entrées du menu contextuel **« Nouveau »** de l'Explorateur Windows mises en cache au démarrage, formats de date/heure ISO 8601 étendus et régionaux Windows courts/longs, option **toujours afficher les tailles en Ko**, extensions shell tierces isolées, prise en charge complète de l'accessibilité UI Automation pour lecteurs d'écran (Narrateur/NVDA) et **9 langues d'interface** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Performances

<p align="center"><img src=".github/assets/responsive.gif" alt="Iris ouvrant un dossier de 100 000 fichiers, avec défilement, tri et filtrage immédiats"></p>

<p align="center"><img src=".github/assets/search-compare.gif" alt="Recherche sur C:\ dans l'Explorateur de fichiers, Files et Iris à vitesse 3x"></p>

<p align="center"><img src=".github/assets/delete-compare.gif" alt="Envoi de 20 000 fichiers (2,48 Go) vers la Corbeille en 0,2 s dans Iris contre 47,3 s dans l'Explorateur de fichiers"></p>

| | Iris (Moteur Arke) | Référence |
| --- | --- | --- |
| Construire l'index complet du disque (~4 M fichiers) à partir de zéro | ~10 s, ~130 Mo de RAM stabilisée | Everything 1.4.1 : 21 s, ~400 Mo |
| Trouver un fichier n'importe où sur `C:\` | Les résultats apparaissent à la frappe | Files 4.3 : ~26 s · Explorateur Windows : aucun résultat après 30 s\* |
| Ouvrir un dossier de 100 000 fichiers | ~0,7 s, 128 Mo | File Pilot 0.8.5 : 1,0–1,4 s, 563 Mo · Explorateur Windows : 2–3 s |
| Déplacer 20 000 fichiers (2,48 Go) vers la Corbeille | 0,2 s | Explorateur Windows : 47,3 s |

\* Le fichier cible se trouvait hors des dossiers indexés par Windows Search ; l'Explorateur est plus rapide dans les chemins indexés.

<details>
<summary>Méthode de mesure (benchmark du moteur Arke en amont)</summary>

Testé sur Intel i9-13900, 64 Go de RAM, NVMe Samsung 990 PRO, Windows 11 (build 26200) avec antivirus en temps réel actif et cache du système de fichiers chaud. Exécutez `iris.exe --bench index` sur votre propre machine pour mesurer localement la vitesse d'indexation. Les mesures sont écrites dans `%LOCALAPPDATA%\Iris\iris.log`.

</details>

## Installation et mode portable

Téléchargez depuis [Releases](https://github.com/Nyapurasu/Iris/releases). Les versions portable et installateur contiennent le même binaire Iris et enregistrent les paramètres dans `%APPDATA%\Iris` (caches/index/plugins dans `%LOCALAPPDATA%\Iris`) :

- **Exécutable portable unique** `iris-<version>.exe` (`iris-<version>-arm64.exe` pour ARM64) : s'exécute n'importe où sans aucune installation. La création d'un fichier vide `portable.txt` à côté de `iris.exe` bascule Iris en mode portable strict stockant toutes les données dans un dossier adjacent `data\`.
- **Installateur** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` pour ARM64) : installation par utilisateur par défaut (sans invite administrateur), ou pour tous les utilisateurs dans `Program Files`, avec création des raccourcis du menu Démarrer et désinstallation via Paramètres Windows › Applications.
- **Mises à jour intégrées** : les versions publiées vérifient [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) et contrôlent chaque exécutable et journal des modifications téléchargé à l'aide de la clé publique Minisign intégrée à Iris (`update_sig.rs`).

<details>
<summary><b>Service de recherche en arrière-plan facultatif</b></summary>

Sous **Paramètres → Recherche → Mises à jour en direct**, vous pouvez installer un service Windows léger (nécessite une confirmation UAC) qui lit uniquement la table MFT NTFS et le journal des modifications USN — jamais le contenu des fichiers — et peut être supprimé proprement depuis le même commutateur.

</details>

## Syntaxe de recherche

Appuyez sur `Ctrl+F` (`Ctrl+Shift+F` pour les sous-dossiers, `Ctrl+K` pour Ce PC). En plus de `+`, `-`, `"phrase exacte"`, des règles de type regex et du pinyin/shuangpin chinois, combinez directement des filtres dans la requête :

| Filtre | Exemples | Signification |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Catégorie : `folder`, `document`, `image`, `audio`, `video`, `archive`, `code`, `executable` |
| `ext:` ou `*.` | `ext:pdf;docx`, `*.png` | Extension de fichier |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Taille (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Mot-clé de date de modification, plage relative ou date ISO |
| `file:` / `folder:` | `folder: photos` | Correspondre uniquement aux fichiers ou uniquement aux dossiers |
| `folder\name` | `docs\report` | Correspondre au nom dans un dossier correspondant à `docs` |
| `content:` | `content:"deadline"` | Recherche de texte dans les fichiers, y compris PDF et Office (dossier actif et sous-dossiers) |

## API d'intégration (JSON v1)

Les lanceurs, assistants de saut dans les boîtes de dialogue et scripts d'automatisation (ALTRun, Listary, AutoHotkey, PowerShell, etc.) peuvent lire les volets/sélections ouverts, naviguer dans les dossiers ou déclencher des commandes d'interface via une interface JSON v1 **strictement locale et non destructive** (les commandes modifiant des fichiers comme `delete`, `paste`, `move_to_peer`, `undo` sont interdites). Spécification complète : [docs/integration.md](docs/integration.md).

### Deux canaux

1. **Ligne de commande (`iris.exe --api`)** :
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Lire fenêtres, onglets, volets et sélection (utilisez "selection":false pour un polling rapide des emplacements seuls)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # Lire la requête JSON depuis stdin via "--api -"
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Aides directes : `iris.exe "D:\Folder"` et `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (IPC rapide pour raccourcis et assistants de dialogue)** :
   - Classe de fenêtre cible : `ArkeWindow` (la plus au premier plan dans l'ordre Z est la dernière utilisée ; les fenêtres contextuelles utilisent `ArkeWindow.Popup`).
   - Envoyez `WM_COPYDATA` (`0x004A`, recommandé via `SendMessageTimeoutW` + `SMTO_ABORTIFHUNG`) avec `wParam = caller_hwnd`, `dwData = 0x454B5241` (`"ARKE"`) et les octets JSON en UTF-8. Iris renvoie de manière synchrone une réponse `WM_COPYDATA` avec `dwData = 0x454B5241`.
   ```ahk
   ArkeAsk(hwnd, req) {
       global Reply := ""
       sz := StrPut(req, "UTF-8") - 1, buf := Buffer(sz + 1), StrPut(req, buf, "UTF-8")
       cds := Buffer(A_PtrSize * 3, 0)
       NumPut("UPtr", 0x454B5241, cds, 0), NumPut("UInt", sz, cds, A_PtrSize), NumPut("Ptr", buf.Ptr, cds, A_PtrSize * 2)
       OnMessage(0x4A, OnReply)
       DllCall("SendMessageTimeoutW", "Ptr", hwnd, "UInt", 0x4A, "Ptr", A_ScriptHwnd, "Ptr", cds.Ptr, "UInt", 0x2, "UInt", 5000, "Ptr*", &r := 0)
       OnMessage(0x4A, OnReply, 0)
       return Reply
   }
   ```

| `cmd` | Paramètres | Comportement |
| --- | --- | --- |
| `state` | `selection` (bool, `true` par défaut) | Renvoie les fenêtres ordonnées en Z, onglets, volets, `location` (`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`) et `selection`. |
| `open` | `path` (requis), `new_tab` (bool), `select` (noms) | Ouvre `path` (ou sélectionne le fichier dans son dossier parent) et donne le focus à la fenêtre. |
| `run` | `id` (identifiant de la palette de commandes) | Exécute une commande autorisée dans le volet actif et répond `{"v":1,"ok":true}`. |
| `commands` | *(aucun)* | Liste les paires localisées `{ "id", "name" }` acceptées par `run`. |

## Système de plugins (API v1)

Iris active par défaut son hôte de plugins en bac à sable **API v1** (**Paramètres → Plugins**). Référence complète du protocole : [docs/plugins.md](docs/plugins.md) et crate SDK [crates/plugin-api](crates/plugin-api).

- **Deux environnements d'exécution en bac à sable** :
  - **Natif (`runtime: "native"`)** : `.exe` statique (`x86_64`/`aarch64`) confiné dans un **AppContainer** Windows et soumis aux limites de Job (128 Mio de RAM engagée, 20 % CPU, délai de 5 s par événement). Communique via `iris_plugin_api::process` (trames stdin/stdout préfixées par longueur `u32` little-endian).
  - **WebAssembly (`runtime: "wasm"`)** : module `.wasm` `wasm32-unknown-unknown` (limite binaire de 1 Mio, 8 Mio de mémoire linéaire, Wasmi avec comptage de fuel). Exporte `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` et importe `arke.request`.
- **Empaquetage et sécurité** : Empaquetez `plugin.json` + le fichier d'entrée à la racine d'un `.zip` non chiffré et installez-le via **Paramètres → Plugins → Installer** (copié dans `%LOCALAPPDATA%\Iris\plugins\<id>`). Les permissions (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export`, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) sont approuvées par empreinte SHA-256 de révision, avec prise en charge des mises à jour et des retours arrière.
- **Exemples pour développeurs (`examples/`)** : [examples/batch-rename](examples/batch-rename/README.md) (formulaire Wasm avec aperçu en direct) et [examples/launcher](examples/launcher/README.md) (exemple SDK de lanceur natif AppContainer — l'usage quotidien d'Iris inclut déjà le lanceur natif et le renommage par lots intégrés).

## Raccourcis clavier

<details>
<summary>Raccourcis principaux (personnalisables sous Paramètres → Raccourcis clavier)</summary>

| Touche | Action |
| --- | --- |
| `Alt+Espace` | Ouvrir le lanceur global natif intégré |
| `Ctrl+T` | Aller au dossier (Omnibox : emplacements récents, onglets ouverts, chemins) |
| `Ctrl+Shift+P` | Palette de commandes (exécuter n'importe quelle commande par son nom) |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | Nouvelle fenêtre / Fermer l'onglet ou le volet / Rouvrir l'onglet fermé |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | Volets divisés : navigation synchronisée / comparer les dossiers |
| `Tab` / `Alt+C` / `Alt+M` | Changer de volet divisé / Copier / Déplacer la sélection vers l'autre volet |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | Rechercher dans le dossier actif / les sous-dossiers / Ce PC |
| `Espace` | Aperçu rapide |
| `F2` | Renommer / Renommage par lots (lorsque plusieurs éléments sont sélectionnés) |
| `Alt+Entrée` | Propriétés (avec répartition des tailles et SHA-256) |
| `Ctrl+Shift+N` | Nouveau dossier |
| `Ctrl+Z` / `Ctrl+Y` | Annuler / Rétablir les opérations sur les fichiers |
| `Ctrl+H` / `Ctrl+,` | Afficher/masquer les éléments cachés / Ouvrir les Paramètres |

</details>

Consultez [docs/keyboard.md](docs/keyboard.md) pour la liste complète.

## FAQ

<details>
<summary><b>La licence AGPL-3.0 affecte-t-elle l'usage personnel ou en entreprise ?</b></summary>

Non. Les obligations ne s'appliquent que si vous distribuez des versions modifiées d'Iris ou l'hébergez en tant que service réseau ; une utilisation personnelle normale ou interne en entreprise n'entraîne aucune obligation de distribution.

</details>

<details>
<summary><b>Comment désinstaller complètement ?</b></summary>

Ouvrez **Paramètres → À propos → Supprimer Iris de ce PC** (ou exécutez `iris.exe --uninstall` avec les options facultatives `--keep-settings` ou `--quiet`). Les versions installées peuvent également être désinstallées depuis Paramètres Windows › Applications.

</details>

<details>
<summary><b>Pourquoi Windows SmartScreen peut-il avertir au premier lancement ?</b></summary>

Les binaires publiés sont actuellement compilés par la communauté sans certificat Authenticode payant ; les nouvelles versions peuvent donc déclencher SmartScreen le temps que la réputation s'établisse. Chaque fichier distribué inclut une somme de contrôle `.sha256` et une signature `.minisig` vérifiée lors des mises à jour intégrées, et vous pouvez compiler directement depuis les sources.

</details>

<details>
<summary><b>Y aura-t-il une version Linux ou macOS ?</b></summary>

Pas encore. Bien que `crates/core` soit en grande partie indépendant de la plateforme, l'index NTFS rapide, le service MFT, l'intégration au shell et le bac à sable AppContainer des plugins reposent fortement sur les API Windows.

</details>

## Compiler depuis les sources

Nécessite Windows 10 ou 11, Visual Studio (**Développement Desktop en C++** + SDK Windows ; définissez `GPUI_FXC_PATH` vers `fxc.exe` si nécessaire) et la version de Rust épinglée dans [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Binaire de distribution LTO complet : `cargo build --locked --profile release -p iris-app --bin iris`
- Sans l'hôte de plugins (explorateur + lanceur natif uniquement) : ajoutez `--no-default-features`
- Exécuter les tests : `cargo nextest run --locked --workspace` (ou `cargo test --locked --workspace`)

| Crate | Rôle |
| --- | --- |
| `crates/core` | Listage, tri, filtrage, recherche, pinyin et moteur d'index NTFS indépendants de la plateforme |
| `crates/formats` | Analyseurs Office, Markdown, EXIF, PDF, encodage et coloration syntaxique |
| `crates/app` | Interface GPUI, lanceur global intégré, runtime de l'hôte de plugins, Paramètres, vues Windows |
| `crates/platform` | Couche OS : opérations sur les fichiers, menus contextuels shell Windows, lecteurs, Corbeille rapide |
| `crates/ui` | Système de design et composants GPUI (thèmes, icônes, animations, champs de saisie, fenêtres contextuelles) |
| `crates/indexd` | Service Windows en arrière-plan facultatif lisant la MFT NTFS et le journal des modifications USN |
| `crates/plugin-api` | Types partagés de l'API v1 et utilitaires de transport pour sous-processus (`iris-plugin-api`) |
| `crates/remote` | Prise en charge des partages réseau, SFTP et WebDAV |
| `crates/notes` | Analyseur de changesets et de journaux des modifications partagé par Nouveautés et `xtask` |
| `tools/xtask` | Empaquetage des versions, génération des licences, signature Minisign et outillage i18n `app.yml` |

## Confidentialité, crédits et licence

Iris n'envoie **aucune télémétrie**. Les connexions réseau n'ont lieu que lors de l'ouverture de vos emplacements réseau/SFTP/WebDAV configurés ou lors de la vérification des GitHub Releases (toutes les heures si activée, ou via votre route miroir/proxy personnalisée facultative dans **Paramètres → À propos → Mises à jour**, strictement encadrée par la vérification de signature Minisign).

**Crédits** : Construit sur [Koimsurai/Arke](https://github.com/Koimsurai/Arke), [Nyapurasu/Arke-Plugin-Host](https://github.com/Nyapurasu/Arke-Plugin-Host/tree/source/upstream-main) et la [branche lanceur d'Arke](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71), propulsé par [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) de Zed.

**Licence** : **[AGPL-3.0](LICENSE)**. Voir [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) et [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) pour les attributions et licences des crates.
