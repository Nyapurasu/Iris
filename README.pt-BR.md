<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Logotipo do Iris"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>O explorador de arquivos do Windows que não trava.</b><br>
Renderizado na GPU em Rust, com inicializador global nativo, plugins em sandbox e APIs locais rápidas — em um único executável compacto.</p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Último lançamento"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 e 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <b>Português (Brasil)</b> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/preview.png" alt="Iris exibindo uma pasta com o painel de visualização aberto"></p>

## Por que o Iris

**Nunca trava.** Listagem, ordenação, miniaturas, tamanho de pastas, pesquisa e operações de arquivo são executados fora da thread de interface. Um compartilhamento de rede inativo ou uma pasta com 100.000 arquivos nunca impedem você de rolar, digitar ou alternar de aba.

**Encontra tudo, na hora.** O Iris mantém um índice de nomes de arquivos das suas unidades com suporte a Pinyin chinês e Shuangpin. Com seu serviço opcional de pesquisa em segundo plano, ele lê diretamente a Tabela Mestra de Arquivos (MFT) do NTFS — indexando milhões de arquivos em segundos — e acompanha o diário de alterações para manter o índice atualizado ao iniciar.

**Inicializador global nativo integrado (`Alt+Space`).** Integrado diretamente ao Iris, sem necessidade de ferramentas externas ou plugins. Abra-o de qualquer lugar — mesmo com o Iris minimizado na bandeja do sistema — para pesquisar aplicativos, arquivos indexados e ferramentas do Windows.

**Operações de arquivo não fazem você esperar.** Mover uma pasta com 20.000 arquivos para a Lixeira leva 0,2 segundo em vez de 47 no Explorador de Arquivos, mantendo a restauração funcionando perfeitamente. Cópias e movimentações exibem progresso, enfileiram por disco, permitem pausar e desfazer.

**Confortável com muitas pastas.** As abas ficam em uma barra lateral vertical, podem ser fixadas e salvas em espaços de trabalho. Divida qualquer aba lado a lado mantendo o Painel de visualização disponível e compare pastas com clareza por meio de notificações no canto inferior direito.

**Deixa seu sistema em paz.** Sem telemetria. Além do serviço de pesquisa opcional, o Iris só altera o Registro se você ativar "Abrir pastas no Iris" (limitado a `HKEY_CURRENT_USER\Software\Classes` e revertido automaticamente ao desativar). Extensões de shell de terceiros para o menu de contexto rodam em um processo separado para que falhas nelas não derrubem o Iris.

Se o Iris for útil para você, uma ⭐ no GitHub ajuda outras pessoas a encontrá-lo.

## Recursos

<table>
  <tr>
    <td width="50%"><img src=".github/assets/split-view.png" alt="Uma aba dividida em dois painéis, Detalhes à esquerda e Ícones à direita"></td>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Menu de contexto do Iris"></td>
  </tr>
  <tr>
    <td>Divida qualquer aba lado a lado para navegar por dois locais ao mesmo tempo, com suporte completo ao Painel de visualização e notificações de comparação de pastas no canto inferior direito.</td>
    <td>Menu de contexto nativo e rápido do Iris com itens do submenu "Novo" do Windows em cache na inicialização; o menu completo do shell do Windows está sempre a um clique.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/quick-look.png" alt="Visualização rápida exibindo um arquivo Markdown"></td>
    <td width="50%"><img src=".github/assets/properties.png" alt="Janela de Propriedades de pasta do Iris"></td>
  </tr>
  <tr>
    <td>A Visualização rápida (Space) renderiza Markdown no estilo GitHub, imagens, PDFs, arquivos do Office e código com destaque de sintaxe.</td>
    <td>Janela de Propriedades personalizada (Alt+Enter) exibindo detalhamento de espaço da pasta, somas de verificação SHA-256 e desbloqueio de zona.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Modo de visualização Ícones no tema claro"></td>
    <td width="50%"><img src=".github/assets/themes.png" alt="Configurações de tema e cor de destaque"></td>
  </tr>
  <tr>
    <td>Modos de visualização Detalhes, Ícones e Colunas — a maioria dos tipos de arquivo é pré-visualizada diretamente no Painel de visualização ajustável.</td>
    <td>Temas Claro, Escuro e Suave com cores de destaque personalizáveis, materiais de fundo translúcidos, tonalidade de fundo ou imagens de papel de parede.</td>
  </tr>
