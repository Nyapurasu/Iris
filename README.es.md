<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Logotipo de Iris"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>Un explorador de archivos para Windows rápido, eficiente y elegante.</b><br>
Desarrollado en Rust y GPUI, que combina un lanzador global nativo, gestos personalizables, renombrado por lotes inteligente y un sistema de complementos en entorno aislado en un único ejecutable compacto.<br>
<sub>Inspirado en <a href="https://github.com/Koimsurai/Arke">Arke</a>, <a href="https://www.voidtools.com/">Everything</a> y <a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a>.</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Última versión"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 y 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <b>Español</b> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/icons-light.png" alt="Tema claro de Iris Explorer con barra lateral Mica, cuadrícula nítida de miniaturas y panel de vista previa a la derecha"></p>

## Por qué Iris

**Un flujo de trabajo de escritorio unificado.** La exploración de archivos, un lanzador global nativo con `Alt+Space`, la comparación en doble panel y un host de complementos API v1 conviven dentro de una sola aplicación nativa, sin tener que alternar entre utilidades en segundo plano ni estilos de ventana dispares.

**Búsqueda instantánea diseñada para usuarios avanzados y flujos multilingües.** Iris mantiene un índice de nombres de archivo NTFS (con actualizaciones opcionales en segundo plano mediante MFT y el diario de cambios USN) junto con coincidencia en Pinyin y Shuangpin chino, sintaxis de consulta con `+` / `-` / `"frase exacta"` / estilo regex y un panel de vista previa en vivo dentro del propio lanzador.

**Navegación fluida y control por gestos.** Navega mediante gestos con el botón derecho del ratón (con HUD visual de estela en vivo y saltos directos personalizables a carpetas), deslizamientos de dos dedos en paneles táctiles de precisión (con dirección reversible), selección por marco compatible con el Explorador desde elementos no seleccionados, pestañas fijadas verticales y paneles divididos con notificaciones de comparación de carpetas en la esquina inferior derecha.

**Trabajo diario más rápido y organización más clara.** Renombra archivos por lotes de forma limpia con Buscar y reemplazar, numeración secuencial pura independiente de los nombres originales, tokens de fecha/hora ISO 8601 y metadatos EXIF de fotografías. Organiza tus ubicaciones frecuentes usando grupos de Favoritos al estilo de Chrome con colores de carpeta personalizados por grupo.

**Elegante, nativo y respetuoso.** El renderizado acelerado por hardware de GPUI se une a temas Claro, Oscuro y Atenuado, materiales translúcidos Mica/Acrylic, entradas del menú contextual «Nuevo» de Windows en caché al inicio, 9 idiomas de interfaz, modo portátil opcional (`portable.txt`), cero telemetría y actualizaciones automáticas verificadas con Minisign.

Si Iris te resulta útil, una ⭐ en GitHub ayuda a que más personas lo descubran.

## Características

