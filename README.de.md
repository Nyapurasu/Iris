<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris-Logo"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>Ein schneller, effizienter und eleganter Windows-Dateiexplorer.</b><br>
Entwickelt in Rust &amp; GPUI – vereint einen nativen globalen Starter, anpassbare Gesten, intelligente Stapelumbenennung und ein isoliertes Plugin-System in einer kompakten ausführbaren Datei.<br>
<sub>Inspiriert von <a href="https://github.com/Koimsurai/Arke">Arke</a>, <a href="https://www.voidtools.com/">Everything</a> und <a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a>.</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Aktuelle Version"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 und 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <b>Deutsch</b> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/icons-light.png" alt="Iris Explorer im hellen Design mit Mica-Seitenleiste, gestochen scharfem Miniaturbildraster und rechtem Vorschaubereich"></p>

## Warum Iris

**Ein nahtloser Desktop-Workflow.** Dateibrowsing, ein nativer globaler `Alt+Leertaste`-Starter, zweigeteilte Vergleichsansicht und ein API-v1-Plugin-Host laufen in einer einzigen nativen Anwendung – kein Jonglieren mit separaten Hintergrundtools oder uneinheitlichen Fensterstilen.

**Sofortsuche für Power-User und mehrsprachige Arbeitsabläufe.** Iris führt einen NTFS-Dateinamenindex (optional mit Hintergrund-Updates über MFT + USN Change Journal), kombiniert mit chinesischem Pinyin- und Shuangpin-Abgleich, Abfragesyntax mit `+` / `-` / `"exakte Phrase"` / Regex-ähnlichen Ausdrücken sowie einem Live-Vorschaubereich direkt im Starter.

**Mühelose Navigation und Gestensteuerung.** Navigieren Sie mit Rechtsklick-Mausgesten (inklusive visuellem Pfad-HUD und anpassbaren Ordnersprüngen), Zwei-Finger-Wischgesten auf Präzisions-Touchpads (mit umkehrbarer Richtung), Explorer-kompatibler Rahmenauswahl ab nicht ausgewählten Elementen, vertikalen angehefteten Tabs und geteilten Ansichten mit Benachrichtigungen zum Ordnervergleich unten rechts.

**Schnelleres tägliches Arbeiten und klarere Struktur.** Benennen Sie Dateien sauber im Stapel per Suchen/Ersetzen, reiner fortlaufender Nummerierung unabhängig vom Originalnamen, ISO-8601-Datums-/Zeit-Tokens und Foto-EXIF-Metadaten um. Organisieren Sie häufig genutzte Orte in Favoritengruppen im Chrome-Stil mit individuellen Gruppen-Ordnerfarben.

**Elegant, nativ und respektvoll.** Hardwarebeschleunigtes GPUI-Rendering trifft auf die Designs Hell/Dunkel/Gedimmt, transluzente Mica-/Acrylic-Materialien, beim Start zwischengespeicherte Windows-Einträge im Kontextmenü „Neu“, 9 Oberflächensprachen, optionalen portablen Modus (`portable.txt`), null Telemetrie und durch Minisign verifizierte automatische Updates.

Wenn Ihnen Iris weiterhilft, hilft ein ⭐ auf GitHub anderen dabei, das Projekt zu finden.

## Funktionen

