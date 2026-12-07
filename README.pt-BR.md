<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Logotipo do Iris"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>Um explorador de arquivos rápido, eficiente e elegante para Windows.</b><br>
Construído em Rust e GPUI, reunindo um inicializador global nativo, gestos personalizáveis, renomeação em lote inteligente e um sistema de plugins em sandbox em um único executável compacto.<br>
<sub>Inspirado por <a href="https://github.com/Koimsurai/Arke">Arke</a>, <a href="https://www.voidtools.com/">Everything</a> e <a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a>.</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Último lançamento"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 e 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <b>Português (Brasil)</b> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/icons-light.png" alt="Explorador Iris no tema claro com barra lateral Mica, grade de miniaturas nítida e painel de Visualização à direita"></p>

## Por que o Iris

**Um fluxo de trabalho coeso no desktop.** Navegação de arquivos, um inicializador global nativo `Alt+Space`, comparação em painel duplo e um host de plugins API v1 vivem dentro de um único aplicativo nativo — sem precisar alternar entre utilitários separados em segundo plano ou estilos de janela desalinhados.

**Pesquisa instantânea feita para usuários avançados e fluxos multilíngues.** O Iris mantém um índice de nomes de arquivos NTFS (com atualizações opcionais em segundo plano via MFT + Diário de Alterações USN) combinado com correspondência em Pinyin chinês e Shuangpin, sintaxe de consulta `+` / `-` / `"frase exata"` / estilo regex e um painel de visualização ao vivo diretamente dentro do inicializador.

**Navegação fluida e controle por gestos.** Navegue com gestos do botão direito do mouse (completos com um HUD visual de rastro ao vivo e saltos personalizáveis para pastas), deslizamentos com dois dedos em touchpads de precisão (com direção reversível), seleção por caixa compatível com o Explorador a partir de itens não selecionados, abas verticais fixadas e painéis divididos com notificações de comparação de pastas no canto inferior direito.

**Trabalho diário mais rápido e organização mais clara.** Renomeie arquivos em lote com precisão usando Localizar/Substituir, numeração sequencial pura independente dos nomes originais, tokens de data/hora ISO 8601 e metadados EXIF de fotos. Organize locais frequentes usando grupos de Favoritos estilo Chrome com cores de pasta personalizadas por grupo.

**Elegante, nativo e respeitoso.** A renderização GPUI acelerada por hardware encontra os temas Claro/Escuro/Suave, materiais translúcidos Mica/Acrílico, entradas do menu de contexto "Novo" do Windows em cache na inicialização, 9 idiomas de interface, modo portátil opcional (`portable.txt`), zero telemetria e atualizações automáticas verificadas com Minisign.

Se o Iris for útil para você, uma ⭐ no GitHub ajuda outras pessoas a encontrá-lo.

## Recursos