<table>
  <tr>
    <td width="50%"><img src=".github/assets/launcher-application.png" alt="Lanzador global nativo de Iris buscando aplicaciones con atajos rápidos Alt+1 a Alt+8"></td>
    <td width="50%"><img src=".github/assets/launcher-file.png" alt="Lanzador global nativo de Iris buscando archivos indexados con vista previa multimedia y metadatos en vivo"></td>
  </tr>
  <tr>
    <td><b>Lanzador global nativo — Aplicaciones (`Alt+Space`):</b> Inicia aplicaciones instaladas al instante con atajos rápidos `Alt+1`–`Alt+8`, navegación por teclado y vista previa de iconos grandes, todo integrado sin complementos.</td>
    <td><b>Lanzador global nativo — Vista previa instantánea de archivos y medios:</b> Busca archivos indexados en todas tus unidades e inspecciona vistas previas detalladas de vídeo, imagen y documentos con marcas de tiempo y tamaño integrados.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/batch%20rename.png" alt="Diálogo de renombrado por lotes de Iris mostrando Buscar y reemplazar, modo Secuencial, formatos de fecha/hora, tokens EXIF y vista previa en vivo"></td>
    <td width="50%"><img src=".github/assets/%E6%94%B6%E8%97%8F%E5%88%86%E7%BB%84.png" alt="Página de inicio de Iris mostrando grupos de favoritos personalizados con colores y tarjetas de unidades"></td>
  </tr>
  <tr>
    <td><b>Renombrado por lotes mejorado (`F2`):</b> Alterna sin problemas entre Buscar y reemplazar y numeración secuencial; inserta fechas ISO 8601 o tokens EXIF de cámara, objetivo o resolución de fotos con vista previa en tiempo real.</td>
    <td><b>Grupos de Favoritos con colores personalizados:</b> Organiza carpetas en grupos de marcadores al estilo de Chrome en Inicio y en la barra lateral, con colores de carpeta personalizados por grupo e importación/exportación en JSON.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Vista Detalles en tema oscuro de Iris con estadísticas de selección múltiple y menú contextual nítido"></td>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Vista Iconos en tema claro de Iris con barra lateral Mica esmerilada y panel de vista previa a la derecha"></td>
  </tr>
  <tr>
    <td><b>Menú contextual rápido y tema oscuro:</b> Barra de acciones rápidas Cortar/Copiar/Renombrar por lotes/Eliminar, elementos del submenú «Nuevo» de Windows en caché al inicio y panel de resumen de tipo/tamaño para selección múltiple.</td>
    <td><b>Tema claro esmerilado y panel de vista previa:</b> Miniaturas nítidas de alta densidad de píxeles junto con un panel de vista previa ajustable (visible incluso en modo dividido) que muestra dimensiones completas de imagen y marcas de tiempo.</td>
  </tr>
</table>

### Demostraciones interactivas de búsqueda y gestos

<p align="center"><b>Búsqueda instantánea de archivos e índice</b></p>
<p align="center"><img src=".github/assets/Search.gif" alt="Demostración de búsqueda instantánea de archivos, filtrado y navegación de resultados en Iris"></p>

<p align="center"><b>Gestos con el botón derecho y HUD visual</b></p>
<p align="center"><img src=".github/assets/%E9%BC%A0%E6%A0%87%E6%89%8B%E5%8A%BF.gif" alt="Demostración de estela de gestos con el botón derecho e indicador HUD visual de acciones en Iris"></p>

**Navegación, selección por marco y gestos**
- Tres vistas: Detalles (expansión de carpetas en línea, ordenación multicolumna, columnas reordenadas, destinos de enlaces y agrupación plegable), Iconos (escalables hasta 256 px con `Ctrl+Rueda`) y Columnas (anchos ajustables). Cada carpeta recuerda su propio diseño y orden de clasificación.
- Selección por marco compatible con el Explorador: arrastrar con el botón izquierdo sobre un elemento no seleccionado inicia limpiamente un recuadro de selección en lugar de arrastrar el elemento por accidente; arrastrar con el botón derecho ejecuta gestos del ratón cuando están activados, o abre un recuadro de selección con el botón derecho cuando están desactivados.
- Sección unificada **Ajustes → Gestos**: configura **gestos con el botón derecho del ratón** (con indicador HUD visual y acciones personalizables como Atrás, Adelante, Arriba, Actualizar o saltar directamente a una carpeta favorita) junto con **deslizamientos de dos dedos en el panel táctil de precisión** (con opción para invertir la dirección).
- Pestañas fijadas verticales, espacios de trabajo guardados, vista dividida lado a lado (con soporte completo del panel de vista previa y notificaciones de comparación de carpetas en la esquina inferior derecha), barra lateral plegable (`Ctrl+B`), zoom de interfaz de `80%`–`150%` y paleta de comandos (`Ctrl+Shift+P`).

**Lanzador global nativo (`Alt+Space`)**
- Integrado directamente en Iris y destacado en la guía de configuración animada. Permanece accesible en cualquier momento mientras Iris se ejecuta en la bandeja del sistema, con teclas rápidas, fuentes de resultados y ámbito de búsqueda configurables en **Ajustes → Lanzador**.

**Búsqueda, Pinyin y Shuangpin**
- Búsqueda instantánea al escribir limitada a la carpeta actual, subcarpetas o Este equipo, compatible con coincidencia aproximada, búsqueda de contenido en PDF/Office y filtrado con `+` / `-` / `"frase exacta"` / estilo regex.
- Indexación completa de nombres de archivo en Pinyin chino e iniciales integrada de serie, además de distribuciones Shuangpin seleccionables en **Ajustes → Búsqueda → Entrada Pinyin**.