<table>
  <tr>
    <td width="50%"><img src=".github/assets/launcher-application.png" alt="Nativer globaler Starter von Iris bei der Anwendungssuche mit Schnelltasten Alt+1 bis Alt+8"></td>
    <td width="50%"><img src=".github/assets/launcher-file.png" alt="Nativer globaler Starter von Iris bei der Suche in indizierten Dateien mit Live-Medienvorschau und Metadaten"></td>
  </tr>
  <tr>
    <td><b>Nativer globaler Starter — Anwendungen (`Alt+Leertaste`):</b> Startet installierte Apps sofort mit `Alt+1`–`Alt+8`-Schnelltasten, Tastaturnavigation und großer Symbolvorschau – komplett integriert ohne Plugins.</td>
    <td><b>Nativer globaler Starter — Sofortige Datei- &amp; Medienvorschau:</b> Durchsuchen Sie indizierte Dateien auf allen Laufwerken und prüfen Sie umfangreiche Video-, Bild- und Dokumentvorschauen inklusive Zeitstempeln und Dateigröße direkt inline.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/batch%20rename.png" alt="Dialog zur Stapelumbenennung in Iris mit Suchen &amp; Ersetzen, fortlaufendem Modus, Datums-/Zeitformaten, EXIF-Tokens und Live-Vorher/Nachher-Vorschau"></td>
    <td width="50%"><img src=".github/assets/%E6%94%B6%E8%97%8F%E5%88%86%E7%BB%84.png" alt="Startseite von Iris mit farblich angepassten Favoritengruppen und Laufwerkskarten"></td>
  </tr>
  <tr>
    <td><b>Erweiterte Stapelumbenennung (`F2`):</b> Wechseln Sie nahtlos zwischen Suchen &amp; Ersetzen und fortlaufender Nummerierung; fügen Sie ISO-8601-Daten oder Foto-EXIF-Tokens für Kamera/Objektiv/Auflösung mit Echtzeitvorschau ein.</td>
    <td><b>Farbige benutzerdefinierte Favoritengruppen:</b> Organisieren Sie Ordner auf der Startseite und in der Seitenleiste in Lesezeichengruppen im Chrome-Stil, inklusive eigener Ordnerfarben pro Gruppe und JSON-Import/-Export.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Detailansicht im dunklen Design von Iris mit Mehrfachauswahl-Statistik und scharfem Kontextmenü"></td>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Symbolansicht im hellen Design von Iris mit mattierter Mica-Seitenleiste und rechtem Vorschaubereich"></td>
  </tr>
  <tr>
    <td><b>Schnelles Kontextmenü &amp; Dunkles Design:</b> Schnellaktionsleiste für Ausschneiden/Kopieren/Stapelumbenennung/Löschen, beim Start zwischengespeicherte Windows-Einträge im Untermenü „Neu“ und eine Typ-/Größenzusammenfassung für Mehrfachauswahlen.</td>
    <td><b>Mattiertes helles Design &amp; Vorschaubereich:</b> Gestochen scharfe High-DPI-Miniaturansichten kombiniert mit einem anpassbaren Vorschaubereich (auch im geteilten Modus sichtbar), der vollständige Bildabmessungen und Zeitstempel anzeigt.</td>
  </tr>
</table>

### Interaktive Such- & Gestendemos

<p align="center"><b>Sofortige Datei- &amp; Indexsuche</b></p>
<p align="center"><img src=".github/assets/Search.gif" alt="Demo zu Sofortsuche, Filterung und Ergebnisnavigation in Iris"></p>

<p align="center"><b>Rechtsklick-Mausgesten &amp; visuelles HUD</b></p>
<p align="center"><img src=".github/assets/%E9%BC%A0%E6%A0%87%E6%89%8B%E5%8A%BF.gif" alt="Demo zu Rechtsklick-Mausgestenpfad und visuellem HUD-Aktionsindikator in Iris"></p>

**Browsing, Rahmenauswahl & Gesten**
- Drei Ansichten: Details (Inline-Ordnererweiterung, mehrspaltige Sortierung, umsortierbare Spalten, Verknüpfungsziele und einklappbare Gruppierung), Symbole (mit `Strg+Mausrad` bis 256 px skalierbar) und Spalten (anpassbare Breite). Jeder Ordner merkt sich sein eigenes Layout und seine Sortierreihenfolge.
- Explorer-kompatible Rahmenauswahl: Ziehen mit der linken Maustaste ab einem nicht ausgewählten Element startet sauber ein Auswahlrechteck, statt versehentlich das Element zu ziehen; Ziehen mit der rechten Maustaste führt bei aktivierter Option Mausgesten aus oder öffnet bei deaktivierten Mausgesten eine Rechtsklick-Rahmenauswahl.
- Einheitliche Seite **Einstellungen → Gesten**: Konfigurieren Sie **Mausgesten mit der rechten Maustaste** (mit visuellem HUD-Feedback und anpassbaren Aktionen wie Zurück, Vorwärts, Aufwärts, Aktualisieren oder dem direkten Sprung zu einem Favoritenordner) zusammen mit **Zwei-Finger-Wischgesten auf Präzisions-Touchpads** (mit Umschalter zur Richtungsumkehr).
- Vertikale angeheftete Tabs, gespeicherte Arbeitsbereiche, geteilte Seitenansicht (mit voller Unterstützung des Vorschaubereichs und Benachrichtigungen zum Ordnervergleich unten rechts), einklappbare Seitenleiste (`Strg+B`), `80%`–`150%` UI-Zoom und Befehlspalette (`Strg+Umschalt+P`).

