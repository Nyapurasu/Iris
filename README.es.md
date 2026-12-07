<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Logotipo de Iris"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>El explorador de archivos de Windows que nunca se congela.</b><br>
Dibujado en GPU con Rust, con un lanzador global nativo, plugins aislados en sandbox y APIs locales rápidas, todo en un ejecutable compacto.</p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Última versión"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 y 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <b>Español</b> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/preview.png" alt="Iris mostrando una carpeta con el panel de vista previa abierto"></p>

## Por qué Iris

**Nunca se congela.** El listado, la ordenación, las miniaturas, el tamaño de las carpetas, la búsqueda y las operaciones con archivos se ejecutan fuera del hilo de la interfaz. Ni un recurso compartido de red caído ni una carpeta con 100 000 archivos te impedirán desplazarte, escribir o cambiar de pestaña.

**Encuentra todo al instante.** Iris mantiene un índice de nombres de archivo de tus unidades con compatibilidad para Pinyin y Shuangpin en chino. Con su servicio de búsqueda en segundo plano opcional, lee directamente la Master File Table (MFT) de NTFS —indexando millones de archivos en segundos— y sigue el diario de cambios para que el índice se mantenga actualizado al iniciar.

**Lanzador global nativo integrado (`Alt+Space`).** Integrado directamente en Iris sin necesidad de herramientas externas ni plugins. Invócalo desde cualquier lugar —incluso cuando Iris permanece en segundo plano en la bandeja del sistema— para buscar aplicaciones, archivos indexados y herramientas de Windows.

**Las operaciones con archivos no te hacen esperar.** Mover una carpeta de 20 000 archivos a la Papelera de reciclaje tarda 0,2 segundos en lugar de 47 en el Explorador de archivos, manteniendo intacta la función de restauración. Las copias y los traslados muestran el progreso, se ponen en cola por disco, permiten pausarse y se pueden deshacer.

**Cómodo al trabajar con muchas carpetas.** Las pestañas viven en una barra lateral vertical, se pueden fijar y se guardan en espacios de trabajo. Divide cualquier pestaña lado a lado conservando el panel de Vista previa y compara carpetas de forma clara mediante notificaciones emergentes en la esquina inferior derecha.

**Deja tu sistema tranquilo.** Sin telemetría. Aparte del servicio de búsqueda opcional, Iris solo modifica el registro si activas «Abrir carpetas en Iris» (limitado a `HKEY_CURRENT_USER\Software\Classes` y revertido automáticamente al desactivarlo). Las extensiones de menú contextual de terceros se ejecutan en un proceso independiente para que las defectuosas no puedan bloquear Iris.

Si Iris te resulta útil, una ⭐ en GitHub ayuda a que otras personas lo descubran.

## Características

<table>
  <tr>
    <td width="50%"><img src=".github/assets/split-view.png" alt="Una pestaña dividida en dos paneles, Detalles a la izquierda e Iconos a la derecha"></td>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="El menú contextual de Iris"></td>
  </tr>
  <tr>
    <td>Divide cualquier pestaña lado a lado para explorar dos ubicaciones a la vez, con compatibilidad completa del panel de Vista previa y notificaciones de comparación de carpetas en la esquina inferior derecha.</td>
    <td>El rápido menú contextual nativo de Iris con los elementos del submenú «Nuevo» de Windows almacenados en caché al iniciar; el menú completo de Windows está siempre a un clic de distancia.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/quick-look.png" alt="Vista rápida mostrando un archivo Markdown"></td>
    <td width="50%"><img src=".github/assets/properties.png" alt="Ventana de Propiedades de carpeta de Iris"></td>
  </tr>
  <tr>
    <td>Vista rápida (Space) renderiza Markdown al estilo de GitHub, imágenes, PDF, documentos de Office y código con resaltado de sintaxis.</td>
    <td>Ventana personalizada de Propiedades (Alt+Enter) que muestra el desglose de espacio de la carpeta, sumas de verificación SHA-256 y desbloqueo de Zona.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Vista de Iconos en el tema claro"></td>
    <td width="50%"><img src=".github/assets/themes.png" alt="Ajustes de tema y color de énfasis"></td>
  </tr>
  <tr>
    <td>Vistas de Detalles, Iconos y Columnas; la mayoría de los tipos de archivo se previsualizan directamente dentro del panel de Vista previa ajustable.</td>
    <td>Temas Claro, Oscuro y Atenuado con colores de énfasis personalizables, materiales de fondo translúcidos, tinte de fondo o imágenes de fondo.</td>
  </tr>
