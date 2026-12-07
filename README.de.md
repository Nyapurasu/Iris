<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris-Logo"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>Der Windows-Datei-Explorer, der nicht einfriert.</b><br>
GPU-gerendert in Rust, mit nativem globalem Starter, isolierten Sandbox-Plugins und schnellen lokalen APIs — in einer einzigen kompakten ausführbaren Datei.</p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Aktuelle Version"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 und 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <b>Deutsch</b> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/preview.png" alt="Iris zeigt einen Ordner mit geöffnetem Vorschaubereich"></p>

## Warum Iris

**Friert niemals ein.** Das Auflisten, Sortieren, Erzeugen von Miniaturansichten, Berechnen von Ordnergrößen, Suchen sowie sämtliche Dateioperationen laufen außerhalb des UI-Threads. Weder eine nicht erreichbare Netzwerkfreigabe noch ein Ordner mit 100.000 Dateien hält Sie vom Scrollen, Tippen oder Tab-Wechseln ab.

**Findet alles sofort.** Iris führt einen Dateinamenindex Ihrer Laufwerke mit Unterstützung für chinesisches Pinyin und Shuangpin. Mit dem optionalen Hintergrund-Suchdienst liest Iris direkt die NTFS Master File Table – und indiziert Millionen von Dateien in wenigen Sekunden – und verfolgt das Änderungsjournal, sodass der Index schon beim Start aktuell ist.

**Nativer integrierter globaler Starter (`Alt+Leertaste`).** Direkt in Iris integriert, ganz ohne externes Tool oder Plugin. Rufen Sie ihn überall auf – auch wenn Iris im Hintergrund im Infobereich bleibt –, um Apps, indizierte Dateien und Windows-Tools zu durchsuchen.

**Dateioperationen lassen Sie nicht warten.** Das Verschieben eines Ordners mit 20.000 Dateien in den Papierkorb dauert 0,2 Sekunden statt 47 Sekunden im Windows-Explorer, wobei die Wiederherstellung weiterhin identisch funktioniert. Kopier- und Verschiebevorgänge zeigen den Fortschritt an, werden pro Laufwerk in Warteschlangen eingereiht und lassen sich pausieren sowie rückgängig machen.

**Komfortabel bei vielen Ordnern.** Tabs befinden sich in einer vertikalen Seitenleiste, können angeheftet und in Arbeitsbereichen gespeichert werden. Teilen Sie jeden Tab nebeneinander auf – der Vorschaubereich bleibt weiterhin verfügbar – und vergleichen Sie Ordner übersichtlich über Benachrichtigungen unten rechts.

**Lässt Ihr System in Ruhe.** Keine Telemetrie. Abgesehen vom optionalen Suchdienst greift Iris nur dann auf die Registrierung zu, wenn Sie „Ordner in Iris öffnen“ aktivieren (beschränkt auf `HKEY_CURRENT_USER\Software\Classes` und beim Deaktivieren automatisch zurückgesetzt). Kontextmenü-Shell-Erweiterungen von Drittanbietern laufen in einem separaten Prozess, sodass fehlerhafte Erweiterungen Iris nicht zum Absturz bringen können.

Wenn Ihnen Iris weiterhilft, hilft ein ⭐ auf GitHub anderen dabei, das Projekt zu finden.

## Funktionen

<table>
  <tr>
    <td width="50%"><img src=".github/assets/split-view.png" alt="Ein in zwei Bereiche geteilter Tab, links Details und rechts Symbole"></td>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Das Kontextmenü von Iris"></td>
  </tr>
  <tr>
    <td>Teilen Sie jeden Tab nebeneinander, um zwei Speicherorte gleichzeitig zu durchsuchen – mit voller Unterstützung des Vorschaubereichs und Benachrichtigungen für Ordnervergleiche unten rechts.</td>
    <td>Das schnelle native Kontextmenü von Iris mit beim Start zwischengespeicherten Windows-Einträgen im Untermenü „Neu“; das vollständige Windows-Shell-Menü ist stets nur einen Klick entfernt.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/quick-look.png" alt="Schnellansicht einer Markdown-Datei"></td>
    <td width="50%"><img src=".github/assets/properties.png" alt="Das Ordner-Eigenschaftenfenster von Iris"></td>
  </tr>
  <tr>
    <td>Die Schnellansicht (Leertaste) rendert Markdown im GitHub-Stil, Bilder, PDFs, Office-Dateien und Code mit Syntaxhervorhebung.</td>
    <td>Eigenes Eigenschaftenfenster (Alt+Eingabe) mit Aufschlüsselung der Ordnergröße, SHA-256-Prüfsummen und Aufhebung der Zonensperre.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Symbolansicht im hellen Design"></td>
    <td width="50%"><img src=".github/assets/themes.png" alt="Design- und Akzenteinstellungen"></td>
  </tr>
  <tr>
    <td>Ansichten „Details“, „Symbole“ und „Spalten“ – die meisten Dateitypen werden direkt im anpassbaren Vorschaubereich angezeigt.</td>
    <td>Designs „Hell“, „Dunkel“ und „Gedimmt“ mit anpassbaren Akzentfarben, transluzenten Hintergrundmaterialien, Hintergrundtönung oder Hintergrundbildern.</td>
  </tr>
