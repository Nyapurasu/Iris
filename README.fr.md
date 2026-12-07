<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Logo Iris"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>Un explorateur de fichiers Windows rapide, efficace et élégant.</b><br>
Développé en Rust &amp; GPUI, réunissant un lanceur global natif, des gestes personnalisables, un renommage par lot intelligent et un système de plugins en bac à sable dans un seul exécutable compact.<br>
<sub>Inspiré par <a href="https://github.com/Koimsurai/Arke">Arke</a>, <a href="https://www.voidtools.com/">Everything</a> et <a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a>.</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Dernière version"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 et 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <b>Français</b> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/icons-light.png" alt="Explorateur Iris en thème clair avec barre latérale Mica, grille de miniatures nette et volet d'aperçu à droite"></p>

## Pourquoi Iris

**Un flux de travail bureautique unifié.** La navigation dans les fichiers, un lanceur global natif `Alt+Space`, la comparaison en double volet et un hôte de plugins API v1 cohabitent au sein d'une seule application native — sans jongler entre des utilitaires d'arrière-plan distincts ni subir des styles de fenêtres disparates.

**Une recherche instantanée conçue pour les utilisateurs avancés et les flux multilingues.** Iris maintient un index des noms de fichiers NTFS (avec mises à jour optionnelles en arrière-plan via MFT + USN Change Journal) associé à la correspondance chinoise Pinyin et Shuangpin, à une syntaxe de requête `+` / `-` / `"exact phrase"` / de type regex, ainsi qu'à un volet d'aperçu en direct directement dans le lanceur.