</table>

**Navegación y gestos**
- Tres vistas: Detalles (con expansión de carpetas en línea, ordenación por múltiples columnas, reordenación de columnas, destinos de enlaces y agrupación plegable), Iconos (escalable hasta 256 px con `Ctrl+Wheel`) y Columnas (con anchos ajustables). Cada carpeta recuerda su propio diseño y orden.
- Selección por marco compatible con el Explorador: arrastrar con el botón izquierdo sobre un elemento no seleccionado inicia limpiamente un cuadro de selección sin activar accidentalmente el arrastre de archivos; arrastrar con el botón derecho admite gestos visuales de ratón cuando están activados o selección por marco cuando los gestos están desactivados.
- Página unificada **Configuración → Gestos** para configurar tanto los **gestos con el botón derecho del ratón** (con un HUD de gestos en vivo y acciones personalizables, incluido saltar a carpetas específicas) como los **deslizamientos con dos dedos en paneles táctiles de precisión** (con inversión opcional de la dirección de deslizamiento).
- Pestañas verticales fijadas, espacios de trabajo guardados, vista dividida (incluido el panel de Vista previa y notificaciones para comparaciones) y arrastrar y soltar sobre pestañas, favoritos o segmentos de la barra de ruta.
- Barra lateral plegable (`Ctrl+B`) con cajón opcional que se expande al pasar el cursor, zoom de interfaz ajustable (`80%`–`150%`) y paleta de comandos (`Ctrl+Shift+P`) con atajos personalizables.

**Lanzador global nativo (`Alt+Space`)**
- Integrado directamente en Iris (no requiere plugin) y presentado en la guía animada de configuración inicial.
- Busca aplicaciones instaladas, archivos/carpetas indexados y herramientas del sistema de Windows. Configura el atajo global, las fuentes de resultados y el comportamiento de visualización en **Configuración → Lanzador**.

**Vista previa y Vista rápida**
- Panel de Vista previa redimensionable (conservado en la vista dividida) y Vista rápida (`Space`) compatibles con imágenes (incluido SVG), PDF, documentos de Word/Excel/PowerPoint, texto y código con resaltado de sintaxis, Markdown, archivos comprimidos, archivos `.gz` y carpetas. Admite visores externos opcionales como QuickLook.

**Búsqueda y Pinyin / Shuangpin**
- Búsqueda instantánea al escribir limitada a la carpeta actual, subcarpetas o Este equipo, compatible con coincidencia aproximada, búsqueda de contenido (incluido texto dentro de archivos PDF y de Office) y sintaxis de consulta con `+` / `-` / `"frase exacta"` / expresiones regulares.
- Indexación completa de nombres de archivo en Pinyin chino e iniciales integrada de serie, además de distribuciones Shuangpin seleccionables en **Configuración → Búsqueda → Entrada Pinyin**.

**Renombrado por lotes y operaciones con archivos**
- El **Renombrado por lotes** integrado admite búsqueda/reemplazo de texto, numeración secuencial pura independiente de los nombres originales y tokens seleccionables de fecha/hora y metadatos EXIF de fotos.
- Motor de archivos en cola por disco con indicador de progreso, pausa/reanudación, deshacer/rehacer, verificación de copias, transferencia opcional a copiadores externos (p. ej., TeraCopy), «Mover a nueva carpeta» y menús de mover/copiar/crear acceso directo al arrastrar con el botón derecho.
- **Propiedades** integrado (`Alt+Enter`) calcula el tamaño de unidades completas en segundos a partir del índice o la MFT de NTFS, calcula hashes SHA-256 y desbloquea archivos descargados.