</table>

**Navegação e gestos**
- Três modos de visualização: Detalhes (com expansão de pastas em linha, ordenação por múltiplas colunas, reordenação de colunas, destinos de links e agrupamento recolhível), Ícones (escaláveis até 256 px com `Ctrl+Roda do mouse`) e Colunas (com larguras ajustáveis). Cada pasta lembra seu próprio layout e ordem de classificação.
- Seleção por caixa compatível com o Explorador: arrastar com o botão esquerdo sobre um item não selecionado inicia uma caixa de seleção de forma limpa, sem acionar um arraste de arquivo acidental; arrastar com o botão direito oferece gestos visuais do mouse quando ativados ou seleção por caixa quando os gestos estão desativados.
- Página unificada **Configurações → Gestos** para configurar tanto os **gestos com o botão direito do mouse** (com um HUD de gestos ao vivo e ações personalizáveis, incluindo ir diretamente para pastas específicas) quanto os **deslizamentos com dois dedos em touchpads de precisão** (com inversão opcional da direção de deslize).
- Abas verticais fixadas, espaços de trabalho salvos, visualização dividida (incluindo Painel de visualização e notificações toast para comparações) e arrastar e soltar sobre abas, favoritos ou segmentos da barra de caminho.
- Barra lateral recolhível (`Ctrl+B`) com gaveta opcional que expande ao passar o mouse, zoom da interface ajustável (`80%`–`150%`) e paleta de comandos (`Ctrl+Shift+P`) com atalhos personalizáveis.

**Inicializador global nativo (`Alt+Space`)**
- Integrado diretamente ao Iris (sem necessidade de plugin) e apresentado no Guia de Configuração animado da primeira execução.
- Pesquisa aplicativos instalados, arquivos/pastas indexados e ferramentas do sistema Windows. Configure o atalho global, as fontes de resultados e o comportamento de exibição em **Configurações → Inicializador**.

**Painel de visualização e Visualização rápida**
- Painel de visualização redimensionável (mantido na visualização dividida) e Visualização rápida (`Space`) com suporte a imagens (incluindo SVG), PDFs, documentos Word/Excel/PowerPoint, texto e código com destaque de sintaxe, Markdown, arquivos compactados, arquivos `.gz` e pastas. Compatível com visualizadores externos opcionais, como o QuickLook.

**Pesquisa e Pinyin / Shuangpin**
- Pesquisa instantânea ao digitar com escopo na pasta atual, subpastas ou Este Computador, com suporte a correspondência aproximada, pesquisa de conteúdo (incluindo texto dentro de PDFs e documentos do Office) e sintaxe de consulta com `+` / `-` / `"frase exata"` / estilo regex.
- Indexação completa de nomes de arquivos em Pinyin chinês e iniciais pronta para uso, além de layouts de Shuangpin selecionáveis em **Configurações → Pesquisar → Entrada de pinyin**.

**Renomear em lote e operações de arquivo**
- O recurso integrado **Renomear em lote** oferece localizar/substituir texto, numeração sequencial pura independente dos nomes originais e tokens selecionáveis de data/hora e metadados EXIF de fotos.
- Motor de arquivos com fila por disco, progresso, pausar/retomar, desfazer/refazer, verificação de cópia, delegação opcional para copiador externo (como TeraCopy), "Mover para nova pasta" e menus de mover/copiar/criar atalho ao arrastar com o botão direito.
- Propriedades integradas (`Alt+Enter`) calculam tamanhos de unidades inteiras em segundos a partir do índice ou da MFT do NTFS, calculam hashes SHA-256 e desbloqueiam arquivos baixados.