**Nativer globaler Starter (`Alt+Leertaste`)**
- Direkt in Iris integriert und im animierten Einrichtungsassistenten vorgestellt. Jederzeit erreichbar, während Iris im Hintergrund im Infobereich läuft, mit konfigurierbaren Tastenkürzeln, Ergebnisquellen und Suchbereich unter **Einstellungen → Starter**.

**Suche, Pinyin & Shuangpin**
- Sofortsuche beim Tippen für den aktuellen Ordner, Unterordner oder Dieser PC, mit Unterstützung für unscharfe Suche (Fuzzy Matching), Inhaltssuche in PDF-/Office-Dateien sowie Filterung über `+` / `-` / `"exakte Phrase"` / Regex-ähnliche Abfragesyntax.
- Vollständige Dateinamen-Indizierung für chinesisches Pinyin und Initialen direkt ab Werk sowie wählbare Shuangpin-Layouts unter **Einstellungen → Suche → Pinyin-Eingabe**.

**Datei-Engine, Eigenschaften & Favoriten**
- Asynchrone Dateiwarteschlange pro Laufwerk mit Fortschrittskarten, Pause/Fortsetzen, Rückgängig/Wiederherstellen, Kopierüberprüfung, „In neuen Ordner verschieben“ und eigenen Eigenschaften (`Alt+Eingabe`) mit schneller Ordnergrößen-Aufschlüsselung und SHA-256-Prüfung.
- **Einstellungen → Favoriten**-Manager im Chrome-Stil zum Durchsuchen, Neuanordnen, Umbenennen, Zuweisen eigener Farben pro benutzererstellter Gruppe sowie Importieren/Exportieren von JSON-Sicherungen.

**Native Windows-Integration**
- Beim Start zwischengespeicherte Windows-Explorer-Kontextmenüeinträge unter **„Neu“**, erweiterte ISO-8601- sowie regionale kurze/lange Windows-Datums- und Zeitformate, optional **Größen immer in KB anzeigen**, isolierte Shell-Erweiterungen von Drittanbietern, vollständige Unterstützung für Sprachausgabe/NVDA über UI Automation und **9 Oberflächensprachen** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Installation & Portabler Modus

Laden Sie Iris unter [Releases](https://github.com/Nyapurasu/Iris/releases) herunter. Portable Builds und Installationsbuilds teilen exakt dieselben Funktionen und speichern die Konfiguration in `%APPDATA%\Iris` (Caches/Indizes/Plugins in `%LOCALAPPDATA%\Iris`):

- **Portable Einzeldatei** `iris-<version>.exe` (`iris-<version>-arm64.exe` für ARM64): überall ohne Installation ausführbar. Legen Sie eine leere `portable.txt` neben `iris.exe` ab, um alle Einstellungen, Indizes und Plugins in einem benachbarten `data\`-Ordner zu speichern.
- **Installationsprogramm** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` für ARM64): standardmäßig Installation pro Benutzer (keine UAC-Abfrage erforderlich) oder für alle Benutzer in `Program Files` mit Integration in Startmenü und Windows-Einstellungen › Apps.
- **In-App-Updates**: Release-Builds prüfen [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) und verifizieren jede heruntergeladene Binärdatei sowie jedes Changelog anhand des in Iris integrierten öffentlichen Minisign-Schlüssels (`update_sig.rs`).

