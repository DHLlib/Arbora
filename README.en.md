<p align="center">
  <img src="src-tauri/icons/icon.png" alt="" width="88" height="88">
</p>

<h1 align="center">Arbora</h1>

<p align="center">
  <strong>Browse and edit your local files on a mind map.</strong>
</p>

<p align="center">
  <a href="src-tauri/tauri.conf.json"><img alt="preview 0.1.0" src="docs/images/badges/version.svg"></a>
  <a href="docs/platforms.md"><img alt="Windows x64" src="docs/images/badges/windows.svg"></a>
  <a href="src-tauri/Cargo.toml"><img alt="Tauri 2" src="docs/images/badges/tauri.svg"></a>
  <a href="package.json"><img alt="Vue 3" src="docs/images/badges/vue.svg"></a>
  <a href="contracts/v1/index.sql"><img alt="SQLite 3" src="docs/images/badges/sqlite.svg"></a>
</p>

<p align="center">
  <a href="README.md">简体中文</a> · <strong>English</strong>
</p>

Open an existing folder to compare several directories, find a file by name, or move a group of files together. Arbora keeps the original names and formats on disk. It stores a SQLite index in `.filemind` at the project root, so scripts and AI tools can query the same map.

![City in Focus in the vertical layout. Curating, Photography, Field notes, Visual identity, and Opening night appear side by side with their contents indented below.](docs/images/map-en.png)

## A note with its own reference material

In the exhibition project above, `Field notes.md` sits alongside four folders. Expand the note to find the walking route, interview transcripts, and site photos. Double-click it to edit the text while keeping those references in view.

Files and web shortcuts can both have children. Arbora stores the children in an ordinary **companion folder** on disk. The map groups them under the file they belong to, and you can still access them by their paths in File Explorer.

![A Markdown card in the dark theme. The route, interviews, and site photos remain visible below the open note.](docs/images/edit-en.png)

## Get started

The desktop interface is currently in Simplified Chinese. The screenshots use English sample files.

1. Start Arbora on Windows 10 or 11 x64. If you have an installer, run `Arbora-<version>-Windows-x64-Setup.exe`. For the portable build, extract the entire ZIP and run `Arbora.exe`. You can also build from source below.
2. Choose **选择根文件夹** (Select root folder) and open a local project. Arbora shows the root and its loaded children while it checks for changes in the background.
3. Click a node to expand or collapse it. Double-click to open its card. Press `Ctrl + F` to search and select a result to locate it. Right-drag to pan and use the wheel to zoom.

**To match the screenshots**, open **智能布局** (Smart) in the lower right and choose **纵向布局** (Vertical). The root is level 1. Each file or folder at level 2 gets its own column, in the original order, with a line connecting to the top of the node. Starting at level 3, children stack and indent within that column. The row never wraps. Pan or choose **适合画布** (Fit to canvas) to see more.

| Task | How |
| --- | --- |
| Compare folders | Choose Smart, Horizontal, Vertical, Compact, or Mixed. Each project opens in Smart mode. |
| Organize a group | Drag on empty space to select a region. Use `Ctrl` to toggle items or `Shift` to select a range of siblings. Drag the group onto a new parent and review the move before confirming. |
| Edit or open files | Double-click a TXT, Markdown, CSV, or JSON file to edit its text. Press `Ctrl + S` to save. Use the ↗ button on a card to open a supported file in its associated app. |
| Check external changes | Arbora watches for changes made in File Explorer. Press `F5` to refresh the selected scope manually. |

> **File operations affect the originals.** Switching layouts only changes the view. Renaming, moving, saving, and recycling act on the files on disk. The `.filemind` index records structure, ordering, relationships, and directory descriptions. It stores neither file contents nor version history. Keep a separate backup of important files.

## Query the map from scripts and AI tools

Open the project in Arbora once. Then run these commands from the repository root, replacing the example path with the directory containing `.filemind`. The reader uses the Python standard library and requires Python 3.9+ with SQLite 3.37+.

```powershell
python -B tools/filemind_map.py "D:\Projects\City in Focus" children --limit 20
python -B tools/filemind_map.py "D:\Projects\City in Focus" search "Interviews"
python -B tools/filemind_map.py "D:\Projects\City in Focus" issues
```

The [read-only CLI](tools/filemind_map.py) returns UTF-8 JSON. Use `parentId` to follow the tree and `relativePath` to locate the file on disk. Queries read the latest indexed state without opening file contents or starting a scan. Results may be incomplete while indexing is in progress. See the [query guide](docs/ai-map.md) for coverage and pagination.

## Build from source

On Windows, install Node.js 22.12+ (24 recommended), stable Rust, the C++ build tools for your Rust toolchain, and Microsoft Edge WebView2 Runtime. Linux and macOS have platform adapters and packaging configurations. Native desktop testing is still pending on both. See [platform notes](docs/platforms.md).

```powershell
git clone https://github.com/DHLlib/Arbora.git
cd Arbora
npm ci
npm run tauri dev
```

To run frontend checks and build the Windows installer, run the following from the repository root. Packages go into `release/`. Add `-IncludeOffline` to the installer command to also build a package that includes WebView2.

```powershell
npm test
npm run build
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-installer.ps1
```

## Further reading

The detailed guides are in Simplified Chinese.

- [User and developer guide](docs/guide.zh-CN.md) · [Platform notes](docs/platforms.md) · [Layout benchmarks](docs/p8-validation.md)
- [Product principles](FileMind-Principles.md) · [Requirements](FileMind-PRD.md) · [Technical design](FileMind-Design.md)
- [IPC contract](FileMind-IPC-v1.md) · [SQLite schema](contracts/v1/index.sql) · [Directory descriptions](contracts/v2/descriptions.sql)

FileMind is Arbora’s development name. Existing projects can keep their `.filemind` index without renaming or reimporting anything.