<table>
  <tr>
    <td width="50%"><img src=".github/assets/launcher-application.png" alt="Inicializador global nativo do Iris pesquisando aplicativos com atalhos rápidos Alt+1 a Alt+8"></td>
    <td width="50%"><img src=".github/assets/launcher-file.png" alt="Inicializador global nativo do Iris pesquisando arquivos indexados com pré-visualização de mídia e metadados ao vivo"></td>
  </tr>
  <tr>
    <td><b>Inicializador global nativo — Aplicativos (`Alt+Space`):</b> Inicia aplicativos instalados instantaneamente com atalhos rápidos `Alt+1`–`Alt+8`, navegação por teclado e pré-visualização de ícones grandes — tudo integrado sem necessidade de plugins.</td>
    <td><b>Inicializador global nativo — Visualização instantânea de arquivos e mídia:</b> Pesquise arquivos indexados em todas as suas unidades e inspecione pré-visualizações ricas de vídeo/imagem/documento com carimbos de data/hora e tamanho do arquivo diretamente no local.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/batch%20rename.png" alt="Diálogo Renomear em lote do Iris exibindo Localizar e Substituir, modo Sequencial, formatos de Data/Hora, tokens EXIF e pré-visualização antes/depois ao vivo"></td>
    <td width="50%"><img src=".github/assets/%E6%94%B6%E8%97%8F%E5%88%86%E7%BB%84.png" alt="Página Inicial do Iris exibindo grupos de favoritos com cores personalizadas e cartões de unidades"></td>
  </tr>
  <tr>
    <td><b>Renomeação em lote aprimorada (`F2`):</b> Alterne perfeitamente entre Localizar e Substituir e numeração sequencial; insira datas ISO 8601 ou tokens EXIF de câmera/lente/resolução de fotos com pré-visualização em tempo real.</td>
    <td><b>Grupos de Favoritos com cores personalizadas:</b> Organize pastas em grupos de favoritos estilo Chrome na Página Inicial e na barra lateral, com cores de pasta personalizadas por grupo e importação/exportação em JSON.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Visualização em Detalhes do Iris no tema escuro com estatísticas de seleção múltipla e menu de contexto nítido"></td>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Visualização em Ícones do Iris no tema claro com barra lateral Mica fosca e painel de Visualização à direita"></td>
  </tr>
  <tr>
    <td><b>Menu de contexto rápido e tema escuro:</b> Barra de ações rápidas para Recortar/Copiar/Renomear em lote/Excluir, itens do submenu "Novo" do Windows em cache na inicialização e um painel de resumo de tipo/tamanho para seleção múltipla.</td>
    <td><b>Tema claro fosco e Painel de visualização:</b> Miniaturas nítidas em alta densidade (high-DPI) combinadas com um Painel de visualização ajustável (mantido visível mesmo no modo dividido) exibindo dimensões completas da imagem e datas/horas.</td>
  </tr>
</table>

### Demonstrações interativas de pesquisa e gestos

<p align="center"><b>Pesquisa instantânea de arquivos e índice</b></p>
<p align="center"><img src=".github/assets/Search.gif" alt="Demonstração de pesquisa instantânea de arquivos, filtragem e navegação de resultados no Iris"></p>

<p align="center"><b>Gestos com o botão direito do mouse e HUD visual</b></p>
<p align="center"><img src=".github/assets/%E9%BC%A0%E6%A0%87%E6%89%8B%E5%8A%BF.gif" alt="Demonstração de rastro de gestos com o botão direito do mouse e indicador visual de ação no HUD do Iris"></p>

**Navegação, seleção por caixa e gestos**
- Três modos de visualização: Detalhes (expansão de pastas em linha, ordenação por múltiplas colunas, colunas reordenadas, destinos de links e agrupamento recolhível), Ícones (escaláveis até 256 px com `Ctrl+Roda do mouse`) e Colunas (larguras ajustáveis). Cada pasta lembra seu próprio layout e ordem de classificação.
- Seleção por caixa compatível com o Explorador: arrastar com o botão esquerdo sobre um item não selecionado inicia uma caixa de seleção de forma limpa, sem arrastar o item acidentalmente; arrastar com o botão direito executa gestos do mouse quando ativados ou abre uma caixa de seleção com o botão direito quando os gestos estão desativados.
- Página unificada **Configurações → Gestos**: configure **gestos com o botão direito do mouse** (com feedback visual em HUD e ações personalizáveis como Voltar, Avançar, Acima, Atualizar ou ir diretamente para uma pasta favorita) junto com **deslizamentos com dois dedos em touchpads de precisão** (com opção de inverter a direção).
- Abas verticais fixadas, espaços de trabalho salvos, visualização dividida lado a lado (com suporte completo ao Painel de visualização e notificações de comparação de pastas no canto inferior direito), barra lateral recolhível (`Ctrl+B`), zoom da interface de `80%`–`150%` e paleta de comandos (`Ctrl+Shift+P`).

**Inicializador global nativo (`Alt+Space`)**
- Integrado diretamente ao Iris e destacado no Guia de Configuração animado. Permanece acessível a qualquer momento enquanto o Iris é executado em segundo plano na bandeja do sistema, com atalhos, fontes de resultados e escopo de pesquisa configuráveis em **Configurações → Inicializador**.