<details>
<summary><b>Optionaler Hintergrund-Suchdienst</b></summary>

Unter **Einstellungen → Suche → Live-Updates** können Sie einen schlanken Windows-Dienst installieren (erfordert Administratorbestätigung), der ausschließlich die NTFS Master File Table und das USN Change Journal liest – niemals Dateiinhalte – und über denselben Schalter wieder deaktiviert und entfernt werden kann.

</details>

## Suchsyntax

Drücken Sie `Strg+F` (`Strg+Umschalt+F` für Unterordner, `Strg+K` für Dieser PC). Kombinieren Sie `+`, `-`, `"exakte Phrase"`, Regex-ähnliche Ausdrücke und Pinyin/Shuangpin direkt in der Suchanfrage mit Filtern:

| Filter | Beispiele | Bedeutung |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Kategorie: folder, document, image, audio, video, archive, code, executable |
| `ext:` oder `*.` | `ext:pdf;docx`, `*.png` | Dateierweiterung |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Größe (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Schlüsselwort für Änderungsdatum, relativer Bereich oder ISO-Datum |
| `file:` / `folder:` | `folder: photos` | Nur Dateien oder nur Ordner abgleichen |
| `folder\name` | `docs\report` | Namen innerhalb eines Ordners finden, der auf `docs` passt |
| `content:` | `content:"deadline"` | Textsuche in Dateien einschließlich PDF- und Office-Dateien (aktueller Ordner & Unterordner) |

## Integrations-API (JSON v1)

Starter, Dialog-Sprunghelfer und Automatisierungsskripte (ALTRun, Listary, AutoHotkey, PowerShell usw.) können geöffnete Bereiche/Auswahlen auslesen, zu Ordnern navigieren oder UI-Befehle über eine **rein lokale, nicht-destruktive** JSON-v1-Schnittstelle auslösen (dateiverändernde Befehle wie `delete`, `paste`, `copy_to_peer`, `undo` sind nicht zulässig). Vollständige Spezifikation: [docs/integration.md](docs/integration.md).

### Zwei Kanäle

1. **Befehlszeile (`iris.exe --api`)**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Fenster, Tabs, Bereiche und Auswahl auslesen ("selection":false für schnelles Abfragen nur des Speicherorts)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # JSON-Anfrage über "--api -" von stdin lesen
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Direkte CLI-Hilfsaufrufe: `iris.exe "D:\Folder"` und `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (IPC mit geringer Latenz für Tastenkürzel & Dialoghelfer)**:
   - Zielfensterklasse: `ArkeWindow` (das vorderste Fenster in der Z-Reihenfolge ist das zuletzt verwendete; Popups verwenden `ArkeWindow.Popup`).
   - Senden Sie `WM_COPYDATA` (`0x004A`, empfohlen über `SendMessageTimeoutW` + `SMTO_ABORTIFHUNG`) mit `wParam = caller_hwnd`, `dwData = 0x454B5241` (`"ARKE"`) und UTF-8-JSON-Bytes. Iris sendet synchron eine `WM_COPYDATA`-Antwort mit `dwData = 0x454B5241` zurück.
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

| `cmd` | Parameter | Verhalten |
| --- | --- | --- |
| `state` | `selection` (bool, Standard `true`) | Gibt Z-sortierte Fenster, Tabs, Bereiche, `location` (`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`) und `selection` zurück. |
| `open` | `path` (erforderlich), `new_tab` (bool), `select` (Namen) | Öffnet `path` (oder wählt die Datei im übergeordneten Ordner aus) und fokussiert das Fenster. |
| `run` | `id` (ID der Befehlspalette) | Führt einen zulässigen Befehl im aktiven Bereich aus und antwortet mit `{"v":1,"ok":true}`. |
| `commands` | *(keine)* | Listet lokalisierte `{ "id", "name" }`-Paare auf, die von `run` akzeptiert werden. |

## Plugin-System (API v1)

Iris aktiviert seinen isolierten **API v1**-Plugin-Host standardmäßig (**Einstellungen → Plugins**). Vollständige Protokollreferenz: [docs/plugins.md](docs/plugins.md) und SDK-Crate [crates/plugin-api](crates/plugin-api).

- **Zwei Sandbox-Laufzeiten**:
  - **Nativ (`runtime: "native"`)**: Statische `.exe` (`x86_64`/`aarch64`), eingeschlossen in einem Windows-**AppContainer** mit Job-Limits (128 MiB zugesicherter RAM, 20 % CPU, 5 s Ereignis-Zeitlimit). Kommuniziert über `iris_plugin_api::process` (`u32` Little-Endian längenpräfixierte stdin/stdout-Frames).
  - **WebAssembly (`runtime: "wasm"`)**: `wasm32-unknown-unknown`-`.wasm`-Modul (1 MiB Binärlimit, 8 MiB linearer Speicher, Fuel-überwachtes Wasmi). Exportiert `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` und importiert `arke.request`.
- **Paketierung & Sicherheit**: Legen Sie `plugin.json` und die Einstiegsdatei im Stammverzeichnis eines unverschlüsselten `.zip`-Archivs ab und installieren Sie es über **Einstellungen → Plugins → Installieren** (bereitgestellt unter `%LOCALAPPDATA%\Iris\plugins\<id>`). Angeforderte Berechtigungen (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export`-Transformationen, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) werden einmalig geprüft und über den SHA-256-Revisions-Hash verankert, inklusive Update- und Rollback-Unterstützung.