**Motor de archivos, Propiedades y Favoritos**
- Cola de archivos asíncrona por disco con tarjetas de progreso, pausa/reanudación, deshacer/rehacer, verificación de copia, «Mover a nueva carpeta» y ventana personalizada de Propiedades (`Alt+Enter`) con desglose rápido de espacio por carpeta y verificación SHA-256.
- Administrador **Ajustes → Favoritos** al estilo de Chrome para buscar, reordenar, renombrar, asignar colores personalizados por grupo creado por el usuario e importar/exportar copias de seguridad JSON.

**Integración nativa con Windows**
- Entradas del menú contextual **«Nuevo»** del Explorador de Windows en caché al inicio, formatos extendidos ISO 8601 y formatos regionales corto/largo de fecha y hora de Windows, opción para **mostrar siempre los tamaños en KB**, extensiones de shell de terceros aisladas, compatibilidad completa con UI Automation para Narrador/NVDA y **9 idiomas de interfaz** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Instalación y modo portátil

Descárgalo desde [Releases](https://github.com/Nyapurasu/Iris/releases). Las compilaciones portátil e instalador comparten exactamente las mismas funciones y guardan la configuración en `%APPDATA%\Iris` (cachés, índices y complementos en `%LOCALAPPDATA%\Iris`):

- **Ejecutable portátil único** `iris-<version>.exe` (`iris-<version>-arm64.exe` para ARM64): ejecútalo en cualquier lugar sin instalación. Coloca un archivo vacío `portable.txt` junto a `iris.exe` para guardar toda la configuración, índices y complementos en una carpeta adyacente `data\`.
- **Instalador** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` para ARM64): instalación por usuario de forma predeterminada (sin necesidad de UAC), o para todos los usuarios en `Program Files` con integración en el menú Inicio y en Configuración de Windows › Aplicaciones.
- **Actualizaciones integradas**: Las versiones publicadas consultan [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) y verifican cada binario y registro de cambios descargado frente a la clave pública Minisign integrada en Iris (`update_sig.rs`).

<details>
<summary><b>Servicio opcional de búsqueda en segundo plano</b></summary>

En **Ajustes → Búsqueda → Actualizaciones en tiempo real**, puedes instalar un servicio ligero de Windows (requiere aprobación de administrador) que lee únicamente la Tabla Maestra de Archivos (MFT) NTFS y el diario de cambios USN —nunca el contenido de los archivos— y puede desactivarse y eliminarse desde el mismo interruptor.

</details>

## Sintaxis de búsqueda

Pulsa `Ctrl+F` (`Ctrl+Shift+F` para subcarpetas, `Ctrl+K` para Este equipo). Combina `+`, `-`, `"frase exacta"`, términos estilo regex y Pinyin/Shuangpin con filtros directamente en la consulta:

| Filtro | Ejemplos | Significado |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Categoría: folder, document, image, audio, video, archive, code, executable |
| `ext:` o `*.` | `ext:pdf;docx`, `*.png` | Extensión de archivo |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Tamaño (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Palabra clave de fecha de modificación, rango relativo o fecha ISO |
| `file:` / `folder:` | `folder: photos` | Coincidir solo con archivos o solo con carpetas |
| `folder\name` | `docs\report` | Coincidir con un nombre dentro de una carpeta que coincida con `docs` |
| `content:` | `content:"deadline"` | Búsqueda de texto dentro de archivos, incluidos PDF y Office (carpeta actual y subcarpetas) |

## API de integración (JSON v1)

Los lanzadores, asistentes de salto en diálogos y scripts de automatización (ALTRun, Listary, AutoHotkey, PowerShell, etc.) pueden leer los paneles o selecciones abiertos, navegar por carpetas o activar comandos de interfaz mediante una única interfaz JSON v1 **exclusivamente local y no destructiva** (no se permiten comandos que modifiquen archivos como `delete`, `paste`, `copy_to_peer` o `undo`). Especificación completa: [docs/integration.md](docs/integration.md).

### Dos canales

1. **Línea de comandos (`iris.exe --api`)**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Leer ventanas, pestañas, paneles y selección (usa "selection":false para sondeo rápido solo de ubicación)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # Leer solicitud JSON desde stdin mediante "--api -"
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Ayudantes directos de CLI: `iris.exe "D:\Folder"` e `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (IPC de baja latencia para atajos globales y asistentes de diálogo)**:
   - Clase de ventana de destino: `ArkeWindow` (la primera en el orden Z es la usada más recientemente; las ventanas emergentes usan `ArkeWindow.Popup`).
   - Envía `WM_COPYDATA` (`0x004A`, recomendado mediante `SendMessageTimeoutW` + `SMTO_ABORTIFHUNG`) con `wParam = caller_hwnd`, `dwData = 0x454B5241` (`"ARKE"`) y bytes JSON en UTF-8. Iris devuelve de forma síncrona una respuesta `WM_COPYDATA` con `dwData = 0x454B5241`.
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
| `state` | `selection` (bool, por defecto `true`) | Devuelve ventanas ordenadas por Z, pestañas, paneles, `location` (`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`) y `selection`. |
| `open` | `path` (obligatorio), `new_tab` (bool), `select` (nombres) | Abre `path` (o selecciona el archivo en su carpeta contenedora) y enfoca la ventana. |
| `run` | `id` (ID de la paleta de comandos) | Ejecuta un comando permitido en el panel activo y responde `{"v":1,"ok":true}`. |
| `commands` | *(ninguno)* | Lista los pares localizados `{ "id", "name" }` aceptados por `run`. |

## Sistema de complementos (API v1)

Iris habilita de forma predeterminada su host de complementos en entorno aislado **API v1** (**Ajustes → Complementos**). Referencia completa del protocolo: [docs/plugins.md](docs/plugins.md) y crate del SDK [crates/plugin-api](crates/plugin-api).

- **Dos entornos de ejecución aislados**:
  - **Nativo (`runtime: "native"`)**: `.exe` estático (`x86_64`/`aarch64`) confinado dentro de un **AppContainer** de Windows y límites de Job (128 MiB de RAM confirmada, 20 % de CPU, límite de 5 s por evento). Se comunica mediante `iris_plugin_api::process` (tramas stdin/stdout prefijadas con longitud `u32` little-endian).
  - **WebAssembly (`runtime: "wasm"`)**: módulo `.wasm` `wasm32-unknown-unknown` (límite de binario de 1 MiB, 8 MiB de memoria lineal, Wasmi medido por combustible). Exporta `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` e importa `arke.request`.
- **Empaquetado y seguridad**: Coloca `plugin.json` y el archivo de entrada en la raíz de un archivo `.zip` sin cifrar e instálalo desde **Ajustes → Complementos → Instalar** (se despliega en `%LOCALAPPDATA%\Iris\plugins\<id>`). Los permisos solicitados (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export` para transformaciones, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) se revisan una sola vez y quedan fijados por el hash SHA-256 de la revisión, con soporte de actualización y reversión.

## Atajos de teclado

<details>
<summary>Atajos principales (personalizables en Ajustes → Atajos de teclado)</summary>

| Tecla | Acción |
| --- | --- |
| `Alt+Space` | Abrir lanzador global nativo |
| `Ctrl+T` | Ir a carpeta (Omnibox: ubicaciones recientes, pestañas abiertas, rutas) |
| `Ctrl+Shift+P` | Paleta de comandos (ejecutar cualquier comando por nombre) |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | Nueva ventana / Cerrar pestaña o panel / Reabrir pestaña cerrada |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | Paneles divididos: sincronizar navegación / comparar carpetas |
| `Tab` / `Alt+C` / `Alt+M` | Cambiar de panel dividido / Copiar / Mover selección al otro panel |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | Buscar en carpeta actual / subcarpetas / Este equipo |
| `Space` | Vista rápida |
| `F2` | Renombrar / Renombrado por lotes (cuando hay varios elementos seleccionados) |
| `Alt+Enter` | Propiedades (con desglose de espacio por carpeta y SHA-256) |
| `Ctrl+Shift+N` | Nueva carpeta |
| `Ctrl+Z` / `Ctrl+Y` | Deshacer / Rehacer operaciones de archivos |
| `Ctrl+H` / `Ctrl+,` | Mostrar u ocultar elementos ocultos / Abrir Ajustes |