</table>

**Navigation & Gesten**
- Drei Ansichten: Details (mit Inline-Ordnererweiterung, mehrspaltiger Sortierung, umsortierbaren Spalten, Verknüpfungszielen und einklappbarer Gruppierung), Symbole (mit `Strg+Mausrad` bis 256 px skalierbar) und Spalten (mit anpassbarer Breite). Jeder Ordner merkt sich sein eigenes Layout und seine eigene Sortierung.
- Explorer-kompatible Rahmenauswahl: Ziehen mit der linken Maustaste auf einem nicht ausgewählten Element startet sauber ein Auswahlrechteck, ohne versehentlich einen Datei-Drag zu beginnen; Ziehen mit der rechten Maustaste unterstützt bei aktivierter Option visuelle Mausgesten oder andernfalls die Rahmenauswahl.
- Einheitliche Seite **Einstellungen → Gesten** zur Konfiguration sowohl von **Mausgesten mit der rechten Maustaste** (mit Live-Gesten-HUD und anpassbaren Aktionen einschließlich direktem Sprung zu bestimmten Ordnern) als auch von **Zwei-Finger-Wischgesten auf Präzisions-Touchpads** (mit optionaler Umkehrung der Wischrichtung).
- Vertikale angeheftete Tabs, gespeicherte Arbeitsbereiche, geteilte Ansicht (inklusive Vorschaubereich und Toast-Benachrichtigungen für Vergleiche) sowie Drag-and-drop auf Tabs, Favoriten oder Pfadleisten-Segmente.
- Einklappbare Seitenleiste (`Strg+B`) mit optionalem Aufklappen beim Darüberfahren, anpassbarem UI-Zoom (`80%`–`150%`) und einer Befehlspalette (`Strg+Umschalt+P`) mit anpassbaren Tastenkombinationen.

**Nativer globaler Starter (`Alt+Leertaste`)**
- Direkt in Iris integriert (kein Plugin erforderlich) und im animierten Einrichtungsassistenten beim ersten Start vorgestellt.
- Durchsucht installierte Anwendungen, indizierte Dateien/Ordner und Windows-Systemtools. Konfigurieren Sie das globale Tastenkürzel, die Ergebnisquellen und das Anzeigeverhalten unter **Einstellungen → Starter**.

**Vorschau & Schnellansicht**
- Größenveränderbarer Vorschaubereich (bleibt auch in der geteilten Ansicht erhalten) und Schnellansicht (`Leertaste`) für Bilder (einschließlich SVG), PDFs, Word-/Excel-/PowerPoint-Dokumente, Text & Code mit Syntaxhervorhebung, Markdown, Archive, `.gz`-Dateien und Ordner. Unterstützt optionale externe Vorschauprogramme wie QuickLook.

**Suche & Pinyin / Shuangpin**
- Sofortsuche beim Tippen für den aktuellen Ordner, Unterordner oder Dieser PC, mit Unterstützung für unscharfe Suche (Fuzzy Matching), Inhaltssuche (einschließlich Text in PDF- und Office-Dokumenten) sowie Abfragesyntax mit `+` / `-` / `"exakte Phrase"` / Regex-ähnlichen Ausdrücken.
- Vollständige Dateinamen-Indizierung für chinesisches Pinyin und Initialen direkt ab Werk sowie wählbare Shuangpin-Layouts unter **Einstellungen → Suche → Pinyin-Eingabe**.

