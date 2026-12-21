# FileMind

FileMind 将本地文件夹呈现为单向思维导图。普通目录直接容纳子节点，文件和网址通过索引登记的伴生目录容纳子节点。真实资料始终保存在本地。

当前仓库处于 Windows 第一版开发阶段，尚不是已验收的安装产品。

## 已实现代码

- Vue 3 + TypeScript + Pinia 主窗口，Canvas 2D 导图、搜索、缩放、折叠和分支拖动。
- 根目录绑定、现有文件扫描、节点标题、目录、文本、Word、Excel、PPT 和网址创建。
- 文本及 HTTP(S) 网址编辑、图片缩略图、系统打开和资源管理器定位。
- 外部复制导入、按需索引、同名保留两者、跨父移动及循环检测。
- 文件伴生目录、已有普通目录的显式关联、回收站删除和未收录项目清单。
- 文件身份核对、外部改名跟随、文本写入冲突检测、运行中应用目录拒绝。
- 四套配色入口及背景不透明度设置，应用配置与项目索引分离。

Rust 端包含覆盖伴生目录、目录关联、移动、外部改名和删除过期的 5 个隔离测试，均已通过。Tauri 开发窗口已能启动，WebView2 拖放和安装包仍需单独验收。

## 环境

- Windows 10/11 x64。
- Node.js 22.12 或更新版本，本机使用 Node.js 24。
- Rust stable。正常环境可使用 rustup 提供的默认 Windows 工具链。
- Microsoft Edge WebView2 Runtime。

本仓库的 `.tools` 目录包含当前机器的本地 GNU 工具链和 Zig C 编译器包装器，已被 Git 忽略。它不是其他电脑必须下载的依赖。使用本地工具链启动时，开发数据和 WebView2 配置写入 `.tools/app-data`，避免依赖当前机器管理员目录的特殊权限；正式构建仍使用 Windows 标准应用数据目录。

## 启动

```powershell
npm install
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/dev.ps1
```

也可以在正常安装 Rust 的环境直接运行：

```powershell
npm run tauri dev
```

只启动前端可使用 `npm run dev`。浏览器没有原生文件权限，页面会提示通过桌面应用选择本地目录。

## 验证

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify.ps1
```

脚本依次执行前端生产构建、布局测试、契约正反例、SQLite 不变量和 Rust 隔离测试。`Bypass` 只应用于这一次项目脚本进程，不修改系统执行策略。仅验证当前可运行的前端及契约时使用 `-SkipNative`，该选项会在结果中留下明确的未验证范围。

Rust 测试只使用项目内 `target/filemind-tests` 下的随机隔离目录。回收站 UI 的实际验收仍应在可丢弃的测试目录中手动进行，不要指向用户资料。

## 设计依据

- [产品需求](FileMind-PRD.md)
- [技术与安全设计](FileMind-Design.md)
- [IPC v1 接口契约](FileMind-IPC-v1.md)
- [TypeScript 线格式](contracts/v1/ipc.ts)
- [SQLite 索引结构](contracts/v1/index.sql)

SQLite 设计取代 PRD 中的 JSON 存储示例。原生选择器和拖放只授予短期来源凭证，前端不能提交任意路径让后端读写。

## 尚待验收或实现

- WebView2 拖放、桌面完整交互及安装包验证。
- 损坏索引的备份恢复、只读打开、按磁盘重建和缺失对象重新关联。
- 异常退出后的任务恢复、十万节点实测及完整 PRD 验收矩阵。

## Git 约定

仓库已初始化。功能分支为 `feat/windows-v1`，当前没有提交或远程。提交和推送均需单独确认。