**Pesquisa, Pinyin e Shuangpin**
- Pesquisa instantânea ao digitar com escopo na pasta atual, subpastas ou Este Computador, oferecendo correspondência aproximada, pesquisa de conteúdo em PDF/Office e filtragem por sintaxe de consulta `+` / `-` / `"frase exata"` / estilo regex.
- Indexação completa de nomes de arquivos em Pinyin chinês e iniciais pronta para uso, além de layouts de Shuangpin selecionáveis em **Configurações → Pesquisar → Entrada de pinyin**.

**Motor de arquivos, Propriedades e Favoritos**
- Fila de arquivos assíncrona por disco com cartões de progresso, pausar/retomar, desfazer/refazer, verificação de cópia, "Mover para nova pasta" e Propriedades personalizadas (`Alt+Enter`) com detalhamento rápido de espaço da pasta e verificação SHA-256.
- Gerenciador **Configurações → Favoritos** estilo Chrome para pesquisar, reordenar, renomear, atribuir cores personalizadas por grupo criado pelo usuário e importar/exportar backups em JSON.

**Integração nativa com o Windows**
- Entradas do menu de contexto **"Novo"** do Explorador do Windows em cache na inicialização, formatos estendidos ISO 8601 e formatos regionais curtos/longos de data e hora do Windows, opção para **sempre exibir tamanhos em KB**, extensões de shell de terceiros isoladas, suporte completo a UI Automation para Narrador/NVDA e **9 idiomas de interface** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Instalação e modo portátil

Baixe em [Releases](https://github.com/Nyapurasu/Iris/releases). As compilações portátil e instalável compartilham exatamente os mesmos recursos e armazenam as configurações em `%APPDATA%\Iris` (caches/índices/plugins em `%LOCALAPPDATA%\Iris`):

- **Executável único portátil** `iris-<version>.exe` (`iris-<version>-arm64.exe` para ARM64): execute em qualquer lugar sem instalação. Coloque um arquivo vazio `portable.txt` ao lado de `iris.exe` para armazenar todas as configurações, índices e plugins em uma pasta adjacente `data\`.
- **Instalador** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` para ARM64): instalação por usuário por padrão (sem exigir UAC) ou para todos os usuários em `Program Files` com integração ao Menu Iniciar e Configurações do Windows › Aplicativos.
- **Atualizações no aplicativo**: as compilações de lançamento verificam [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) e validam cada binário e registro de alterações baixados com a chave pública Minisign integrada ao Iris (`update_sig.rs`).

<details>
<summary><b>Serviço opcional de pesquisa em segundo plano</b></summary>

Em **Configurações → Pesquisar → Atualizações em tempo real**, você pode instalar um serviço leve do Windows (requer aprovação de administrador) que lê apenas a Tabela Mestra de Arquivos (MFT) do NTFS e o Diário de Alterações USN — nunca o conteúdo dos arquivos — e pode ser desativado e removido pelo mesmo seletor.

</details>

## Sintaxe de pesquisa

Pressione `Ctrl+F` (`Ctrl+Shift+F` para subpastas, `Ctrl+K` para Este Computador). Combine `+`, `-`, `"frase exata"`, termos estilo regex e Pinyin/Shuangpin com filtros diretamente na consulta:

| Filtro | Exemplos | Significado |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Categoria: pasta, documento, imagem, áudio, vídeo, arquivo compactado, código, executável |
| `ext:` ou `*.` | `ext:pdf;docx`, `*.png` | Extensão do arquivo |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Tamanho (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Palavra-chave de data de modificação, intervalo relativo ou data ISO |
| `file:` / `folder:` | `folder: photos` | Corresponder apenas a arquivos ou apenas a pastas |
| `folder\name` | `docs\report` | Corresponder ao nome dentro de uma pasta que corresponda a `docs` |
| `content:` | `content:"deadline"` | Pesquisa de texto em arquivos, incluindo PDF e arquivos do Office (pasta atual e subpastas) |

## API de integração (JSON v1)

Inicializadores, auxiliares de salto em diálogos e scripts de automação (ALTRun, Listary, AutoHotkey, PowerShell, etc.) podem ler painéis/seleções abertos, navegar por pastas ou acionar comandos de interface por meio de uma interface JSON v1 **apenas local e não destrutiva** (comandos que modificam arquivos como `delete`, `paste`, `copy_to_peer`, `undo` não são permitidos). Especificação completa: [docs/integration.md](docs/integration.md).

### Dois canais

1. **Linha de comando (`iris.exe --api`)**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Ler janelas, abas, painéis e seleção (use "selection":false para sondagem rápida apenas de localização)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # Ler solicitação JSON da entrada padrão (stdin) via "--api -"
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Auxiliares diretos de CLI: `iris.exe "D:\Folder"` e `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (IPC de baixa latência para atalhos e auxiliares de diálogo)**:
   - Classe da janela de destino: `ArkeWindow` (a primeira na ordem Z é a usada mais recentemente; popups usam `ArkeWindow.Popup`).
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
| `open` | `path` (obrigatório), `new_tab` (bool), `select` (nomes) | Abre `path` (ou seleciona o arquivo na pasta pai) e foca a janela. |
| `run` | `id` (ID da paleta de comandos) | Executa um comando permitido no painel ativo e responde `{"v":1,"ok":true}`. |
| `commands` | *(nenhum)* | Lista os pares localizados `{ "id", "name" }` aceitos por `run`. |

## Sistema de plugins (API v1)

O Iris habilita seu host de plugins em sandbox **API v1** por padrão (**Configurações → Plugins**). Referência completa do protocolo: [docs/plugins.md](docs/plugins.md) e crate do SDK [crates/plugin-api](crates/plugin-api).

- **Dois runtimes em sandbox**:
  - **Nativo (`runtime: "native"`)**: `.exe` estático (`x86_64`/`aarch64`) confinado dentro de um **AppContainer** do Windows e limites de Job (128 MiB de RAM confirmada, 20% de CPU, prazo limite de evento de 5 s). Comunica-se via `iris_plugin_api::process` (quadros stdin/stdout prefixados com tamanho `u32` little-endian).
  - **WebAssembly (`runtime: "wasm"`)**: módulo `.wasm` `wasm32-unknown-unknown` (limite de binário de 1 MiB, 8 MiB de memória linear, Wasmi com medição de fuel). Exporta `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` e importa `arke.request`.
- **Empacotamento e segurança**: coloque `plugin.json` e o arquivo de entrada na raiz de um arquivo `.zip` não criptografado e instale via **Configurações → Plugins → Instalar** (implantado em `%LOCALAPPDATA%\Iris\plugins\<id>`). As permissões solicitadas (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export` transforms, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) são revisadas uma única vez e fixadas por hash de revisão SHA-256, com suporte a atualização e reversão (rollback).

## Atalhos de teclado

<details>
<summary>Atalhos principais (personalizáveis em Configurações → Atalhos de teclado)</summary>

| Tecla | Ação |
| --- | --- |
| `Alt+Space` | Abrir o Inicializador global nativo |
| `Ctrl+T` | Ir para pasta (Omnibox: locais recentes, abas abertas, caminhos) |
| `Ctrl+Shift+P` | Paleta de comandos (executar qualquer comando pelo nome) |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | Nova janela / Fechar aba ou painel / Reabrir aba fechada |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | Dividir painéis: sincronizar navegação / comparar pastas |
| `Tab` / `Alt+C` / `Alt+M` | Alternar painel dividido / Copiar / Mover seleção para o outro painel |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | Pesquisar na pasta atual / subpastas / Este Computador |
| `Space` | Visualização rápida |
| `F2` | Renomear / Renomear em lote (quando vários itens estão selecionados) |
| `Alt+Enter` | Propriedades (com detalhamento de espaço da pasta e SHA-256) |
| `Ctrl+Shift+N` | Nova pasta |
| `Ctrl+Z` / `Ctrl+Y` | Desfazer / Refazer operações de arquivo |
| `Ctrl+H` / `Ctrl+,` | Alternar itens ocultos / Abrir Configurações |