**Stapelumbenennung & Dateioperationen**
- Die integrierte **Stapelumbenennung** unterstützt Suchen/Ersetzen von Text, reine fortlaufende Nummerierung unabhängig von den ursprünglichen Dateinamen sowie wählbare Datums-/Zeit- und EXIF-Foto-Metadaten-Tokens.
- Pro Laufwerk eingereihte Datei-Engine mit Fortschrittsanzeige, Pause/Fortsetzen, Rückgängig/Wiederherstellen, Kopierüberprüfung, optionaler Übergabe an externe Kopierprogramme (z. B. TeraCopy), „In neuen Ordner verschieben“ und Rechtsklick-Ziehmenüs für Verschieben/Kopieren/Verknüpfung erstellen.
- Integrierte Eigenschaften (`Alt+Eingabe`) berechnen Größen ganzer Laufwerke in Sekunden aus dem Index oder der NTFS MFT, ermitteln SHA-256-Prüfsummen und heben die Blockierung heruntergeladener Dateien auf.

**Favoritenverwaltung im Chrome-Stil**
- **Einstellungen → Favoriten** bietet ein Lesezeichenmanager-Layout, mit dem Sie alle Favoriten durchsuchen, Elemente zwischen Kacheln, angehefteter Liste und benutzerdefinierten Gruppen verschieben, Elemente neu anordnen/umbenennen, benutzerdefinierten Gruppen eigene Ordnerfarben zuweisen und JSON-Sicherungen importieren/exportieren können.

**Speicherorte, Archive & Windows-Integration**
- Netzwerkfreigaben (zwischengespeicherte Offline-Ansicht bei Nichterreichbarkeit, Auflistung von `\\server`-Freigaben), experimentelles SFTP & WebDAV mit benutzerdefinierten Aliasen, OneDrive-/Cloud-Synchronisierungsabzeichen ohne erzwungenes Herunterladen von Platzhaltern sowie USB-MTP-Geräte unter Dieser PC.
- Archivvorschau und -entpacken für `.zip`, `.7z` (einschließlich verschlüsselter Archive), `.tar` (`.gz`, `.xz`, `.bz2`, `.zst`) und `.rar` sowie Erstellung von `.zip`-Archiven.
- Beim Start zwischengespeicherte Windows-Explorer-Kontextmenüeinträge unter **„Neu“**, erweitertes ISO-8601- sowie regionale kurze/lange Windows-Datums- und Zeitformate, optional **Größen immer in KB anzeigen**, isolierte Shell-Erweiterungen von Drittanbietern, vollständige UI-Automation-Screenreader-Unterstützung (Sprachausgabe/NVDA) und **9 Oberflächensprachen** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Leistung

<p align="center"><img src=".github/assets/responsive.gif" alt="Iris öffnet einen Ordner mit 100.000 Dateien und scrollt, sortiert und filtert sofort"></p>

<p align="center"><img src=".github/assets/search-compare.gif" alt="Suche auf C:\ im Windows-Explorer, in Files und in Iris bei 3-facher Geschwindigkeit"></p>

<p align="center"><img src=".github/assets/delete-compare.gif" alt="20.000 Dateien (2,48 GB) in 0,2 s in Iris in den Papierkorb verschieben vs. 47,3 s im Windows-Explorer"></p>

