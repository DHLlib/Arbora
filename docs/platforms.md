# FileMind 桌面文件系统适配

平台入口位于 [main.rs](../src-tauri/src/main.rs)、[Windows 实现](../src-tauri/src/platform/windows.rs) 和 [Unix 实现](../src-tauri/src/platform/unix.rs)。扫描、变更计划、恢复和 SQLite 表结构共用。下表描述实现路径，Linux 和 macOS 的桌面行为还需要在真机验收。

| 能力 | Windows | Linux | macOS |
| --- | --- | --- | --- |
| 选择根目录 | 原生目录树 | rfd 文件夹选择器，需桌面门户及可用后端 | rfd 原生面板 |
| 枚举及通知 | Win32 目录记录、notify | 标准库目录枚举、inotify | 标准库目录枚举、FSEvents |
| 会话互斥 | 按目录身份命名的全局互斥量 | 打开项目目录并持有非阻塞排他 flock | 同 Linux |
| 同卷发布与回滚 | MoveFileW | renameat2 配合 RENAME_NOREPLACE | renamex_np 配合 RENAME_EXCL |
| 打开和定位 | 系统关联应用、Explorer | 系统关联应用、gdbus 调用 FileManager1.ShowItems | 系统关联应用、open -R |
| 回收 | IFileOperation 与回收确认 | gio trash | 通过系统 osascript 调用 NSFileManager 的废纸篓接口 |
| 双击间隔 | GetDoubleClickTime | GTK 设置，读取失败用 400 毫秒 | AppKit NSEvent，读取失败用 500 毫秒 |

Unix 复用已有 rfd、notify 和 open。直接依赖 libc 以调用平台文件接口。Linux 桌面需有可用的 GTK 3、WebKitGTK、D-Bus 和关联应用。定位接口不可用时打开父目录。系统回收命令缺失或目标卷不支持回收时，只有本次提交显式授权 `allowProjectBin=true` 且原对象和完整清单仍匹配，才可移入项目内 `.filemind-recycle`。否则保留原件或进入待修复流程。没有永久删除用户文件的降级路径。

## 名称、身份和覆盖范围

- Windows 保留原有大写名称键。Linux 和 macOS 按真实 UTF-8 名称逐字匹配，搜索路径使用平台分隔符。在大小写敏感卷上，`A.txt` 和 `a.txt` 独立存在。在大小写不敏感或 Unicode 等价的卷上，实际名称占用由文件系统裁决。已有目标会阻止无覆盖移动，包括只改大小写时仍指向原件的目标。
- Unix 支持尾点等可表示的名称。v1 的名称和伴生目录约束仍排除冒号、反斜杠和路径分隔符。非 UTF-8、控制字符、纯空白、保留前缀下的未知名称（如 `.filemind-notes`）、链接、特殊文件和读取失败会使枚举结果为 `incomplete`。不会通过替换字符、截断或改名把它们写进索引。修正外部条目后重新核对可清除覆盖告警。
- 枚举和监听共用内部名称清单，包含 `.filemind`、其 SQLite 日志和共享内存文件、旧版 `.filemind.json`、项目回收站、带六位字母数字随机后缀的暂存目录和带任务 UUID 的回收暂存目录。已知 Office 文档的所有者临时文件也不收录。监听注册失败时沿用定期核对。
- Unix 身份使用 `unix:平台:设备号:inode[:创建时间]`，路径和打开的文件使用同一规则。硬链接共享身份，原名称优先。候选不唯一时保留冲突，避免把旧记录分给任意一个名称。卷不提供创建时间时，设备号和 inode 在对象删除后有重用风险。进程检查也只能看到系统允许查询的可执行路径。
- 跨 Windows 和 Unix 复制项目时，打开事务会按目标平台重算主体和伴生目录名称键，保留原名、节点 ID 和旧标题。发生键冲突时回滚并返回 `NAME_CONFLICT`。原身份不作为新平台的同一对象证据。最近项目在打开前复核项目 ID 和索引文件身份。Unix 文件描述符不能阻止外部进程换名，路径校验与系统调用之间仍可能发生并发变化。
- Unix 移动不支持跨卷，也不在不支持无覆盖原语的卷上退回普通改名或复制后删除。另行发起的导入仍先复制到项目卷再发布。目录锁是协作锁，不能阻止其他应用写入。网络盘的锁、身份稳定性和原子移动语义需要按卷验证。

## 隔离验证

[原生桌面检查](../.github/workflows/desktop.yml)可手动触发，也在匹配的拉取请求上运行。Ubuntu 和 macOS 分别构建前端、运行查询与契约检查、在目标系统测试平台适配、描述和文本编辑，然后尝试打包 deb 或 app。原生构建成功后仍应完成以下交互验收。鸿蒙 PC 尚未接入本轮适配。

在目标平台、仓库根目录运行 `cargo test --manifest-path src-tauri/Cargo.toml platform_tests::`。测试使用临时目录，不启动系统回收或关联应用。跨卷测试需要把 `FILEMIND_TEST_OTHER_VOLUME` 指向与系统临时目录不同卷上的可写测试目录。未设置时该用例跳过实际移动。另可运行 `change::recovery_tests::fallback_checks_nested_changes_and_accepts_unchanged_bundle` 检查项目回收站授权后的清单复核。

桌面验收请使用可丢弃的项目和文件。

1. 选择根目录、取消、重开最近项目，在第二个进程尝试打开同一项目。替换最近项目索引后确认拒绝误开。
2. 分别用大小写敏感卷和默认 macOS 卷检查大小写、尾点、硬链接、循环链接、不可读取的子目录和不支持的名称。确认真实路径、搜索和覆盖告警一致。
3. 在外部改名或替换文件，检查监听和手动核对。预览移动后抢先创建目标，确认源与目标内容均保留。
4. 检查打开、定位和双击。分别测试可用与不可用的系统回收站，检查未授权时原件保留、授权后项目回收位置，以及文件与伴生目录一起恢复。