</details>

Consulte [docs/keyboard.md](docs/keyboard.md) para a lista completa.

## Perguntas frequentes (FAQ)

<details>
<summary><b>A licença AGPL-3.0 afeta o uso pessoal ou corporativo?</b></summary>

Não. As obrigações aplicam-se apenas quando você distribui compilações modificadas do Iris ou o hospeda como serviço de rede; o uso pessoal normal ou interno na empresa não acarreta obrigações de distribuição.

</details>

<details>
<summary><b>Como desinstalar completamente?</b></summary>

Abra **Configurações → Sobre → Remover o Iris deste computador** (ou execute `iris.exe --uninstall` com `--keep-settings` ou `--quiet` opcionais). Cópias instaladas também podem ser removidas em Configurações do Windows › Aplicativos.

</details>

<details>
<summary><b>Por que o Windows SmartScreen pode exibir um aviso na primeira execução?</b></summary>

Os binários de lançamento ainda não possuem um certificado Authenticode pago, portanto executáveis recém-publicados podem acionar o SmartScreen até que ganhem reputação. Todo arquivo inclui uma soma de verificação `.sha256` e uma assinatura `.minisig` verificada durante as atualizações no aplicativo, e você também pode compilar diretamente a partir do código-fonte.

</details>

<details>
<summary><b>Haverá uma versão para Linux ou macOS?</b></summary>

Ainda não. Embora `crates/core` seja em grande parte independente de plataforma, o índice NTFS, a integração com o shell e a sandbox de plugins AppContainer dependem das APIs do Windows.

</details>

## Compilar a partir do código-fonte

Requer Windows 10 ou 11, Visual Studio (**Desenvolvimento para desktop com C++** + SDK do Windows; defina `GPUI_FXC_PATH` para `fxc.exe` se necessário) e a versão do Rust fixada em [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Binário de lançamento com LTO completo: `cargo build --locked --profile release -p iris-app --bin iris`
- Sem o host de plugins (apenas explorador + inicializador nativo): adicione `--no-default-features`
- Executar testes: `cargo nextest run --locked --workspace` (ou `cargo test --locked --workspace`)

| Crate | Finalidade |
| --- | --- |
| `crates/core` | Listagem, ordenação, filtragem, pesquisa, Pinyin e motor de índice NTFS independentes de plataforma |
| `crates/formats` | Analisadores de Office, Markdown, EXIF, PDF, codificação e destaque de sintaxe |
| `crates/app` | Interface GPUI, inicializador global nativo, runtime do host de plugins, Configurações e visualizações do Windows |
| `crates/platform` | Camada de SO: operações de arquivo, menus de contexto do shell do Windows, unidades e Lixeira rápida |
| `crates/ui` | Sistema de design e componentes GPUI (temas, ícones, animações, campos de entrada, popups) |
| `crates/indexd` | Serviço opcional do Windows em segundo plano que lê a MFT do NTFS e o Diário de Alterações USN |
| `crates/plugin-api` | Tipos compartilhados da API v1 e auxiliares de transporte de subprocessos (`iris-plugin-api`) |
| `crates/remote` | Suporte a compartilhamento de rede, SFTP e WebDAV |
| `crates/notes` | Analisador de changesets e changelog compartilhado entre "Novidades" e `xtask` |
| `tools/xtask` | Empacotamento de lançamento, geração de licenças, assinatura Minisign e ferramentas i18n de `app.yml` |

## Privacidade, créditos e licença

O Iris **não envia telemetria**. Conexões de rede ocorrem apenas ao abrir os locais de rede/SFTP/WebDAV configurados por você ou ao verificar lançamentos no GitHub (a cada hora quando ativado, ou por meio da sua rota opcional de espelho/proxy personalizada em **Configurações → Sobre → Atualizações**, estritamente protegida por verificação de assinatura Minisign).

**Créditos**: Baseado e grato ao [Arke](https://github.com/Koimsurai/Arke).

**Licença**: **[AGPL-3.0](LICENSE)**. Consulte [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) e [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) para avisos de terceiros e licenças de crates.