**Gerenciador de favoritos estilo Chrome**
- **Configurações → Favoritos** oferece um layout de gerenciador de favoritos para pesquisar todos os favoritos, mover itens entre Blocos, lista Fixados e grupos personalizados, reordenar/renomear itens, atribuir cores de pasta personalizadas por grupo criado pelo usuário e importar/exportar backups em JSON.

**Locais, arquivos compactados e integração com o Windows**
- Compartilhamentos de rede (visualização offline em cache quando inacessível, listagem de compartilhamentos `\\servidor`), SFTP e WebDAV experimentais com aliases personalizados, selos de sincronização do OneDrive/nuvem sem forçar o download de arquivos sob demanda e dispositivos USB MTP em Este Computador.
- Pré-visualização e extração de arquivos compactados para `.zip`, `.7z` (incluindo arquivos criptografados), `.tar` (`.gz`, `.xz`, `.bz2`, `.zst`) e `.rar`, além de criação de `.zip`.
- Entradas do menu de contexto **"Novo"** do Explorador do Windows em cache na inicialização, formatos estendidos ISO 8601 e formatos regionais curtos/longos de data e hora do Windows, opção para **sempre exibir tamanhos em KB**, extensões de shell de terceiros isoladas, suporte completo a leitores de tela via UI Automation (Narrador/NVDA) e **9 idiomas de interface** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Desempenho

<p align="center"><img src=".github/assets/responsive.gif" alt="Iris abrindo uma pasta com 100.000 arquivos, rolando, ordenando e filtrando imediatamente"></p>

<p align="center"><img src=".github/assets/search-compare.gif" alt="Pesquisando em C:\ no Explorador de Arquivos, Files e Iris em velocidade 3x"></p>

<p align="center"><img src=".github/assets/delete-compare.gif" alt="Enviando 20.000 arquivos (2,48 GB) para a Lixeira em 0,2 s no Iris contra 47,3 s no Explorador de Arquivos"></p>

| | Iris (Motor Arke) | Referência |
| --- | --- | --- |
| Criar índice completo da unidade (~4M de arquivos) do zero | ~10 s, ~130 MB de RAM estabilizada | Everything 1.4.1: 21 s, ~400 MB |
| Encontrar um arquivo em qualquer lugar de `C:\` | Os resultados aparecem enquanto você digita | Files 4.3: ~26 s · Explorador de Arquivos: sem resultado após 30 s\* |
| Abrir uma pasta com 100.000 arquivos | ~0,7 s, 128 MB | File Pilot 0.8.5: 1,0–1,4 s, 563 MB · Explorador de Arquivos: 2–3 s |
| Mover 20.000 arquivos (2,48 GB) para a Lixeira | 0,2 s | Explorador de Arquivos: 47,3 s |

\* O arquivo de destino estava fora das pastas indexadas pelo Windows Search; o Explorador é mais rápido dentro de caminhos indexados.

<details>
<summary>Como isso foi medido (benchmark original do motor Arke)</summary>

Testado em Intel i9-13900, 64 GB de RAM, Samsung 990 PRO NVMe, Windows 11 (compilação 26200) com antivírus em tempo real ativo e cache do sistema de arquivos aquecido. Execute `iris.exe --bench index` na sua própria máquina para medir a velocidade de indexação localmente. Os tempos são gravados em `%LOCALAPPDATA%\Iris\iris.log`.

</details>

## Instalação e modo portátil

Baixe em [Releases](https://github.com/Nyapurasu/Iris/releases). As compilações portátil e de instalador contêm o mesmo binário do Iris e armazenam as configurações em `%APPDATA%\Iris` (caches/índices/plugins em `%LOCALAPPDATA%\Iris`):

- **Executável único portátil** `iris-<version>.exe` (`iris-<version>-arm64.exe` para ARM64): execute em qualquer lugar sem precisar instalar. Criar um arquivo vazio `portable.txt` ao lado de `iris.exe` alterna o Iris para o modo portátil estrito, armazenando todos os dados em uma pasta adjacente `data\`.
- **Instalador** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` para ARM64): instalação por usuário por padrão (sem solicitação de administrador), ou para todos os usuários em `Program Files`, registrando atalhos no Menu Iniciar e desinstalação em Configurações do Windows › Aplicativos.
- **Atualizações no aplicativo**: as compilações de lançamento verificam [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) e validam cada executável e changelog baixado com a chave pública Minisign integrada ao Iris (`update_sig.rs`).

