# Arbora 商店发行准备

本轮按 Windows x64、Mac App Store、原生 HarmonyOS 电脑及二合一设备准备。对外名称为 Arbora。商店名称可用性、开发者主体、市场和价格尚未确认。这里只做本地构建和验证，不创建商店记录，不提交审核。

| 平台 | 当前可验证的内容 | 放行前最重要的条件 |
| --- | --- | --- |
| Microsoft Store | P8 的 MSIX 预览包、解包校验和 Windows 程序运行验证 | 用正式身份验证已安装的商店包，覆盖升级、卸载、文件操作和 WebView2 |
| Mac App Store | 独立的 App Sandbox 试验配置 | 在 Mac 上完成目录授权、重启、撤权和重新授权测试 |
| HarmonyOS PC / 2in1 | 目录读写试验方案和共用样本 | 在目标设备证明能原地、安全地维护同一份 SQLite 地图，再确定移植路线 |

[中文文案、截图说明、审核步骤和隐私核对项](store-listing.zh-CN.md)与[桌面适配现状](platforms.md)分开维护。首发建议先完成 Windows 商店包的安装测试，同时验证另两端的文件权限。

### 本轮验证范围

Windows 预览包通过 MakeAppx 10.0.26100.9457 的打包、解包和内容比对。解包后的程序在独立配置中启动，设置页没有资源管理器菜单。演示目录完成布局、搜索、多选和卡片操作，产生六张 1600 × 900 截图。另用共用样本保存正文和描述，分别验证退出后按原路径重开和从最近项目重开，离线检查通过，检查前后索引逐字节一致。此处未验证正式签名或系统安装。Mac 只核对了配置和权限清单，鸿蒙尚未编译或运行。

## 三端共用的验收样本

只在独立测试目录中操作。电脑端有 Python 3 即可生成样本。目标设备无需安装 Python，可以从开发机复制样本，验收后将**整个目录连同隐藏索引**复制回来离线检查。保留两份不同目录下的同名文件。

1. 在空白工作位置执行 `python -B scripts/store-sample.py create "验收样本"`。已有同名目录时脚本会停止。也可直接解压素材包中的全新样本。
2. 从应用内选择「验收样本」。展开「设计 甲」「设计 乙」，分别确认两个「说明.txt」的内容。将根目录的「项目记录.md」正文改为「已确认」，保存。
3. 给根目录写入描述「验收目录」，确认首次索引升级。完全退出，再启动应用，从最近项目重开，核对刚才保存的正文和目录描述。
4. 正常关闭项目，执行 `python -B scripts/store-sample.py check "验收样本"`。脚本只读检查磁盘正文、同名文件归属、根目录描述、索引格式及 SQLite 一致性。检查失败时保留现场，切勿手动删除 SQLite 日志。

样本校验只能证明已保存的内容。仍需单独验证系统授权、目录被替换、同名冲突、外部变更通知、跨目录导入、系统打开及回收。拒绝访问时保留原件和已有索引，不把无权限解释为空目录。

## Microsoft Store

### 本地预览