| | Iris (Arke-Engine) | Vergleichswert |
| --- | --- | --- |
| Vollständigen Laufwerksindex (~4 Mio. Dateien) von Grund auf erstellen | ~10 s, ~130 MB RAM im Ruhezustand | Everything 1.4.1: 21 s, ~400 MB |
| Beliebige Datei auf `C:\` finden | Ergebnisse erscheinen bereits beim Tippen | Files 4.3: ~26 s · Windows-Explorer: kein Ergebnis nach 30 s\* |
| Ordner mit 100.000 Dateien öffnen | ~0,7 s, 128 MB | File Pilot 0.8.5: 1,0–1,4 s, 563 MB · Windows-Explorer: 2–3 s |
| 20.000 Dateien (2,48 GB) in den Papierkorb verschieben | 0,2 s | Windows-Explorer: 47,3 s |

\* Die Zieldatei lag außerhalb der von der Windows-Suche indizierten Ordner; innerhalb indizierter Pfade ist der Explorer schneller.

<details>
<summary>Messmethodik (Upstream-Benchmark der Arke-Engine)</summary>

Getestet auf Intel i9-13900, 64 GB RAM, Samsung 990 PRO NVMe, Windows 11 (Build 26200) mit aktivem Echtzeit-Virenschutz und aufgewärmtem Dateisystem-Cache. Führen Sie `iris.exe --bench index` auf Ihrem eigenen System aus, um die Indexgeschwindigkeit lokal zu messen. Die Zeitmessungen werden in `%LOCALAPPDATA%\Iris\iris.log` gespeichert.

</details>

## Installation & Portabler Modus

Laden Sie Iris unter [Releases](https://github.com/Nyapurasu/Iris/releases) herunter. Sowohl die portable Version als auch das Installationsprogramm enthalten dieselbe Iris-Binärdatei und speichern Einstellungen in `%APPDATA%\Iris` (Caches/Indizes/Plugins in `%LOCALAPPDATA%\Iris`):

- **Portable Einzeldatei** `iris-<version>.exe` (`iris-<version>-arm64.exe` für ARM64): überall ohne Installation ausführbar. Wenn Sie eine leere Datei `portable.txt` neben `iris.exe` anlegen, wechselt Iris in den strikten portablen Modus und speichert alle Daten im benachbarten Ordner `data\`.
- **Installationsprogramm** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` für ARM64): standardmäßig pro Benutzer installiert (ohne Admin-Abfrage) oder für alle Benutzer in `Program Files`, inklusive Startmenü-Verknüpfungen und Deinstallation über Windows-Einstellungen › Apps.
- **Updates direkt in der App**: Release-Builds prüfen [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) und verifizieren jede heruntergeladene ausführbare Datei sowie jedes Changelog anhand des in Iris integrierten öffentlichen Minisign-Schlüssels (`update_sig.rs`).

<details>
<summary><b>Optionaler Hintergrund-Suchdienst</b></summary>

Unter **Einstellungen → Suche → Live-Updates** können Sie einen schlanken Windows-Dienst installieren (erfordert UAC-Zustimmung), der ausschließlich die NTFS Master File Table und das USN Change Journal liest – niemals Dateiinhalte – und über denselben Schalter sauber wieder entfernt werden kann.

</details>

## Suchsyntax

Drücken Sie `Strg+F` (`Strg+Umschalt+F` für Unterordner, `Strg+K` für Dieser PC). Zusätzlich zu `+`, `-`, `"exakte Phrase"`, Regex-ähnlichen Regeln und chinesischem Pinyin/Shuangpin lassen sich Filter direkt in der Suchanfrage kombinieren:

| Filter | Beispiele | Bedeutung |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Kategorie: folder, document, image, audio, video, archive, code, executable |
| `ext:` oder `*.` | `ext:pdf;docx`, `*.png` | Dateierweiterung |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Größe (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Schlüsselwort für Änderungsdatum, relativer Zeitraum oder ISO-Datum |
| `file:` / `folder:` | `folder: photos` | Nur Dateien oder nur Ordner abgleichen |
| `folder\name` | `docs\report` | Namen innerhalb eines Ordners finden, der auf `docs` passt |
| `content:` | `content:"deadline"` | Textsuche in Dateien einschließlich PDF- und Office-Dateien (aktueller Ordner & Unterordner) |

## Integrations-API (JSON v1)

Starter, Dialog-Sprunghelfer und Automatisierungsskripte (ALTRun, Listary, AutoHotkey, PowerShell usw.) können geöffnete Bereiche/Auswahlen auslesen, zu Ordnern navigieren oder UI-Befehle über eine **rein lokale, nicht-destruktive** JSON-v1-Schnittstelle auslösen (dateiverändernde Befehle wie `delete`, `paste`, `move_to_peer`, `undo` sind nicht zulässig). Vollständige Spezifikation: [docs/integration.md](docs/integration.md).

### Zwei Kanäle

1. **Befehlszeile (`iris.exe --api`)**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Fenster, Tabs, Bereiche und Auswahl auslesen ("selection":false für schnelle Abfrage nur des Speicherorts)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # JSON-Anfrage über "--api -" von stdin lesen
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Direkte Hilfsaufrufe: `iris.exe "D:\Folder"` und `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (Schnelle IPC für Tastenkürzel & Dialoghelfer)**:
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
| `state` | `selection` (bool, Standard `true`) | Gibt nach Z-Reihenfolge sortierte Fenster, Tabs, Bereiche, `location` (`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`) und `selection` zurück. |
| `open` | `path` (erforderlich), `new_tab` (bool), `select` (Namen) | Öffnet `path` (oder wählt die Datei im übergeordneten Ordner aus) und fokussiert das Fenster. |
| `run` | `id` (ID aus der Befehlspalette) | Führt einen zulässigen Befehl im aktiven Bereich aus und antwortet mit `{"v":1,"ok":true}`. |
| `commands` | *(keine)* | Listet lokalisierte `{ "id", "name" }`-Paare auf, die von `run` akzeptiert werden. |

## Plugin-System (API v1)

Iris aktiviert seinen isolierten **API v1**-Plugin-Host standardmäßig (**Einstellungen → Plugins**). Vollständige Protokollreferenz: [docs/plugins.md](docs/plugins.md) und SDK-Crate [crates/plugin-api](crates/plugin-api).

- **Zwei Sandbox-Laufzeiten**:
  - **Nativ (`runtime: "native"`)**: Statische `.exe` (`x86_64`/`aarch64`), eingeschlossen in einem Windows-**AppContainer** mit Job-Limits (128 MiB zugesicherter RAM, 20 % CPU, 5 s Ereignis-Zeitlimit). Kommuniziert über `iris_plugin_api::process` (`u32` Little-Endian längenpräfixierte stdin/stdout-Frames).
  - **WebAssembly (`runtime: "wasm"`)**: `wasm32-unknown-unknown`-`.wasm`-Modul (max. 1 MiB Binärgröße, 8 MiB linearer Speicher, Fuel-überwachtes Wasmi). Exportiert `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` und importiert `arke.request`.
- **Paketierung & Sicherheit**: Packen Sie `plugin.json` + Einstiegsdatei in das Stammverzeichnis einer unverschlüsselten `.zip`-Datei und installieren Sie diese über **Einstellungen → Plugins → Installieren** (wird nach `%LOCALAPPDATA%\Iris\plugins\<id>` kopiert). Berechtigungen (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export`-Transformationen, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) werden per SHA-256-Revisions-Hash freigegeben, mit Unterstützung für Updates und Rollbacks.
- **Entwicklerbeispiele (`examples/`)**: [examples/batch-rename](examples/batch-rename/README.md) (Wasm-Formular mit Live-Vorschau) und [examples/launcher](examples/launcher/README.md) (natives AppContainer-Starter-SDK-Beispiel – für den Alltag enthält Iris bereits einen integrierten nativen Starter und die Stapelumbenennung).