<details>
<summary><b>Serviço opcional de pesquisa em segundo plano</b></summary>

Em **Configurações → Pesquisar → Atualizações em tempo real**, você pode instalar um serviço leve do Windows (requer consentimento do UAC) que lê apenas a Tabela Mestra de Arquivos (MFT) do NTFS e o Diário de Alterações USN — nunca o conteúdo dos arquivos — e pode ser removido de forma limpa pela mesma opção.

</details>

## Sintaxe de pesquisa

Pressione `Ctrl+F` (`Ctrl+Shift+F` para subpastas, `Ctrl+K` para Este Computador). Além de `+`, `-`, `"frase exata"`, regras no estilo regex e Pinyin/Shuangpin chinês, combine filtros diretamente na consulta:

| Filtro | Exemplos | Significado |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Categoria: pasta, documento, imagem, áudio, vídeo, arquivo compactado, código, executável |
| `ext:` ou `*.` | `ext:pdf;docx`, `*.png` | Extensão de arquivo |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Tamanho (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Palavra-chave de data de modificação, intervalo relativo ou data ISO |
| `file:` / `folder:` | `folder: photos` | Corresponder apenas a arquivos ou apenas a pastas |
| `folder\name` | `docs\report` | Corresponder a um nome dentro de uma pasta que corresponda a `docs` |
| `content:` | `content:"deadline"` | Pesquisa de texto em arquivos, incluindo PDFs e arquivos do Office (pasta atual e subpastas) |

## API de integração (JSON v1)

Inicializadores, auxiliares de salto em caixas de diálogo e scripts de automação (ALTRun, Listary, AutoHotkey, PowerShell, etc.) podem ler painéis/seleções abertos, navegar por pastas ou acionar comandos da interface por meio de uma interface JSON v1 **somente local e não destrutiva** (comandos que alteram arquivos, como `delete`, `paste`, `move_to_peer`, `undo`, não são permitidos). Especificação completa: [docs/integration.md](docs/integration.md).

### Dois canais

1. **Linha de comando (`iris.exe --api`)**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Read windows, tabs, panes, and selection (use "selection":false for fast location-only polling)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # Read JSON request from stdin via "--api -"
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Auxiliares diretos: `iris.exe "D:\Folder"` e `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (IPC rápido para atalhos e auxiliares de diálogo)**:
   - Classe da janela de destino: `ArkeWindow` (a primeira na ordem Z é a usada mais recentemente; pop-ups usam `ArkeWindow.Popup`).
   - Envie `WM_COPYDATA` (`0x004A`, recomendado via `SendMessageTimeoutW` + `SMTO_ABORTIFHUNG`) com `wParam = caller_hwnd`, `dwData = 0x454B5241` (`"ARKE"`) e bytes JSON em UTF-8. O Iris envia de volta de forma síncrona uma resposta `WM_COPYDATA` com `dwData = 0x454B5241`.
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

| `cmd` | Parâmetros | Comportamento |
| --- | --- | --- |
| `state` | `selection` (bool, padrão `true`) | Retorna janelas em ordem Z, abas, painéis, `location` (`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`) e `selection`. |
| `open` | `path` (obrigatório), `new_tab` (bool), `select` (nomes) | Abre `path` (ou seleciona o arquivo na sua pasta pai) e foca a janela. |
| `run` | `id` (ID da paleta de comandos) | Executa um comando permitido no painel ativo e responde `{"v":1,"ok":true}`. |
| `commands` | *(nenhum)* | Lista pares localizados `{ "id", "name" }` aceitos por `run`. |

## Sistema de plugins (API v1)

O Iris ativa seu host de plugins em sandbox **API v1** por padrão (**Configurações → Plugins**). Referência completa do protocolo: [docs/plugins.md](docs/plugins.md) e crate do SDK [crates/plugin-api](crates/plugin-api).

- **Dois runtimes em sandbox**:
  - **Nativo (`runtime: "native"`)**: `.exe` estático (`x86_64`/`aarch64`) confinado dentro de um **AppContainer** do Windows e limites de Job (128 MiB de RAM confirmada, 20% de CPU, prazo de 5s por evento). Comunica-se via `iris_plugin_api::process` (quadros stdin/stdout com prefixo de comprimento `u32` little-endian).
  - **WebAssembly (`runtime: "wasm"`)**: módulo `.wasm` `wasm32-unknown-unknown` (limite de 1 MiB de binário, 8 MiB de memória linear, Wasmi com medição de fuel). Exporta `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` e importa `arke.request`.
- **Empacotamento e segurança**: empacote `plugin.json` + arquivo de entrada na raiz de um `.zip` não criptografado e instale via **Configurações → Plugins → Instalar** (copiado para `%LOCALAPPDATA%\Iris\plugins\<id>`). As permissões (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export` transforms, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) são aprovadas pelo hash SHA-256 da revisão, com suporte a atualização e reversão.
- **Exemplos para desenvolvedores (`examples/`)**: [examples/batch-rename](examples/batch-rename/README.md) (formulário Wasm com pré-visualização ao vivo) e [examples/launcher](examples/launcher/README.md) (exemplo do SDK de inicializador nativo em AppContainer — o uso diário do Iris já inclui o inicializador nativo e a renomeação em lote integrados).