## Tastenkombinationen

<details>
<summary>Wichtige Tastenkombinationen (anpassbar unter Einstellungen → Tastenkombinationen)</summary>

| Taste | Aktion |
| --- | --- |
| `Alt+Leertaste` | Nativen globalen Starter öffnen |
| `Strg+T` | Zu Ordner wechseln (Omnibox: letzte Orte, offene Tabs, Pfade) |
| `Strg+Umschalt+P` | Befehlspalette (jeden Befehl nach Namen ausführen) |
| `Strg+N` / `Strg+W` / `Strg+Umschalt+T` | Neues Fenster / Tab oder Bereich schließen / Geschlossenen Tab erneut öffnen |
| `Strg+Umschalt+S` / `Strg+Umschalt+D` | Geteilte Ansicht: synchrones Durchsuchen / Ordner vergleichen |
| `Tab` / `Alt+C` / `Alt+M` | Geteilten Bereich wechseln / Auswahl in anderen Bereich kopieren / verschieben |
| `Strg+F` / `Strg+Umschalt+F` / `Strg+K` | Aktuellen Ordner / Unterordner / Dieser PC durchsuchen |
| `Leertaste` | Schnellansicht |
| `F2` | Umbenennen / Stapelumbenennung (bei Auswahl mehrerer Elemente) |
| `Alt+Eingabe` | Eigenschaften (mit Ordnergrößen-Aufschlüsselung & SHA-256) |
| `Strg+Umschalt+N` | Neuer Ordner |
| `Strg+Z` / `Strg+Y` | Dateioperationen rückgängig machen / wiederherstellen |
| `Strg+H` / `Strg+,` | Versteckte Elemente ein-/ausblenden / Einstellungen öffnen |

</details>

Die vollständige Liste finden Sie unter [docs/keyboard.md](docs/keyboard.md).

## Häufig gestellte Fragen (FAQ)

<details>
<summary><b>Betrifft AGPL-3.0 die private oder betriebliche Nutzung?</b></summary>

Nein. Verpflichtungen gelten nur, wenn Sie modifizierte Builds von Iris weiterverbreiten oder als Netzwerkdienst bereitstellen; die normale private oder interne betriebliche Nutzung ist mit keinerlei Weitergabeverpflichtungen verbunden.

</details>

<details>
<summary><b>Wie deinstalliere ich Iris vollständig?</b></summary>