**Gestor de favoritos al estilo de Chrome**
- **Configuración → Favoritos** ofrece un diseño tipo gestor de marcadores para buscar en todos los favoritos, mover elementos entre Mosaicos, lista de Fijados y grupos personalizados, reordenar/renombrar elementos, asignar colores personalizados a carpetas por cada grupo creado por el usuario e importar/exportar copias de seguridad en JSON.

**Ubicaciones, archivos comprimidos e integración con Windows**
- Recursos compartidos de red (vista en caché sin conexión cuando no están disponibles, listado de recursos `\\server`), soporte experimental de SFTP y WebDAV con alias personalizados, insignias de sincronización de OneDrive/nube sin forzar la descarga de marcadores de posición y dispositivos USB MTP en Este equipo.
- Vista previa y extracción de archivos comprimidos para `.zip`, `.7z` (incluidos archivos cifrados), `.tar` (`.gz`, `.xz`, `.bz2`, `.zst`) y `.rar`, además de creación de `.zip`.
- Entradas del menú contextual **«Nuevo»** del Explorador de Windows almacenadas en caché al iniciar, formatos extendidos ISO 8601 y formatos regionales cortos/largos de fecha y hora de Windows, opción de **mostrar siempre los tamaños en KB**, extensiones de shell de terceros aisladas, compatibilidad completa de lectura de pantalla mediante UI Automation (Narrador/NVDA) y **9 idiomas de interfaz** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Rendimiento

<p align="center"><img src=".github/assets/responsive.gif" alt="Iris abriendo una carpeta de 100 000 archivos, desplazándose, ordenando y filtrando al instante"></p>

<p align="center"><img src=".github/assets/search-compare.gif" alt="Buscando en C:\ en el Explorador de archivos, Files e Iris a velocidad 3x"></p>

<p align="center"><img src=".github/assets/delete-compare.gif" alt="Enviando 20 000 archivos (2,48 GB) a la Papelera de reciclaje en 0,2 s en Iris frente a 47,3 s en el Explorador de archivos"></p>

| | Iris (Motor Arke) | Referencia |
| --- | --- | --- |
| Construir índice de unidad completa (~4M archivos) desde cero | ~10 s, ~130 MB de RAM estabilizada | Everything 1.4.1: 21 s, ~400 MB |
| Buscar un archivo en cualquier parte de `C:\` | Los resultados aparecen mientras escribes | Files 4.3: ~26 s · Explorador de archivos: sin resultado tras 30 s\* |
| Abrir una carpeta de 100 000 archivos | ~0,7 s, 128 MB | File Pilot 0.8.5: 1,0–1,4 s, 563 MB · Explorador de archivos: 2–3 s |
| Mover 20 000 archivos (2,48 GB) a la Papelera de reciclaje | 0,2 s | Explorador de archivos: 47,3 s |

\* El archivo de prueba estaba fuera de las carpetas indexadas por Búsqueda de Windows; el Explorador es más rápido dentro de las rutas indexadas.

<details>
<summary>Cómo se midió (benchmark del motor Arke original)</summary>

Probado en Intel i9-13900, 64 GB de RAM, Samsung 990 PRO NVMe, Windows 11 (compilación 26200) con antivirus en tiempo real activo y caché del sistema de archivos caliente. Ejecuta `iris.exe --bench index` en tu propio equipo para medir la velocidad de indexación localmente. Los tiempos se escriben en `%LOCALAPPDATA%\Iris\iris.log`.

</details>

## Instalación y modo portátil

Descárgalo desde [Releases](https://github.com/Nyapurasu/Iris/releases). Tanto las compilaciones portátiles como el instalador contienen el mismo binario de Iris y guardan la configuración en `%APPDATA%\Iris` (cachés/índices/plugins en `%LOCALAPPDATA%\Iris`):

- **Ejecutable único portátil** `iris-<version>.exe` (`iris-<version>-arm64.exe` para ARM64): ejecútalo en cualquier lugar sin instalación. Crear un archivo vacío `portable.txt` junto a `iris.exe` cambia Iris al modo portátil estricto, guardando todos los datos en una carpeta contigua `data\`.
- **Instalador** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` para ARM64): instalación por usuario de forma predeterminada (sin solicitud de administrador), o para todos los usuarios en `Program Files`, registrando accesos directos en el Menú Inicio y la desinstalación en Configuración de Windows › Aplicaciones.
- **Actualizaciones dentro de la aplicación**: las compilaciones de lanzamiento comprueban [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) y verifican cada ejecutable descargado y registro de cambios mediante la clave pública Minisign integrada en Iris (`update_sig.rs`).