## Atalhos de teclado

<details>
<summary>Atalhos principais (personalizáveis em Configurações → Atalhos de teclado)</summary>

| Tecla | Ação |
| --- | --- |
| `Alt+Space` | Abrir o Inicializador global nativo integrado |
| `Ctrl+T` | Ir para pasta (Omnibox: locais recentes, abas abertas, caminhos) |
| `Ctrl+Shift+P` | Paleta de comandos (executar qualquer comando pelo nome) |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | Nova janela / Fechar aba ou painel / Reabrir aba fechada |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | Painéis divididos: sincronizar navegação / comparar pastas |
| `Tab` / `Alt+C` / `Alt+M` | Alternar painel dividido / Copiar / Mover seleção para o outro painel |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | Pesquisar na pasta atual / subpastas / Este Computador |
| `Space` | Visualização rápida |
| `F2` | Renomear / Renomear em lote (quando vários itens estão selecionados) |
| `Alt+Enter` | Propriedades (com detalhamento de tamanho e SHA-256) |
| `Ctrl+Shift+N` | Nova pasta |
| `Ctrl+Z` / `Ctrl+Y` | Desfazer / Refazer operações de arquivo |
| `Ctrl+H` / `Ctrl+,` | Alternar itens ocultos / Abrir Configurações |

</details>

Consulte [docs/keyboard.md](docs/keyboard.md) para a lista completa.

## Perguntas frequentes

<details>
<summary><b>A licença AGPL-3.0 afeta o uso pessoal ou empresarial?</b></summary>

Não. As obrigações aplicam-se apenas quando você distribui compilações modificadas do Iris ou o hospeda como um serviço de rede; o uso pessoal comum ou interno no ambiente de trabalho não gera obrigações de distribuição.