## Tastenkombinationen

<details>
<summary>Wichtige Tastenkombinationen (anpassbar unter Einstellungen → Tastenkombinationen)</summary>

| Taste | Aktion |
| --- | --- |
| `Alt+Leertaste` | Integrierten nativen globalen Starter öffnen |
| `Strg+T` | Zu Ordner wechseln (Omnibox: letzte Orte, offene Tabs, Pfade) |
| `Strg+Umschalt+P` | Befehlspalette (jeden Befehl nach Namen ausführen) |
| `Strg+N` / `Strg+W` / `Strg+Umschalt+T` | Neues Fenster / Tab oder Bereich schließen / Geschlossenen Tab erneut öffnen |
| `Strg+Umschalt+S` / `Strg+Umschalt+D` | Geteilte Ansicht: Synchrones Durchsuchen / Ordner vergleichen |
| `Tab` / `Alt+C` / `Alt+M` | Geteilten Bereich wechseln / Auswahl in anderen Bereich kopieren / verschieben |
| `Strg+F` / `Strg+Umschalt+F` / `Strg+K` | Aktuellen Ordner / Unterordner / Dieser PC durchsuchen |
| `Leertaste` | Schnellansicht |
| `F2` | Umbenennen / Stapelumbenennung (bei Auswahl mehrerer Elemente) |
| `Alt+Eingabe` | Eigenschaften (mit Größenaufschlüsselung & SHA-256) |
| `Strg+Umschalt+N` | Neuer Ordner |
| `Strg+Z` / `Strg+Y` | Dateioperationen rückgängig machen / wiederherstellen |
| `Strg+H` / `Strg+,` | Versteckte Elemente ein-/ausblenden / Einstellungen öffnen |

</details>

Die vollständige Liste finden Sie unter [docs/keyboard.md](docs/keyboard.md).

## Häufig gestellte Fragen (FAQ)

<details>
<summary><b>Betrifft AGPL-3.0 die private oder betriebliche Nutzung?</b></summary>

Nein. Verpflichtungen entstehen nur, wenn Sie modifizierte Builds von Iris weiterverbreiten oder als Netzwerkdienst bereitstellen; die normale private oder interne betriebliche Nutzung ist mit keinerlei Weitergabepflichten verbunden.

</details>