<details>
<summary><b>Servicio opcional de búsqueda en segundo plano</b></summary>

En **Configuración → Búsqueda → Actualizaciones en vivo**, puedes instalar un servicio ligero de Windows (requiere permiso UAC) que lee únicamente la Master File Table de NTFS y el diario de cambios USN —nunca el contenido de los archivos— y se puede desinstalar limpiamente desde el mismo interruptor.

</details>

## Sintaxis de búsqueda

Pulsa `Ctrl+F` (`Ctrl+Shift+F` para subcarpetas, `Ctrl+K` para Este equipo). Además de `+`, `-`, `"frase exacta"`, reglas de estilo regex y Pinyin/Shuangpin en chino, combina filtros directamente en la consulta:

| Filtro | Ejemplos | Significado |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Categoría: folder, document, image, audio, video, archive, code, executable |
| `ext:` o `*.` | `ext:pdf;docx`, `*.png` | Extensión de archivo |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Tamaño (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Palabra clave de fecha de modificación, rango relativo o fecha ISO |
| `file:` / `folder:` | `folder: photos` | Coincidir solo con archivos o solo con carpetas |
| `folder\name` | `docs\report` | Coincidir con nombre dentro de una carpeta que coincida con `docs` |
| `content:` | `content:"deadline"` | Búsqueda de texto dentro de archivos, incluidos PDF y archivos de Office (carpeta actual y subcarpetas) |

## API de integración (JSON v1)

Los lanzadores, asistentes de salto de diálogos y scripts de automatización (ALTRun, Listary, AutoHotkey, PowerShell, etc.) pueden leer paneles/selecciones abiertos, navegar por carpetas o activar comandos de interfaz mediante una única interfaz JSON v1 **solo local y no destructiva** (los comandos que modifican archivos como `delete`, `paste`, `move_to_peer` o `undo` están deshabilitados). Especificación completa: [docs/integration.md](docs/integration.md).

### Dos canales

1. **Línea de comandos (`iris.exe --api`)**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Lee ventanas, pestañas, paneles y selección (usa "selection":false para un sondeo rápido solo de ubicación)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # Lee una petición JSON desde stdin mediante "--api -"
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Atajos directos: `iris.exe "D:\Folder"` y `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (IPC rápido para atajos y asistentes de diálogo)**:
   - Clase de ventana objetivo: `ArkeWindow` (la primera en orden Z es la usada más recientemente; las ventanas emergentes usan `ArkeWindow.Popup`).
   - Envía `WM_COPYDATA` (`0x004A`, recomendado mediante `SendMessageTimeoutW` + `SMTO_ABORTIFHUNG`) con `wParam = caller_hwnd`, `dwData = 0x454B5241` (`"ARKE"`) y bytes JSON en UTF-8. Iris responde síncronamente con un mensaje `WM_COPYDATA` con `dwData = 0x454B5241`.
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

| `cmd` | Parámetros | Comportamiento |
| --- | --- | --- |
| `state` | `selection` (bool, por defecto `true`) | Devuelve ventanas ordenadas en Z, pestañas, paneles, `location` (`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`) y `selection`. |
| `open` | `path` (obligatorio), `new_tab` (bool), `select` (nombres) | Abre `path` (o selecciona el archivo en su carpeta contenedora) y enfoca la ventana. |
| `run` | `id` (ID de la paleta de comandos) | Ejecuta un comando permitido en el panel activo y responde `{"v":1,"ok":true}`. |
| `commands` | *(ninguno)* | Lista pares localizados `{ "id", "name" }` aceptados por `run`. |

## Sistema de plugins (API v1)

Iris activa por defecto su host de plugins aislado en sandbox **API v1** (**Configuración → Plugins**). Referencia completa del protocolo: [docs/plugins.md](docs/plugins.md) y crate del SDK [crates/plugin-api](crates/plugin-api).

- **Dos entornos aislados**:
  - **Nativo (`runtime: "native"`)**: `.exe` estático (`x86_64`/`aarch64`) confinado dentro de un **AppContainer** de Windows y límites de Job (128 MiB de RAM confirmada, 20 % de CPU, límite de 5 s por evento). Se comunica mediante `iris_plugin_api::process` (tramas en stdin/stdout con prefijo de longitud `u32` little-endian).
  - **WebAssembly (`runtime: "wasm"`)**: módulo `.wasm` `wasm32-unknown-unknown` (límite de binario de 1 MiB, 8 MiB de memoria lineal, Wasmi con medición de fuel). Exporta `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` e importa `arke.request`.
- **Empaquetado y seguridad**: empaqueta `plugin.json` + el archivo de entrada en la raíz de un `.zip` sin cifrar e instálalo desde **Configuración → Plugins → Instalar** (se copia a `%LOCALAPPDATA%\Iris\plugins\<id>`). Los permisos (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, transformaciones `file_read`/`export`, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) se aprueban por hash SHA-256 de revisión, con soporte para actualización y reversión.
- **Ejemplos para desarrolladores (`examples/`)**: [examples/batch-rename](examples/batch-rename/README.md) (formulario Wasm con vista previa en vivo) y [examples/launcher](examples/launcher/README.md) (ejemplo del SDK de lanzador nativo en AppContainer; el uso diario de Iris ya incluye el lanzador nativo y el renombrado por lotes integrados).

## Atajos de teclado

<details>
<summary>Atajos principales (personalizables en Configuración → Atajos de teclado)</summary>

| Tecla | Acción |
| --- | --- |
| `Alt+Space` | Abrir el Lanzador global nativo integrado |
| `Ctrl+T` | Ir a carpeta (Omnibox: ubicaciones recientes, pestañas abiertas, rutas) |
| `Ctrl+Shift+P` | Paleta de comandos (ejecutar cualquier comando por nombre) |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | Nueva ventana / Cerrar pestaña o panel / Reabrir pestaña cerrada |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | Paneles divididos: sincronizar navegación / comparar carpetas |
| `Tab` / `Alt+C` / `Alt+M` | Cambiar de panel dividido / Copiar / Mover selección al otro panel |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | Buscar en carpeta actual / subcarpetas / Este equipo |
| `Space` | Vista rápida |
| `F2` | Renombrar / Renombrado por lotes (cuando hay varios elementos seleccionados) |
| `Alt+Enter` | Propiedades (con desglose de tamaño y SHA-256) |
| `Ctrl+Shift+N` | Nueva carpeta |
| `Ctrl+Z` / `Ctrl+Y` | Deshacer / Rehacer operaciones con archivos |
| `Ctrl+H` / `Ctrl+,` | Mostrar/ocultar elementos ocultos / Abrir Configuración |

</details>

Consulta [docs/keyboard.md](docs/keyboard.md) para ver la lista completa.

## Preguntas frecuentes

<details>
<summary><b>¿Afecta AGPL-3.0 al uso personal o empresarial?</b></summary>

No. Las obligaciones solo se aplican cuando distribuyes compilaciones modificadas de Iris o lo alojas como un servicio en red; el uso personal normal o interno en el entorno laboral no conlleva obligaciones de distribución.

</details>

<details>
<summary><b>¿Cómo desinstalo por completo?</b></summary>

Abre **Configuración → Acerca de → Eliminar Iris de este equipo** (o ejecuta `iris.exe --uninstall` con las opciones `--keep-settings` o `--quiet`). Las copias instaladas también se pueden desinstalar desde Configuración de Windows › Aplicaciones.

</details>

<details>
<summary><b>¿Por qué puede aparecer una advertencia de Windows SmartScreen en el primer inicio?</b></summary>

Actualmente, los binarios de lanzamiento son compilados por la comunidad sin un certificado Authenticode de pago, por lo que las nuevas versiones pueden activar SmartScreen hasta que acumulen reputación. Cada archivo de lanzamiento incluye una suma de verificación `.sha256` y una firma `.minisig` que se verifican durante las actualizaciones dentro de la aplicación, y también puedes compilar directamente desde el código fuente.

</details>

<details>
<summary><b>¿Habrá una versión para Linux o macOS?</b></summary>

Todavía no. Aunque `crates/core` es en gran medida independiente de la plataforma, el índice rápido de NTFS, el servicio MFT, la integración con el shell y el sandbox de plugins mediante AppContainer dependen en gran medida de las API de Windows.

</details>

## Compilar desde el código fuente

Requiere Windows 10 u 11, Visual Studio (**Desarrollo para el escritorio con C++** + Windows SDK; define `GPUI_FXC_PATH` apuntando a `fxc.exe` si es necesario) y Rust fijado en [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Binario de distribución con LTO completo: `cargo build --locked --profile release -p iris-app --bin iris`
- Sin el host de plugins (solo explorador y lanzador nativo): añade `--no-default-features`
- Ejecutar pruebas: `cargo nextest run --locked --workspace` (o `cargo test --locked --workspace`)

| Crate | Propósito |
| --- | --- |
| `crates/core` | Listado, ordenación, filtrado, búsqueda, Pinyin y motor de índice NTFS independientes de la plataforma |
| `crates/formats` | Analizadores de Office, Markdown, EXIF, PDF, codificación y resaltado de sintaxis |
| `crates/app` | Interfaz GPUI, lanzador global integrado, entorno de ejecución del host de plugins, Configuración y vistas de Windows |
| `crates/platform` | Capa del sistema operativo: operaciones con archivos, menús contextuales del shell de Windows, unidades y Papelera de reciclaje rápida |
| `crates/ui` | Sistema de diseño y componentes GPUI (temas, iconos, animaciones, entradas, ventanas emergentes) |
| `crates/indexd` | Servicio de Windows opcional en segundo plano que lee la MFT de NTFS y el diario de cambios USN |
| `crates/plugin-api` | Tipos compartidos de la API v1 y utilidades de transporte en subprocesos (`iris-plugin-api`) |
| `crates/remote` | Compatibilidad con recursos compartidos de red, SFTP y WebDAV |
| `crates/notes` | Analizador de changesets y registros de cambios compartido por Novedades y `xtask` |
| `tools/xtask` | Empaquetado de lanzamientos, generación de licencias, firma Minisign y herramientas i18n para `app.yml` |

## Privacidad, créditos y licencia

Iris **no envía telemetría**. Las conexiones de red solo se producen al abrir tus ubicaciones configuradas de red/SFTP/WebDAV o al comprobar GitHub Releases (cada hora cuando está activado, o mediante tu ruta opcional de espejo/proxy personalizada en **Configuración → Acerca de → Actualizaciones**, estrictamente protegida por la verificación de firma Minisign).

**Créditos**: Basado en [Koimsurai/Arke](https://github.com/Koimsurai/Arke), [Nyapurasu/Arke-Plugin-Host](https://github.com/Nyapurasu/Arke-Plugin-Host/tree/source/upstream-main) y la [rama del lanzador de Arke](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71), impulsado por [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) de Zed.

**Licencia**: **[AGPL-3.0](LICENSE)**. Consulta [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) y [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) para ver las atribuciones y licencias de los crates.