安装项目构建依赖后，使用 Windows x64 Rust 工具链和 Windows SDK 的 MakeAppx。也可从[微软 SDK BuildTools](https://www.nuget.org/packages/Microsoft.Windows.SDK.BuildTools/)取得完整的 x64 工具目录。仓库不会自动安装 SDK。

```powershell
.\scripts\build-msix.ps1 -Preview -MakeAppx "C:\path\to\x64\makeappx.exe"
```

[打包脚本](../scripts/build-msix.ps1)调用 Tauri 构建 `store-msix` 版，使用[清单](../src-tauri/msix/AppxManifest.xml)和现有图标生成三个尺寸。MakeAppx 打包、解包，逐文件比对 SHA-256 并检查意外文件。输出 `release/Arbora-Preview-1.0.0.0-x64-unsigned.msix`。

- `FileMind.LocalPreview` 是沿用开发代号的本地测试身份，展示名称为 Arbora。包版本 `1.0.0.0` 仅供预览清单使用，产品仍为 `0.1.0`。预览包未签名，不直接交给用户安装，不提交商店。
- 预览清单目标为 Windows Desktop x64，声明的最低版本为 10.0.19041.0。最终支持范围需用实机结果确定。包内有 WebView2Loader，仍依赖系统的 WebView2 Runtime。没有运行时、没有网络的干净机器也需测试。
- 独立安装版继续注册资源管理器菜单。MSIX 不执行 NSIS 安装钩子，商店构建关闭注册表菜单的读取和修改。后续按[微软的打包应用资源管理器集成方式](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer)另行验证菜单扩展及共存行为。
- 使用 [Win32 全信任清单](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-manual-conversion)，仅声明 `runFullTrust`。按[受限能力说明](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/app-capability-declarations)准备审核理由。不能把解包执行等同于在包身份下运行。

### 确定主体之后

1. 在 Partner Center [保留名称](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/reserve-your-apps-name?pivots=store-installer-msix)，核对显示名并读取 Identity Name、Publisher 和 Publisher Display Name。若显示名改变，同步修改清单和应用内品牌。
2. 用同一脚本，改用 `-IdentityName`、`-Publisher`、`-PublisherDisplayName`、`-PackageVersion` 四个参数替代 `-Preview`。版本需递增，按[商店版本规则](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/package-version-numbering?pivots=store-installer-msix)保留第四段为 0。脚本不接触账号凭据，无法验证名称归属。
3. 通过受信测试签名或商店测试渠道验证真实安装。测试样本、中文路径、普通权限、只读目录、两种发行版并存、升级和卸载。确认用户文件及其 `.filemind` 未被卸载程序删除。运行 [Windows App Certification Kit](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements)。
4. 按[微软签名说明](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options)走商店签名流程。若改走[独立 EXE 渠道](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msi/app-package-requirements)，须另备离线静默安装、所有 PE 可信签名和固定版本的 HTTPS 直链。现有 P8 安装器及主程序未签名。

## Mac App Store

普通 Mac 构建配置保持不变。仅在 Mac 上构建[独立试验版](../src-tauri/tauri.mas-probe.conf.json)，使用单独的测试标识、[本机临时签名](https://v2.tauri.app/distribute/sign/macos/)和[最小权限](../src-tauri/mas/SandboxProbe.plist)。

```sh
npm run tauri -- build --config src-tauri/tauri.mas-probe.conf.json --bundles app
codesign --verify --strict --verbose=2 src-tauri/target/release/bundle/macos/Arbora.app
codesign -d --entitlements :- src-tauri/target/release/bundle/macos/Arbora.app
```

- 先确认签名实际包含 App Sandbox 与用户选择文件读写两项权限。用系统目录选择器选择样本，验证创建 `.filemind`、枚举子目录、SQLite 事务及同目录临时文件改名。
- 当前最近项目记录保存路径，尚未实现跨会话的安全作用域书签。按[苹果文件访问指南](https://developer.apple.com/documentation/security/accessing-files-from-the-macos-app-sandbox)验证持久授权。书签只保存在应用私有目录，按需激活与释放，失效时请用户重新选择原目录。不能把机器相关的授权信息写入共享地图。
- 单独验证导入第二个目录、剪贴板、Finder 定位和移入废纸篓。重点检查当前依赖的 `open` 与 `osascript`，沙盒受限时优先用原生接口。
- 通过以上验收后再配置正式 App ID、团队、分发证书、描述文件和签名安装包。核对[审核指南 2.4.5](https://developer.apple.com/app-store/review/guidelines/)和 [Tauri 商店分发流程](https://v2.tauri.app/distribute/app-store/)。试验配置不包含正式分发凭据。

## 原生 HarmonyOS 电脑及二合一设备

按华为[PC/2in1 设备分发说明](https://developer.huawei.com/consumer/cn/doc/App/agc-help-release-app-devicetype-0000002271592112/)和[电脑适配要求](https://developer.huawei.com/consumer/cn/doc/harmonyos-faqs/appgallery-kit-faq-0013/)准备。现有 [Tauri 桌面目标](https://v2.tauri.app/blog/tauri-20/)没有列出 HarmonyOS。先用 DevEco Studio 做最小原生试验，保留复用现有核心和画布的选择。当前没有可安装的鸿蒙包。

| 先验证的行为 | 通过条件 |
| --- | --- |
| 选择项目 | 系统选择器能授权整个测试目录。分别记录普通本地文档、媒体位置的目录枚举和读写结果，避免仅对单个文件有效。 |
| 持久授权 | 验证应用重启、设备重启、撤权和重新授权。参考[华为文件授权说明](https://developer.huawei.com/consumer/cn/doc/harmonyOS-faqs/faqs-local-file-manager-71/)，区分 URI 类型和目标设备支持范围。 |
| 原地维护索引 | 验证授权位置能创建、关闭并再次打开 SQLite 文件，支持锁、日志、提交、回滚和同目录无覆盖改名。用第二个连接检查并发写入。不得以复制到私有沙盒后成功写入代替原目录测试。 |
| 文件管理 | 验证外部改名、目录监听或手动核对、拒绝访问、外部打开和回收。无法安全回收时保留原件。 |
| 电脑与二合一交互 | 分别在键鼠和触控下验证展开、平移、框选、拖放、聚焦、窗口缩放及布局切换。 |

先用临时数据库验证文件能力，待接入 Arbora 索引后再跑共用样本的完整校验。若原地 SQLite 或授权机制不可行，先评估对共享地图的影响，再决定产品取舍。最后按[鸿蒙应用打包签名流程](https://developer.huawei.com/consumer/cn/doc/harmonyOS-guides/ide-publish-app/)准备发行包和独立的电脑端素材。
