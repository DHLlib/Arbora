<p align="center">
  <img src="src-tauri/icons/icon.png" alt="" width="88" height="88">
</p>

<h1 align="center">Arbora</h1>

<p align="center">
  <strong>把本地文件夹展开成思维导图，直接在图上整理和编辑文件。</strong>
</p>

<p align="center">
  <a href="src-tauri/tauri.conf.json"><img alt="preview 0.1.0" src="docs/images/badges/version.svg"></a>
  <a href="docs/platforms.md"><img alt="Windows x64" src="docs/images/badges/windows.svg"></a>
  <a href="src-tauri/Cargo.toml"><img alt="Tauri 2" src="docs/images/badges/tauri.svg"></a>
  <a href="package.json"><img alt="Vue 3" src="docs/images/badges/vue.svg"></a>
  <a href="contracts/v1/index.sql"><img alt="SQLite 3" src="docs/images/badges/sqlite.svg"></a>
</p>

<p align="center">
  <strong>简体中文</strong> · <a href="README.en.md">English</a>
</p>

打开一个已有文件夹，就能在同一张画布上查看多个目录，按文件名搜索，或者把一组文件拖到新的位置。Arbora 沿用磁盘上的文件名和格式。项目根目录中的 `.filemind` 保存索引，脚本和 AI 工具也可以只读查询这份地图。

![城市影像展的纵向布局。策展方案、摄影作品、采风笔记、视觉设计和开幕活动并排展示，各自的子项向下缩进。](docs/images/map-zh.png)

## 从一份笔记开始

在上面的「城市影像展」里，`采风笔记.md` 和四个文件夹并排。展开笔记，就能找到走访路线、人物访谈和现场照片。双击笔记可以直接修改正文，同时对照下方的资料。

文件和网址都能拥有子项。Arbora 用一个普通文件夹存放这些资料，称为**伴生目录**。导图把资料挂在对应的文件下，资源管理器仍能按实际路径访问它们。

![深色模式下打开采风笔记的 Markdown 编辑卡片，走访路线、人物访谈和现场照片仍显示在下方。](docs/images/edit-zh.png)

## 第一次使用

1. 在 Windows 10 或 11 x64 上启动 Arbora。已有安装包可运行 `Arbora-<版本>-Windows-x64-Setup.exe`。使用便携版时，请完整解压 ZIP，再运行 `Arbora.exe`。也可以按下文从源码启动。
2. 点击「选择根文件夹」，选一个本地项目。Arbora 先显示根节点和已加载的直接子项，再在后台核对文件变化。
3. 单击节点展开或收起，双击打开卡片。按 `Ctrl + F` 搜索，选中结果即可定位。按住右键拖动画布，滚动鼠标滚轮缩放。

**切换到截图中的布局**　点击画布右下角的「智能布局」，选择「纵向布局」。根节点算第一级，第二级的文件和目录按原顺序各占一列，列数不限，连线接到节点顶部。第三级起在所属列内逐级缩进。窗口变窄也不换行，可以平移画布或点击「适合画布」。

| 想做的事 | 操作 |
| --- | --- |
| 比较目录 | 在智能、横向、纵向、紧凑、混合五种布局间切换。重新打开项目时默认使用智能布局 |
| 批量整理 | 在空白处拖动框选，或用 `Ctrl` 点选、`Shift` 选择同级范围。把选中项拖到目标节点，核对后确认移动 |
| 编辑或打开文件 | 双击 TXT、Markdown、CSV、JSON 可编辑纯文本，按 `Ctrl + S` 保存。点击卡片上的「↗」用系统关联程序打开支持的文件 |
| 核对外部修改 | 在资源管理器中改动文件后，Arbora 会自动核对。按 `F5` 可主动刷新所选范围 |

> **文件操作会影响磁盘上的原件。** 切换布局只改变显示方式。重命名、移动、保存和回收会改动实际文件。`.filemind` 记录当前结构、排序、关联和目录描述，不保存文件正文或历史版本。重要资料请另行备份。

## 让脚本和 AI 查询文件地图

用 Arbora 打开过项目后，在仓库根目录运行以下命令。把示例路径换成包含 `.filemind` 的项目目录。需要 Python 3.9+ 和 SQLite 3.37+，只使用 Python 标准库。

```powershell
python -B tools/filemind_map.py "D:\资料\城市影像展" children --limit 20
python -B tools/filemind_map.py "D:\资料\城市影像展" search "访谈"
python -B tools/filemind_map.py "D:\资料\城市影像展" issues
```

[查询工具](tools/filemind_map.py)输出 UTF-8 JSON。`parentId` 表示导图中的归属，`relativePath` 给出磁盘上的相对路径。查询只读取上次收录的索引，不读取正文，也不触发扫描。收录尚未完成时，搜索结果可能不完整。详见[查询示例与覆盖范围](docs/ai-map.md)。

## 从源码启动

Windows 需要 Node.js 22.12+（建议 24）、Rust stable、对应的 C++ 构建工具和 Microsoft Edge WebView2 Runtime。Linux 和 macOS 已有平台适配和打包配置，仍待原生桌面验收。详见[平台说明](docs/platforms.md)。

```powershell
git clone https://github.com/DHLlib/Arbora.git
cd Arbora
npm ci
npm run tauri dev
```

在仓库根目录运行以下命令可检查前端并构建 Windows 安装包。输出目录为 `release/`。打包脚本加上 `-IncludeOffline` 会同时生成包含 WebView2 的离线包。

```powershell
npm test
npm run build
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-installer.ps1
```

## 进一步阅读

- [使用与开发手册](docs/guide.zh-CN.md) · [平台差异](docs/platforms.md) · [布局验收记录](docs/p8-validation.md)
- [产品原则](FileMind-Principles.md) · [需求](FileMind-PRD.md) · [技术设计](FileMind-Design.md)
- [IPC 契约](FileMind-IPC-v1.md) · [SQLite 结构](contracts/v1/index.sql) · [目录描述扩展](contracts/v2/descriptions.sql)

FileMind 是 Arbora 的开发代号。已有项目可继续使用原来的 `.filemind`，无需改名或重新导入。