**Navigation fluide et contrôle par gestes.** Naviguez grâce aux gestes à la souris par bouton droit (accompagnés d'un HUD de tracé visuel en direct et de raccourcis directs vers des dossiers), aux balayages à deux doigts sur pavé tactile de précision (avec sens inversible), à la sélection au lasso compatible avec l'Explorateur depuis les éléments non sélectionnés, aux onglets verticaux épinglés et aux volets scindés avec notifications de comparaison de dossiers en bas à droite.

**Travail quotidien plus rapide et organisation plus claire.** Renommez des fichiers par lot proprement avec Rechercher/Remplacer, une numérotation séquentielle pure indépendante des noms d'origine, des jetons date/heure ISO 8601 et les métadonnées photo EXIF. Organisez vos emplacements fréquents grâce à des groupes de favoris de type Chrome avec des couleurs de dossier personnalisées par groupe.

**Élégant, natif et respectueux.** Le rendu GPUI accéléré par le matériel s'allie aux thèmes Clair/Sombre/Atténué, aux matériaux translucides Mica/Acrylic, aux entrées du menu contextuel Windows « Nouveau » mises en cache au démarrage, à 9 langues d'interface, au mode portable optionnel (`portable.txt`), à zéro télémétrie et aux mises à jour automatiques vérifiées par Minisign.

Si Iris vous est utile, une ⭐ sur GitHub aide d'autres personnes à le découvrir.

## Fonctionnalités

<table>
  <tr>
    <td width="50%"><img src=".github/assets/launcher-application.png" alt="Lanceur global natif d'Iris recherchant des applications avec les raccourcis rapides Alt+1 à Alt+8"></td>
    <td width="50%"><img src=".github/assets/launcher-file.png" alt="Lanceur global natif d'Iris recherchant des fichiers indexés avec aperçu multimédia en direct et métadonnées"></td>
  </tr>
  <tr>
    <td><b>Lanceur global natif — Applications (`Alt+Space`) :</b> Lance instantanément les applications installées grâce aux raccourcis rapides `Alt+1`–`Alt+8`, à la navigation au clavier et à un aperçu grand format des icônes — le tout intégré sans plugin.</td>
    <td><b>Lanceur global natif — Aperçu instantané de fichiers et médias :</b> Recherchez les fichiers indexés sur l'ensemble de vos lecteurs et consultez des aperçus détaillés de vidéos, d'images et de documents avec horodatages et taille directement en ligne.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/batch%20rename.png" alt="Boîte de dialogue Renommage par lot d'Iris affichant Rechercher et remplacer, le mode Séquentiel, les formats Date/Heure, les jetons EXIF et l'aperçu avant/après en direct"></td>
    <td width="50%"><img src=".github/assets/%E6%94%B6%E8%97%8F%E5%88%86%E7%BB%84.png" alt="Page d'accueil d'Iris présentant des groupes de favoris personnalisés colorés et les cartes de lecteurs"></td>
  </tr>
  <tr>
    <td><b>Renommage par lot avancé (`F2`) :</b> Basculez aisément entre Rechercher et remplacer et la numérotation séquentielle ; insérez des dates ISO 8601 ou des jetons EXIF d'appareil photo/objectif/résolution avec aperçu en temps réel.</td>
    <td><b>Groupes de favoris colorés personnalisés :</b> Classez vos dossiers dans des groupes de signets façon Chrome sur la page d'accueil et dans la barre latérale, avec couleurs de dossier personnalisées par groupe et import/export JSON.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Vue Détails en thème sombre d'Iris avec statistiques de sélection multiple et menu contextuel net"></td>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Vue Icônes en thème clair d'Iris avec barre latérale Mica givrée et volet d'aperçu à droite"></td>
  </tr>
  <tr>
    <td><b>Menu contextuel rapide et thème sombre :</b> Barre d'actions rapides Couper/Copier/Renommer par lot/Supprimer, éléments du sous-menu Windows « Nouveau » mis en cache au démarrage et volet récapitulatif des types et de la taille pour les sélections multiples.</td>
    <td><b>Thème clair givré et volet d'aperçu :</b> Miniatures haute définition associées à un volet d'aperçu ajustable (conservé visible même en mode scindé) affichant les dimensions complètes des images et les horodatages.</td>
  </tr>
</table>

### Démonstrations interactives de recherche et de gestes

<p align="center"><b>Recherche instantanée de fichiers et d'index</b></p>
<p align="center"><img src=".github/assets/Search.gif" alt="Démonstration de recherche instantanée de fichiers, filtrage et navigation dans les résultats avec Iris"></p>

<p align="center"><b>Gestes à la souris (bouton droit) et HUD visuel</b></p>
<p align="center"><img src=".github/assets/%E9%BC%A0%E6%A0%87%E6%89%8B%E5%8A%BF.gif" alt="Démonstration du tracé de geste à la souris avec le bouton droit et de l'indicateur d'action HUD visuel dans Iris"></p>

**Navigation, sélection au lasso et gestes**
- Trois vues : Détails (développement des dossiers en ligne, tri multicolonne, réorganisation des colonnes, cibles de liens et regroupement réductible), Icônes (redimensionnables jusqu'à 256 px avec `Ctrl+Wheel`) et Colonnes (largeurs ajustables). Chaque dossier mémorise sa propre disposition et son ordre de tri.
- Sélection au lasso compatible avec l'Explorateur : un glisser-déposer gauche sur un élément non sélectionné démarre proprement un cadre de sélection au lieu de déplacer accidentellement l'élément ; un glisser-déposer droit exécute les gestes à la souris lorsqu'ils sont activés, ou ouvre un cadre de sélection droit lorsque les gestes à la souris sont désactivés.
- Paramètres unifiés **Settings → Gestures** : configurez les **gestes à la souris par bouton droit** (avec retour HUD visuel et actions personnalisables telles que Précédent, Suivant, Dossier parent, Actualiser ou accès direct à un dossier favori) ainsi que les **balayages à deux doigts sur pavé tactile de précision** (avec option d'inversion du sens).
- Onglets verticaux épinglés, espaces de travail enregistrés, vue scindée côte à côte (avec prise en charge complète du volet d'aperçu et notifications de comparaison de dossiers en bas à droite), barre latérale rétractable (`Ctrl+B`), zoom d'interface `80%`–`150%` et palette de commandes (`Ctrl+Shift+P`).

**Lanceur global natif (`Alt+Space`)**
- Intégré directement dans Iris et présenté dans le guide de configuration animé. Reste accessible à tout moment pendant qu'Iris s'exécute dans la zone de notification, avec raccourcis, sources de résultats et portée de recherche configurables dans **Settings → Launcher**.

**Recherche, Pinyin et Shuangpin**
- Recherche au fil de la frappe limitée au dossier actif, aux sous-dossiers ou à Ce PC, avec correspondance approximative, recherche dans le contenu des fichiers PDF/Office et filtrage par requête `+` / `-` / `"exact phrase"` / de type regex.
- Indexation complète des noms de fichiers en Pinyin chinois et initiales prête à l'emploi, ainsi que dispositions Shuangpin sélectionnables dans **Settings → Search → Pinyin input**.

**Moteur de fichiers, Propriétés et Favoris**
- File d'opérations sur fichiers asynchrone par disque avec cartes de progression, pause/reprise, annuler/rétablir, vérification de copie, « Déplacer vers un nouveau dossier » et fenêtre Propriétés personnalisée (`Alt+Enter`) offrant une répartition rapide de l'espace des dossiers et la vérification SHA-256.
- Gestionnaire **Settings → Favorites** de type Chrome pour rechercher, réordonner, renommer, attribuer des couleurs personnalisées par groupe créé par l'utilisateur et importer/exporter des sauvegardes JSON.

**Intégration Windows native**
- Entrées du menu contextuel **« Nouveau »** de l'Explorateur Windows mises en cache au démarrage, formats date/heure ISO 8601 étendus et formats régionaux Windows court/long, option **toujours afficher les tailles en Ko**, extensions shell tierces isolées, prise en charge complète de UI Automation pour Narrateur/NVDA et **9 langues d'interface** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Installation et mode portable

Téléchargez depuis [Releases](https://github.com/Nyapurasu/Iris/releases). Les versions portable et installable partagent exactement les mêmes fonctionnalités et stockent la configuration dans `%APPDATA%\Iris` (caches/index/plugins dans `%LOCALAPPDATA%\Iris`) :

- **Exécutable unique portable** `iris-<version>.exe` (`iris-<version>-arm64.exe` pour ARM64) : s'exécute n'importe où sans installation. Placez un fichier vide `portable.txt` à côté de `iris.exe` pour stocker tous les paramètres, index et plugins dans un dossier `data\` adjacent.
- **Installateur** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` pour ARM64) : installation par utilisateur par défaut (sans UAC requis), ou pour tous les utilisateurs dans `Program Files` avec intégration au menu Démarrer et à Paramètres Windows › Applications.
- **Mises à jour intégrées** : Les versions publiées interrogent [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) et vérifient chaque binaire et journal des modifications téléchargé à l'aide de la clé publique Minisign intégrée à Iris (`update_sig.rs`).

<details>
<summary><b>Service de recherche en arrière-plan optionnel</b></summary>

Dans **Settings → Search → Live updates**, vous pouvez installer un service Windows léger (nécessitant une autorisation administrateur) qui lit uniquement la table MFT NTFS et l'USN Change Journal — jamais le contenu des fichiers — et qui peut être désactivé et supprimé depuis le même interrupteur.

</details>

## Syntaxe de recherche

Appuyez sur `Ctrl+F` (`Ctrl+Shift+F` pour les sous-dossiers, `Ctrl+K` pour Ce PC). Combinez `+`, `-`, `"exact phrase"`, termes de type regex et Pinyin/Shuangpin avec des filtres directement dans la requête :

| Filtre | Exemples | Signification |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Catégorie : folder, document, image, audio, video, archive, code, executable |
| `ext:` ou `*.` | `ext:pdf;docx`, `*.png` | Extension de fichier |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Taille (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Mot-clé de date de modification, plage relative ou date ISO |
| `file:` / `folder:` | `folder: photos` | Correspondre uniquement aux fichiers ou uniquement aux dossiers |
| `folder\name` | `docs\report` | Correspondre à un nom dans un dossier correspondant à `docs` |
| `content:` | `content:"deadline"` | Recherche dans le texte des fichiers, y compris PDF et Office (dossier actif et sous-dossiers) |

## API d'intégration (JSON v1)

Les lanceurs, utilitaires de saut dans les boîtes de dialogue et scripts d'automatisation (ALTRun, Listary, AutoHotkey, PowerShell, etc.) peuvent lire les volets ouverts et sélections, ouvrir des dossiers ou déclencher des commandes d'interface via une interface JSON v1 **locale uniquement et non destructive** (les commandes modifiant des fichiers telles que `delete`, `paste`, `copy_to_peer`, `undo` sont interdites). Spécification complète : [docs/integration.md](docs/integration.md).

### Deux canaux

1. **Ligne de commande (`iris.exe --api`)** :
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Read windows, tabs, panes, and selection (use "selection":false for fast location-only polling)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # Read JSON request from stdin via "--api -"
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Aides CLI directes : `iris.exe "D:\Folder"` et `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (IPC à faible latence pour raccourcis et aides de dialogue)** :
   - Classe de fenêtre cible : `ArkeWindow` (la fenêtre au premier plan dans l'ordre Z est la plus récemment utilisée ; les fenêtres contextuelles utilisent `ArkeWindow.Popup`).
   - Envoyez `WM_COPYDATA` (`0x004A`, recommandé via `SendMessageTimeoutW` + `SMTO_ABORTIFHUNG`) avec `wParam = caller_hwnd`, `dwData = 0x454B5241` (`"ARKE"`) et des octets JSON UTF-8. Iris renvoie de manière synchrone une réponse `WM_COPYDATA` avec `dwData = 0x454B5241`.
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
| `state` | `selection` (bool, par défaut `true`) | Renvoie les fenêtres dans l'ordre Z, onglets, volets, `location` (`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`) et `selection`. |
| `open` | `path` (requis), `new_tab` (bool), `select` (noms) | Ouvre `path` (ou sélectionne le fichier dans son dossier parent) et donne le focus à la fenêtre. |
| `run` | `id` (identifiant de la palette de commandes) | Exécute une commande autorisée dans le volet actif et répond `{"v":1,"ok":true}`. |
| `commands` | *(aucun)* | Liste les paires localisées `{ "id", "name" }` acceptées par `run`. |

## Système de plugins (API v1)

Iris active par défaut son hôte de plugins **API v1** en bac à sable (**Settings → Plugins**). Référence complète du protocole : [docs/plugins.md](docs/plugins.md) et crate SDK [crates/plugin-api](crates/plugin-api).

- **Deux environnements d'exécution en bac à sable** :
  - **Natif (`runtime: "native"`)** : Exécutable statique `.exe` (`x86_64`/`aarch64`) confiné dans un **AppContainer** Windows avec limites de Job (128 MiB de mémoire engagée, 20% CPU, délai d'expiration de 5s par événement). Communique via `iris_plugin_api::process` (trames stdin/stdout préfixées par une longueur `u32` petit-boutiste).
  - **WebAssembly (`runtime: "wasm"`)** : Module `.wasm` `wasm32-unknown-unknown` (binaire plafonné à 1 MiB, mémoire linéaire de 8 MiB, Wasmi avec compteur de carburant). Exporte `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` et importe `arke.request`.
- **Empaquetage et sécurité** : Placez `plugin.json` et le fichier d'entrée à la racine d'une archive `.zip` non chiffrée et installez-la via **Settings → Plugins → Install** (déployé dans `%LOCALAPPDATA%\Iris\plugins\<id>`). Les permissions demandées (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export` transforms, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) sont examinées une seule fois et épinglées par empreinte SHA-256 de révision, avec prise en charge des mises à jour et retours arrière.

## Raccourcis clavier

<details>
<summary>Raccourcis principaux (personnalisables dans Settings → Keyboard shortcuts)</summary>

| Touche | Action |
| --- | --- |
| `Alt+Space` | Ouvrir le lanceur global natif |
| `Ctrl+T` | Aller au dossier (Omnibox : emplacements récents, onglets ouverts, chemins) |
| `Ctrl+Shift+P` | Palette de commandes (exécuter toute commande par son nom) |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | Nouvelle fenêtre / Fermer l'onglet ou le volet / Rouvrir l'onglet fermé |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | Volets scindés : navigation synchronisée / comparer les dossiers |
| `Tab` / `Alt+C` / `Alt+M` | Changer de volet scindé / Copier / Déplacer la sélection vers l'autre volet |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | Rechercher dans le dossier actif / les sous-dossiers / Ce PC |
| `Space` | Coup d'œil |
| `F2` | Renommer / Renommage par lot (lorsque plusieurs éléments sont sélectionnés) |
| `Alt+Enter` | Propriétés (avec répartition de l'espace des dossiers et SHA-256) |
| `Ctrl+Shift+N` | Nouveau dossier |
| `Ctrl+Z` / `Ctrl+Y` | Annuler / Rétablir les opérations sur fichiers |
| `Ctrl+H` / `Ctrl+,` | Afficher/masquer les éléments cachés / Ouvrir les paramètres |

</details>

Consultez [docs/keyboard.md](docs/keyboard.md) pour la liste complète.

## FAQ

<details>
<summary><b>La licence AGPL-3.0 affecte-t-elle un usage personnel ou professionnel ?</b></summary>

Non. Les obligations ne s'appliquent que lorsque vous distribuez des versions modifiées d'Iris ou que vous l'hébergez en tant que service réseau ; une utilisation personnelle normale ou interne en entreprise n'entraîne aucune obligation de distribution.

</details>

<details>
<summary><b>Comment désinstaller complètement Iris ?</b></summary>

Ouvrez **Settings → About → Remove Iris from this computer** (ou exécutez `iris.exe --uninstall` avec les options `--keep-settings` ou `--quiet`). Les copies installées peuvent également être supprimées depuis Paramètres Windows › Applications.

</details>

<details>
<summary><b>Pourquoi Windows SmartScreen peut-il avertir au premier lancement ?</b></summary>

Les binaires publiés ne disposent pas encore d'un certificat Authenticode payant ; les exécutables nouvellement publiés peuvent donc déclencher SmartScreen tant que leur réputation n'est pas établie. Chaque fichier publié inclut une somme de contrôle `.sha256` et une signature `.minisig` vérifiée lors des mises à jour intégrées, et vous pouvez compiler directement depuis les sources.

</details>

<details>
<summary><b>Y aura-t-il une version Linux ou macOS ?</b></summary>

Pas encore. Bien que `crates/core` soit en grande partie indépendant de la plateforme, l'index NTFS, l'intégration au shell et le bac à sable AppContainer pour plugins reposent sur les API Windows.

</details>

## Compiler depuis les sources

Nécessite Windows 10 ou 11, Visual Studio (**Desktop development with C++** + Windows SDK ; définissez `GPUI_FXC_PATH` vers `fxc.exe` si nécessaire) et Rust épinglé dans [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Binaire release avec LTO complet : `cargo build --locked --profile release -p iris-app --bin iris`
- Sans l'hôte de plugins (explorateur + lanceur natif uniquement) : ajoutez `--no-default-features`
- Exécuter les tests : `cargo nextest run --locked --workspace` (ou `cargo test --locked --workspace`)

| Crate | Rôle |
| --- | --- |
| `crates/core` | Listage, tri, filtrage, recherche, Pinyin et moteur d'index NTFS indépendants de la plateforme |
| `crates/formats` | Analyseurs Office, Markdown, EXIF, PDF, d'encodage et de coloration syntaxique |
| `crates/app` | Interface GPUI, lanceur global natif, moteur hôte de plugins, Paramètres et vues Windows |
| `crates/platform` | Couche OS : opérations sur fichiers, menus contextuels shell Windows, lecteurs, Corbeille rapide |
| `crates/ui` | Système de design et composants GPUI (thèmes, icônes, animations, champs de saisie, fenêtres contextuelles) |
| `crates/indexd` | Service Windows d'arrière-plan optionnel lisant NTFS MFT et USN Change Journal |
| `crates/plugin-api` | Types partagés de l'API v1 et utilitaires de transport de sous-processus (`iris-plugin-api`) |
| `crates/remote` | Prise en charge des partages réseau, SFTP et WebDAV |
| `crates/notes` | Analyseur de changesets et de journaux de modifications partagé par What's New et `xtask` |
| `tools/xtask` | Empaquetage des versions, génération des licences, signature Minisign et outillage i18n `app.yml` |

## Confidentialité, crédits et licence

Iris n'envoie **aucune télémétrie**. Les connexions réseau n'ont lieu que lors de l'ouverture de vos emplacements réseau/SFTP/WebDAV configurés ou lors de la vérification des versions sur GitHub Releases (toutes les heures lorsque l'option est activée, ou via votre route miroir/proxy personnalisée optionnelle dans **Settings → About → Updates**, strictement soumise à la vérification de signature Minisign).

**Crédits** : Basé sur et reconnaissant envers [Arke](https://github.com/Koimsurai/Arke).

**Licence** : **[AGPL-3.0](LICENSE)**. Consultez [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) et [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) pour les avis tiers et les licences des crates.