Öffnen Sie **Einstellungen → Info → Iris von diesem PC entfernen** (oder führen Sie `iris.exe --uninstall` optional mit `--keep-settings` oder `--quiet` aus). Installierte Kopien können auch über Windows-Einstellungen › Apps entfernt werden.

</details>

<details>
<summary><b>Warum warnt Windows SmartScreen möglicherweise beim ersten Start?</b></summary>

Release-Binärdateien tragen noch kein kostenpflichtiges Authenticode-Zertifikat, sodass neu veröffentlichte ausführbare Dateien SmartScreen auslösen können, bis genügend Reputation aufgebaut ist. Jedes Asset enthält eine `.sha256`-Prüfsumme und eine `.minisig`-Signatur, die bei In-App-Updates überprüft wird, und Sie können direkt aus dem Quellcode kompilieren.

</details>

<details>
<summary><b>Wird es eine Linux- oder macOS-Version geben?</b></summary>

Noch nicht. Zwar ist `crates/core` weitgehend plattformunabhängig, aber der NTFS-Index, die Shell-Integration und die AppContainer-Plugin-Sandbox stützen sich auf Windows-APIs.

</details>

## Aus dem Quellcode kompilieren

Erfordert Windows 10 oder 11, Visual Studio (**Desktopentwicklung mit C++** + Windows SDK; setzen Sie bei Bedarf `GPUI_FXC_PATH` auf `fxc.exe`) und die in [rust-toolchain.toml](rust-toolchain.toml) festgelegte Rust-Version (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Release-Binärdatei mit voller LTO: `cargo build --locked --profile release -p iris-app --bin iris`
- Ohne Plugin-Host (nur Explorer + nativer Starter): `--no-default-features` anhängen
- Tests ausführen: `cargo nextest run --locked --workspace` (oder `cargo test --locked --workspace`)

| Crate | Zweck |
| --- | --- |
| `crates/core` | Plattformunabhängiges Auflisten, Sortieren, Filtern, Suchen, Pinyin, NTFS-Index-Engine |
| `crates/formats` | Parser für Office, Markdown, EXIF, PDF, Zeichenkodierung und Syntaxhervorhebung |
| `crates/app` | GPUI-Oberfläche, nativer globaler Starter, Plugin-Host-Laufzeit, Einstellungen, Windows-Ansichten |
| `crates/platform` | Betriebssystemschicht: Dateioperationen, Windows-Shell-Kontextmenüs, Laufwerke, schneller Papierkorb |
| `crates/ui` | Designsystem & GPUI-Komponenten (Designs, Symbole, Animationen, Eingabefelder, Popups) |
| `crates/indexd` | Optionaler Windows-Hintergrunddienst zum Lesen der NTFS MFT & des USN Change Journals |
| `crates/plugin-api` | Gemeinsame API-v1-Typen & Hilfsfunktionen für den Subprozess-Transport (`iris-plugin-api`) |
| `crates/remote` | Unterstützung für Netzwerkfreigaben, SFTP und WebDAV |
| `crates/notes` | Changeset- & Changelog-Parser für „Was ist neu“ und `xtask` |
| `tools/xtask` | Release-Paketierung, Lizenzgenerierung, Minisign-Signierung und `app.yml`-i18n-Werkzeuge |

## Datenschutz, Danksagungen & Lizenz

Iris sendet **keine Telemetrie**. Netzwerkverbindungen entstehen ausschließlich beim Öffnen Ihrer konfigurierten Netzwerk-/SFTP-/WebDAV-Speicherorte oder beim Prüfen auf GitHub-Releases (stündlich, sofern aktiviert, oder über Ihre optionale benutzerdefinierte Mirror-/Proxy-Route unter **Einstellungen → Info → Updates**, streng abgesichert durch Minisign-Signaturprüfung).

**Danksagungen**: Basiert auf und bedankt sich bei [Arke](https://github.com/Koimsurai/Arke).

**Lizenz**: **[AGPL-3.0](LICENSE)**. Hinweise von Drittanbietern und Crate-Lizenzen finden Sie in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) und [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