</details>

Consulta [docs/keyboard.md](docs/keyboard.md) para ver la lista completa.

## Preguntas frecuentes

<details>
<summary><b>¿La licencia AGPL-3.0 afecta al uso personal o laboral?</b></summary>

No. Las obligaciones solo se aplican cuando distribuyes compilaciones modificadas de Iris o lo alojas como un servicio en red; el uso personal habitual o el uso interno en una empresa no conllevan obligaciones de distribución.

</details>

<details>
<summary><b>¿Cómo lo desinstalo por completo?</b></summary>

Abre **Ajustes → Acerca de → Eliminar Iris de este equipo** (o ejecuta `iris.exe --uninstall` con las opciones `--keep-settings` o `--quiet`). Las copias instaladas también pueden eliminarse desde Configuración de Windows › Aplicaciones.

</details>

<details>
<summary><b>¿Por qué podría advertir Windows SmartScreen en el primer inicio?</b></summary>

Los binarios publicados aún no cuentan con un certificado Authenticode de pago, por lo que los ejecutables recién publicados pueden activar SmartScreen hasta que acumulen reputación. Cada archivo incluye una suma de comprobación `.sha256` y una firma `.minisig` verificadas durante las actualizaciones dentro de la aplicación, y también puedes compilar directamente desde el código fuente.

</details>

<details>
<summary><b>¿Habrá una versión para Linux o macOS?</b></summary>

Todavía no. Aunque `crates/core` es en gran medida independiente de la plataforma, el índice NTFS, la integración con el shell y el entorno aislado AppContainer para complementos dependen de las API de Windows.

</details>

## Compilar desde el código fuente

Requiere Windows 10 u 11, Visual Studio (**Desarrollo para el escritorio con C++** + Windows SDK; configura `GPUI_FXC_PATH` apuntando a `fxc.exe` si es necesario) y la versión de Rust fijada en [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Binario de lanzamiento con LTO completo: `cargo build --locked --profile release -p iris-app --bin iris`
- Sin el host de complementos (solo explorador y lanzador nativo): añade `--no-default-features`
- Ejecutar pruebas: `cargo nextest run --locked --workspace` (o `cargo test --locked --workspace`)

| Crate | Propósito |
| --- | --- |
| `crates/core` | Listado, ordenación, filtrado, búsqueda, Pinyin y motor de índice NTFS independientes de la plataforma |
| `crates/formats` | Analizadores de Office, Markdown, EXIF, PDF, codificación y resaltado de sintaxis |
| `crates/app` | Interfaz GPUI, lanzador global nativo, entorno de ejecución del host de complementos, Ajustes y vistas de Windows |
| `crates/platform` | Capa del sistema operativo: operaciones de archivos, menús contextuales del shell de Windows, unidades y Papelera de reciclaje rápida |
| `crates/ui` | Sistema de diseño y componentes GPUI (temas, iconos, animaciones, entradas, ventanas emergentes) |
| `crates/indexd` | Servicio opcional de Windows en segundo plano que lee la MFT NTFS y el diario de cambios USN |
| `crates/plugin-api` | Tipos compartidos de la API v1 y utilidades de transporte por subproceso (`iris-plugin-api`) |
| `crates/remote` | Compatibilidad con recursos compartidos de red, SFTP y WebDAV |
| `crates/notes` | Analizador de changesets y registros de cambios compartido por Novedades y `xtask` |
| `tools/xtask` | Empaquetado de versiones, generación de licencias, firma con Minisign y herramientas i18n de `app.yml` |

## Privacidad, créditos y licencia

Iris **no envía telemetría**. Las conexiones de red solo se producen al abrir tus ubicaciones configuradas de red/SFTP/WebDAV o al comprobar GitHub Releases (cada hora cuando está habilitado, o a través de tu ruta personalizada opcional de espejo/proxy en **Ajustes → Acerca de → Actualizaciones**, estrictamente verificada mediante firma Minisign).

**Créditos**: Basado en y agradecido a [Arke](https://github.com/Koimsurai/Arke).

**Licencia**: **[AGPL-3.0](LICENSE)**. Consulta [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) y [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) para ver los avisos de terceros y las licencias de los crates.