<details>
<summary><b>Wie deinstalliere ich Iris vollständig?</b></summary>

Öffnen Sie **Einstellungen → Info → Iris von diesem PC entfernen** (oder führen Sie `iris.exe --uninstall` optional mit `--keep-settings` oder `--quiet` aus). Installierte Versionen lassen sich auch über Windows-Einstellungen › Apps deinstallieren.

</details>

<details>
<summary><b>Warum warnt Windows SmartScreen möglicherweise beim ersten Start?</b></summary>

Release-Binärdateien werden derzeit von der Community ohne kostenpflichtiges Authenticode-Zertifikat erstellt, sodass neue Versionen SmartScreen auslösen können, bis sich genügend Reputation aufgebaut hat. Jedes Release-Asset enthält eine `.sha256`-Prüfsumme und eine `.minisig`-Signatur, die bei In-App-Updates überprüft wird; außerdem können Sie direkt aus dem Quellcode kompilieren.

</details>

<details>
<summary><b>Wird es eine Linux- oder macOS-Version geben?</b></summary>

Noch nicht. Zwar ist `crates/core` weitgehend plattformunabhängig, aber der schnelle NTFS-Index, der MFT-Dienst, die Shell-Integration und die AppContainer-Plugin-Sandbox stützen sich stark auf Windows-APIs.

</details>

## Aus dem Quellcode kompilieren

Erfordert Windows 10 oder 11, Visual Studio (**Desktopentwicklung mit C++** + Windows SDK; setzen Sie bei Bedarf `GPUI_FXC_PATH` auf `fxc.exe`) sowie die in [rust-toolchain.toml](rust-toolchain.toml) festgelegte Rust-Version (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Distributions-Binärdatei mit voller LTO: `cargo build --locked --profile release -p iris-app --bin iris`
- Ohne Plugin-Host (nur Explorer + nativer Starter): `--no-default-features` anhängen
- Tests ausführen: `cargo nextest run --locked --workspace` (oder `cargo test --locked --workspace`)

| Crate | Zweck |
| --- | --- |
| `crates/core` | Plattformunabhängiges Auflisten, Sortieren, Filtern, Suchen, Pinyin, NTFS-Index-Engine |
| `crates/formats` | Parser für Office, Markdown, EXIF, PDF, Zeichenkodierung und Syntaxhervorhebung |
| `crates/app` | GPUI-Oberfläche, integrierter globaler Starter, Plugin-Host-Laufzeit, Einstellungen, Windows-Ansichten |
| `crates/platform` | Betriebssystemschicht: Dateioperationen, Windows-Shell-Kontextmenüs, Laufwerke, schneller Papierkorb |
| `crates/ui` | Designsystem & GPUI-Komponenten (Designs, Symbole, Animationen, Eingabefelder, Popups) |
| `crates/indexd` | Optionaler Windows-Hintergrunddienst zum Lesen der NTFS MFT & des USN Change Journals |
| `crates/plugin-api` | Gemeinsame API-v1-Typen & Hilfsfunktionen für den Subprozess-Transport (`iris-plugin-api`) |
| `crates/remote` | Unterstützung für Netzwerkfreigaben, SFTP und WebDAV |
| `crates/notes` | Changeset- & Changelog-Parser für „Was ist neu“ und `xtask` |
| `tools/xtask` | Release-Paketierung, Lizenzgenerierung, Minisign-Signierung und `app.yml`-i18n-Werkzeuge |

## Datenschutz, Danksagungen & Lizenz

Iris sendet **keine Telemetrie**. Netzwerkverbindungen entstehen ausschließlich beim Öffnen Ihrer konfigurierten Netzwerk-/SFTP-/WebDAV-Speicherorte oder beim Prüfen auf GitHub-Releases (stündlich, sofern aktiviert, oder über Ihren optionalen benutzerdefinierten Mirror/Proxy unter **Einstellungen → Info → Updates**, streng abgesichert durch Minisign-Signaturprüfung).

**Danksagungen**: Basiert auf [Koimsurai/Arke](https://github.com/Koimsurai/Arke), [Nyapurasu/Arke-Plugin-Host](https://github.com/Nyapurasu/Arke-Plugin-Host/tree/source/upstream-main) sowie dem [Arke-Launcher-Branch](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71) und wird von Zeds [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) angetrieben.

**Lizenz**: **[AGPL-3.0](LICENSE)**. Zuordnungen und Crate-Lizenzen finden Sie in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) und [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