</details>

<details>
<summary><b>Como faço para desinstalar completamente?</b></summary>

Abra **Configurações → Sobre → Remover o Iris deste computador** (ou execute `iris.exe --uninstall` com `--keep-settings` ou `--quiet` opcionais). Cópias instaladas também podem ser desinstaladas em Configurações do Windows › Aplicativos.

</details>

<details>
<summary><b>Por que o Windows SmartScreen pode alertar na primeira execução?</b></summary>

Os binários de lançamento são atualmente compilados pela comunidade sem um certificado Authenticode pago, portanto versões novas podem acionar o SmartScreen até ganharem reputação. Cada arquivo de lançamento inclui uma soma de verificação `.sha256` e uma assinatura `.minisig` verificadas durante as atualizações no aplicativo, e você também pode compilar diretamente a partir do código-fonte.

</details>

<details>
<summary><b>Haverá uma versão para Linux ou macOS?</b></summary>

Ainda não. Embora `crates/core` seja em grande parte independente de plataforma, o índice NTFS rápido, o serviço MFT, a integração com o shell e o sandbox de plugins em AppContainer dependem fortemente de APIs do Windows.

</details>

## Compilar a partir do código-fonte

Requer Windows 10 ou 11, Visual Studio (**Desenvolvimento para desktop com C++** + SDK do Windows; defina `GPUI_FXC_PATH` para `fxc.exe` se necessário) e o Rust fixado em [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Binário de distribuição com LTO completo: `cargo build --locked --profile release -p iris-app --bin iris`
- Sem o host de plugins (apenas explorador + inicializador nativo): adicione `--no-default-features`
- Executar testes: `cargo nextest run --locked --workspace` (ou `cargo test --locked --workspace`)

| Crate | Finalidade |
| --- | --- |
| `crates/core` | Listagem, ordenação, filtragem, pesquisa, Pinyin e motor de índice NTFS independentes de plataforma |
| `crates/formats` | Analisadores de Office, Markdown, EXIF, PDF, codificação e destaque de sintaxe |
| `crates/app` | Interface GPUI, inicializador global integrado, runtime do host de plugins, Configurações e visualizações do Windows |
| `crates/platform` | Camada de SO: operações de arquivo, menus de contexto do shell do Windows, unidades e Lixeira rápida |
| `crates/ui` | Sistema de design e componentes GPUI (temas, ícones, animações, entradas, pop-ups) |
| `crates/indexd` | Serviço opcional do Windows em segundo plano que lê a MFT do NTFS e o Diário de Alterações USN |
| `crates/plugin-api` | Tipos compartilhados da API v1 e auxiliares de transporte em subprocesso (`iris-plugin-api`) |
| `crates/remote` | Suporte a compartilhamento de rede, SFTP e WebDAV |
| `crates/notes` | Analisador de changeset e changelog compartilhado entre Novidades e `xtask` |
| `tools/xtask` | Empacotamento de lançamentos, geração de licenças, assinatura Minisign e ferramentas i18n do `app.yml` |

## Privacidade, créditos e licença

O Iris **não envia telemetria**. Conexões de rede só ocorrem ao abrir seus locais de rede/SFTP/WebDAV configurados ou ao verificar lançamentos no GitHub (de hora em hora quando ativado, ou por meio da sua rota de espelho/proxy personalizada opcional em **Configurações → Sobre → Atualizações**, estritamente protegida pela verificação de assinatura Minisign).

**Créditos**: Construído sobre [Koimsurai/Arke](https://github.com/Koimsurai/Arke), [Nyapurasu/Arke-Plugin-Host](https://github.com/Nyapurasu/Arke-Plugin-Host/tree/source/upstream-main) e o [branch do inicializador do Arke](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71), com interface desenvolvida com o [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) do Zed.

**Licença**: **[AGPL-3.0](LICENSE)**. Consulte [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) e [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) para atribuições e licenças dos crates.
