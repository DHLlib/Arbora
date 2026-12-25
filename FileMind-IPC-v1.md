# FileMind 前后端接口契约 v1

本契约定义离线桌面客户端内部的 Vue ↔ Rust 通信。所有调用经 Tauri 2 IPC，无 HTTP 服务、端口或远程账号。接口版本为 1，独立于 SQLite 的 `user_version`。配套 [技术设计](FileMind-Design.md)、[类型定义](contracts/v1/ipc.ts)、[可复用报文](contracts/v1/examples.json)、[基础结构](contracts/v1/index.sql) 和 [目录描述升级脚本](contracts/v2/descriptions.sql)。

**约定优先级。** `ipc.ts` 定义命令名、字段、枚举、必填项与可空性，本文规定语义、授权、时序与错误。修改任何一侧时同时更新另一侧和测试向量。示例中的短 ID 仅用于说明，调用者应将所有 ID 作为不透明字符串。

## 1. 传输与身份

Vue 调用 `invoke(command, { request: { apiVersion: 1, requestId, data } })`。Rust 命令接收单一 `request` 参数，返回 `Result<Success<T>, Failure>`。成功进入 Promise 的 resolve，业务失败进入 reject。两者都回显版本和请求 ID，禁止用空值或成功消息表达失败。无法反序列化、窗口被拒或进程退出导致的非结构化异常属于传输失败，客户端显示“结果未确认”，先查询状态，不能重新发起一次新写入。参考 [Tauri 命令参数与返回错误](https://v2.tauri.app/develop/calling-rust/)。

```json
{
  "request": {
    "apiVersion": 1,
    "requestId": "req-01",
    "data": { "sessionId": "s1", "nodeId": "d1", "cursor": null, "limit": 100 }
  }
}
```

这是 `nodes_children` 的参数。成功返回的 `data` 包含该页的 `revision`、`items` 和 `nextCursor`。同样的调用若会话失效，reject 内容如下。

```json
{
  "apiVersion": 1,
  "requestId": "req-01",
  "error": { "code": "SESSION_CLOSED", "message": "项目已关闭，请重新打开。", "retryable": false }
}
```

| 约定 | 双方行为 |
| --- | --- |
| 命名 | 命令用 snake_case，JSON 字段用 camelCase，事件用 `fm:` 前缀。Rust 枚举使用显式序列化名并按 `op`、`kind`、`state` 等标签解码 |
| 类型 | ID 和游标非空。时间为 UTC RFC 3339。版本与计数为 0 至 2⁵³−1 的安全整数。文件字节数用无符号十进制字符串。`null` 为明确的空值，只有标记 `?` 的字段可以省略 |
| 版本 | 未知请求字段、非法枚举、空白标题或错误格式拒绝。客户端忽略新增的可选响应字段。删除、改义、改变必填性或扩展封闭枚举须升级接口版本。索引格式版本单独管理 |
| 请求去重 | 每次逻辑调用分配唯一 `requestId`。项目写入及主动核对的回执保留至会话结束，打开、关闭、外观写入的回执保留至窗口结束。有效期内以原 ID、命令和参数重试时返回原结果，换用其他参数或写命令返回 `REQUEST_REUSED`。读取和取消任务按任务 ID 查询当前状态。重启后先核对现状 |
| 授权 | Rust 从调用上下文获取窗口身份。首版仅本地主窗口可调用下表命令，按窗口配置 [Tauri 权限清单](https://v2.tauri.app/security/capabilities/)，后端再校验会话与对象归属。前端传来的显示路径不能授予文件访问权 |
| 版本冲突 | `revision` 覆盖项目的可见节点和问题清单。`version` 只针对单一节点或外观配置。`contentVersion` 由后端核对文件身份与实际内容产生。不同范围的版本不能替换使用 |

### 分页及快照

`PageQuery` 首次传 `cursor: null`，`limit` 为 1–500，建议 100。`nextCursor: null` 表示当前快照已读完。游标绑定会话、命令、父节点或查询条件、页大小与结果修订号。范围无效或结果已变化返回 `CURSOR_STALE`，丢弃旧页并从首项重读。禁止用偏移量推断下一页。子项排序按 `(sort_key,id)`，搜索按 `(lower(name),id)`，问题按 ID，未收录项按相对路径。

所有节点均以 `NodeView.name` 展示真实名称，文件含扩展名。根节点在 SQLite 中存相对标记 `.`，返回时取打开的根目录名。用 `parentId === null` 识别根。保留 v1 的 `title`、`titleMode` 字段，`auto` 时标题与名称相同，`custom` 时只在详情中提供原值查看和复制。示例中 `l1` 的旧标题为「论文来源」，外部改名后显示「文献.url」。

`collapsed` 是当前会话的视图状态，重开只展开根节点。纯浏览不改 SQLite、节点版本、修订号或分页游标，也不发送树变更事件。调用方使用命令返回的节点刷新视图。展开目录或带伴生目录的文件会核对下一层；若实际索引变化，按正常核对规则更新版本并通知。

`childCount: null` 表示尚未确定，`0` 表示已核实为空。`scan` 表示子项的扫描状态。`entryOnly` 返回 `excluded`，不会假装目录为空。文件未分配容器且未发生缺失时可返回 `complete` 和 0。`state` 为 `missing`、`inaccessible` 或 `conflict` 时只允许安全读取、核对和适用的修复操作。

`nodes_children`、`childCount` 和 `nodes_search` 按当前可见路径返回结果。确认缺失的主体及其下级在分页前排除，仅伴生目录缺失时排除其下级并保留主体。忽略告警不影响可见性。`node_get` 仍可按原 ID 查询缺失记录和祖先，供查询归属和核对使用。核对结果变化时会更新修订号并发送 `fm:tree-changed`，当前搜索也需刷新。

## 2. 命令清单

表中简写与 [Commands](contracts/v1/ipc.ts) 同名。`Session` 只含 `sessionId`，`Target` 在其上增加 `nodeId`，`Versioned` 再增加 `expectedVersion`。`NodeResult` 为 `{ revision, node }`。每条命令的输入输出均置于前述信封内。

### 项目生命周期

| 命令 | data 入参 | data 成功值 | 行为 |
| --- | --- | --- | --- |
| `shell_menu_get` | `{}` | `ShellMenuState` | 读取当前用户的文件夹和文件夹背景两处入口。返回 supported、enabled、needsRepair |
| `shell_menu_set` | `enabled` | `ShellMenuState` | 仅在用户主动点击后写入或清理本程序拥有的当前用户注册项。路径取当前进程 |
| `project_launch` | `{}` | `(Target + project + warning) 或 null` | 消费原生目录打开请求。首次启动返回 Project，已打开时 project 为空。warning 指示只能定位到上级等情况。无请求返回 null，不接收网页端路径 |
| `clipboard_write` | `Session + nodeIds, text` | `{ nodeIds, system }` | true 写入所选真实路径文本，false 写入顶层对象与伴生目录的文件列表。返回实际选中的节点 ID，system 指示是否写入系统剪贴板 |
| `clipboard_read` | `Session` | `{ nodes, sources }` | 当前会话的文件选择返回核对过身份的节点。外部来源返回临时导入凭证，只复制。两个数组为空表示没有可粘贴文件 |
| `sources_pick` | `kind, multiple` | `{ sources }` | 打开原生选择器。用户取消返回空数组。一次最多 100 个顶层项 |
| `project_preview` | `sourceId` | `ProjectPreview` | 只读探测目录、索引头、备份及根级样本，返回允许的打开方式 |
| `project_pick_open` | `{}` | `Project \| null` | 使用 Windows 原生目录选择器选择根目录，选定后直接打开已有索引或首次绑定，取消返回 null。初始位置为“文档”，不预先展开任意最近项目路径 |
| `project_recent_list` | `{}` | `{ projects: RecentProject[] }` | 按成功打开顺序返回最近的 12 项，最近的在前。每项含 recentId、name、displayRoot 和 ISO 时间 lastOpenedAt |
| `project_recent_open` | `recentId` | `Project` | 从本地记录解析目录，复核项目身份后打开已有索引。目录或索引缺失时返回错误 |
| `project_open` | `previewId, mode` | `Project` | 只接受预览提供的模式，复核根和索引后打开。首层就绪即可返回，可选的 `firstPage` 为根下前 100 项及游标，后台扫描 ID 放入 `activeJobIds` |
| `project_state` | `Session` | `Project` | 获取当前根节点、修订号、只读状态、运行任务和问题数 |
| `project_close` | `Session` | `{ closed: true }` | 前端先处理未保存草稿。后台核对可在批次间关闭，已提交的索引保留。文件变更任务未完成时返回 `INDEX_BUSY` |

原生选择器和拖放事件签发 `Source`。`sourceId` 绑定窗口、对象身份和原始路径，默认 10 分钟有效，`expiresAt` 为准。`previewId` 与 `planId` 默认 2 分钟有效，过期重新预览。已接收任务可保留本次来源访问范围直至终态。来源失效后重新选择。原生路径永不作为前端任意读写参数。

最近项目保存在应用配置目录的独立 SQLite 数据库中，不写入项目索引。仅在项目成功打开后记录或提升顺序，同一路径重用原 `recentId`，最多保留 12 项。目录被移动、删除或不可访问，以及 `.filemind` 缺失时，列表仍保留原记录，`project_recent_open` 返回对应错误，不自动绑定新索引或改写记录。已存在的索引必须与记录中的项目身份一致，否则返回 `SOURCE_CHANGED`，调用方应改用 `project_pick_open` 明确选择目录。原生目录选择期间不持有项目服务状态锁，选择完成后才复核当前状态并直接打开。

| 预览 status | 可返回的 choices | 确认语义 |
| --- | --- | --- |
| `new` | `bind` | 无项目标志。预览后确认按现有布局建树 |
| `ready` | `open, readOnly` | 存在可识别索引。写锁冲突时可以只读打开 |
| `missing, damaged` | `restoreBackup, rebuild, readOnly` 的可行子集 | 仅有有效备份才显示恢复。重建前展示损失说明，保留原件。只读时可使用内存中的目录预览 |
| `newer` | `readOnly` 或空数组 | 不支持的高版本不能写入，不能解析时不开放会话 |
| `foreign` | 空数组 | 用户的同名文件或其他不兼容格式占用内部名称，保留原件 |

没有任何项目痕迹时不能区分首次使用与索引完全丢失。`bind` 同样告知无法推断旧容器关系。只读会话不修改磁盘、索引、折叠状态或执行修复，允许在内存中临时展开。

### 节点与内容

| 命令 | data 入参 | data 成功值 | 行为 |
| --- | --- | --- | --- |
| `nodes_children` | `Target + PageQuery` | `Page<NodeView>` | 只读直接子项。未扫描的 lazy 目录首次请求触发后台扫描，返回当前页与节点状态变化通知 |
| `nodes_search` | `Session + PageQuery + query` | `Page<SearchResult> + partial + coverage?` | 按已索引的真实名称搜索，使用 SQLite 的 `lower` 比较，旧标题不参与。返回含真实伴生目录和扩展名的相对磁盘路径 `relativePath`。定位使用 `nodeId` |
| `directory_info` | `Target` | `DirectoryInfo` | 读取根、普通目录或文件的伴生目录描述，返回项目修订、节点版本和升级标志。身份不符或无法验证时，仅在 `previousDescription` 中保留旧值 |
| `directory_describe` | `Versioned + description + confirmUpgrade? + confirmIdentity?` | `Snapshot + version` | 校验节点版本与目录身份，原子保存或清除描述。发生变化时递增节点版本和项目修订 |
| `node_get` | `Target` | `NodeResult + ancestors` | 祖先 ID 从根到直接父节点。根的祖先为空。用于定位搜索结果 |
| `node_title` | `Versioned + Title` | `NodeResult` | 仅在用户明确确认清除旧标题时发送 `auto`。已无旧值或原样回传旧值时不写入。新增或更改自定义标题返回 `FORBIDDEN`。此命令不会重命名磁盘对象 |
| `node_collapse` | `Versioned + collapsed` | `NodeResult` | 设置本次会话的展开或折叠值。仍校验节点版本。定位到子项可依次展开祖先 |
| `node_open` | `Target + action` | `{ launched: true }` | `open` 交系统打开，`reveal` 定位，`projectBin` 仅可用根节点打开项目回收站。成功只表示请求已提交系统。脚本、可执行项等禁止从 open 启动 |
| `content_read` | `Target` | `DocumentValue` | 返回文本或解析后的网址和内容版本 |
| `content_write` | `Versioned + contentVersion, content` | `NodeResult + DocumentValue` | 同时核对两种版本和内容类型，保存并返回新快照。冲突时保留编辑草稿 |
| `image_preview` | `Target + maxEdge` | `{ mime, base64 }` | 按需生成 PNG 预览。最长边 32–2048 像素，解码或输出超限返回 `UNSUPPORTED_CONTENT` |

搜索分页使用 `nextCursor`，遇 `CURSOR_STALE` 从第一页重新读取。新版返回 `coverage`，按可见索引节点统计待核对、核对中、不完整、已排除的范围（`unscanned`、`scanning`、`incomplete`、`excluded`）。任一非零时 `partial=true`。可见冲突节点 `conflicts` 和待处理告警 `issues`（排除缺失与已忽略记录）单独统计，分页剩余量不影响覆盖判断。

目录描述最长 4096 个 Unicode 标量值，不允许空字符，全空白按清除处理。只读、空值未变或取消均不升级。首次写入非空描述需要用户明确同意 `confirmUpgrade=true`，否则返回 `FORBIDDEN`。建表、切换到 SQLite 第 2 版和保存描述同事务完成。只支持第 1 版的客户端此后无法打开项目，清空描述也不会降级。原描述身份不符时须先核对，替换旧值还需 `confirmIdentity=true`，否则返回 `REPAIR_REQUIRED`。身份不明或状态异常时禁止写入。

编辑器支持 TXT、Markdown、CSV、JSON 的 UTF-8 纯文本，保存保留原 BOM 与换行约定。文本上限 2 MiB，超限提供外部打开。网址限完整 HTTP(S)，上限 8192 个 UTF-8 字节，不直接执行 `.url` 中的附加指令。图片返回纯 Base64，无 Data URL 前缀，压缩后 PNG 上限 2 MiB。预览不覆盖原图。

### 变更、核对与外观

| 命令 | data 入参 | data 成功值 | 行为 |
| --- | --- | --- | --- |
| `change_preview` | `Session + change` | `Plan` | 生成有时限的只读计划，含原位置、目标、伴生目录、后代数及警告。预览不得创建目标 |
| `change_unindexed` | `Session + PageQuery + planId` | `Page<string>` | 分页列出影响范围内未收录的相对路径，供删除确认 |
| `change_commit` | `Session + planId + allowProjectBin?` | `JobRef` | 确认并排队。扫描期间可排入一个文件变更任务，轮到执行时重新核对计划。仅删除时可传 `allowProjectBin: true` 授权系统无法回收时转入项目回收站。重复提交同一已接受计划返回同一任务，禁止重复执行 |
| `job_get` | `JobRef` | `Job` | 当前会话可查受理的变更、主动核对和初始扫描。监听或轮询触发的扫描只保留最近 32 个终态。项目重开后用新会话和原任务 ID 只可查仍需修复且能识别操作类型的任务，其余返回 `NOT_FOUND` |
| `job_cancel` | `JobRef` | `Job` | 返回当前会话任务的取消状态。重复取消不会重复推进序号。不可取消阶段返回 `TOO_LATE`，已缓存终态则返回原终态 |
| `sync_scan` | `Target` | `JobRef` | 文件核对所在目录的第一层，目录按索引模式核对当前分支，根表示全项目。同范围在途请求合并 |
| `issues_list` | `Session + PageQuery + filter?` | `Page<Issue>` | 默认 `active` 按 ID 分页读取未忽略的身份冲突、访问异常、操作中断和索引问题。显式传 `missing` 只读当前缺失记录。游标按类别隔离，切换类别时从首页开始 |
| `issue_ignore` | `Session + issueId` | `Snapshot`（`revision`） | 兼容旧客户端，新版界面不调用。将指定告警持久化为已确认忽略。校验会话和 `issueId`，不存在时返回 `NOT_FOUND`。在事务内更新并推进 `project.revision`，随后发送 `fm:issues-changed` |
| `appearance_get` | `{}` | `Appearance` | 读取本机应用设置，与项目关闭无关 |
| `appearance_set` | `expectedVersion, theme, backgroundOpacity` | `Appearance` | 主题取 system、light、dark、forest。背景不透明度为 0–1，默认 1，不改变文字不透明度 |

普通缺失沿用 `issues.reason='missing'` 记录当前状态。同一主体或伴生目录持续缺失时复用原记录，重新核实存在后删除该行。新增可选响应字段 `project_state.missingCount` 汇总全项目缺失项，包含旧客户端已忽略的缺失记录。核对不写入用户忽略标记。旧客户端可跳过此字段。

打开「目录状态」时按需读取问题。用户展开缺失汇总后才发送 `filter='missing'`。桌面每次请求 50 条，项目修订变化时丢弃旧页和在途响应。原有 `paths_json` 提供路径时保留其内容，否则按索引父链和实际伴生目录名计算相对路径。读取列表不会探测磁盘、创建目录或修改索引。

`project_state.issueCount`、`fm:issues-changed.count`、`nodes_search.coverage.issues` 和 `issues_list` 的默认分页只统计 `ignored=0 AND reason<>'missing'` 的待处理告警。过滤在分页前完成。其他问题的忽略状态随当前问题保留，问题解决后删除。较早的 v1 库缺少 `ignored` 列时仍在打开事务内补列，默认值为 0。此次调整无需新增列、改写既有问题行或升级索引格式。

## 3. 变更意图与提交规则

| change.op | 必填字段（不含 op） | 预检及完成效果 |
| --- | --- | --- |
| `create` | `parentId, draft, conflict` | 新建目录、文本、Word、Excel、PPT 或网址。仅 `kind='text'` 接受可选的 `text` 和 `format`，格式为 `txt`（默认）、`md`、`csv` 或 `json`，扩展名按格式生成。省略正文或给空串均新建空正文，非字符串和无效格式返回 `INVALID_ARGUMENT`。正文按 UTF-8 计上限 2 MiB，超限返回 `UNSUPPORTED_CONTENT`。提交时先写入并同步暂存文件，再移动到目标路径。网址须填 `url`，图片走 import |
| `import` | `parentId, sourceId, indexMode, conflict` | 每次一个顶层项，只复制。文件传 full。目录默认 full，其他模式只影响索引深度。运行中应用目录直接拒绝 |
| `rename` | `nodeId, newName, title, conflict` | `newName` 是含原扩展名的单段名称。根禁止。v1 的 `title` 字段原样回传旧值或传 `auto`，两者均保留原有旧标题。试图同时新增或更改旧标题返回 `FORBIDDEN` |
| `copy` | `nodeId, parentId, conflict` | 项目内复制整个分支，文件含伴生目录。复制件使用新 ID。禁止复制根、复制到自身或后代，不覆盖目标。仅新版前端主动请求时使用 |
| `move` | `nodeId, parentId, beforeId, conflict` | 在目标父节点下插到锚点之前，null 表示末尾。锚点必须是目标直接子项且不能指向自身。禁止移动根或形成环 |
| `trash` | `nodeId` | 仅回收，禁止根。计划必须含实际后代数和未收录数量。用户核对完整清单后才允许确认 |
| `attach` | `nodeId, directoryId` | 将同级普通目录转为文件或网址的伴生目录，原目录节点退出树，子项 ID 保持不变。描述及其目录身份同事务转交伴生目录。目录须为完整索引且核对完成。存在自定义标题、异常或未解决告警时返回 `REPAIR_REQUIRED`，保留原目录信息 |
| `relink` | `nodeId, part, sourceId` | 为缺失或冲突对象指定已确认目标。限制在当前项目、同一物理父目录、类型兼容且未被占用，禁止跨项目写入 |
| `indexMode` | `nodeId, mode` | 只作用于非根目录。已有子项时禁止切为 entryOnly。切到 full 后补齐扫描，不删除真实资料 |

`conflict=fail` 遇同名返回 `NAME_CONFLICT` 与建议名。用户选择保留两者后，以 `keepBoth` 和新请求重新预览，最终名称以 `Plan.to` 为准。用户取消预览则不提交。对于无目标或无伴生目录，相关路径为 null。数量未知时使用 null，不允许删除计划带未知数量进入提交。

计划由后端保存来源、目标、读到的节点版本、同名占用和必要的磁盘身份。`Plan.revision` 用于定位预览时刻。无关分支改变无需让计划失效。提交前及排队执行前重查涉及的对象，相关变化返回 `STALE_PLAN` 或明确的占用错误。删除还需比对清单及未收录项，不能把确认后新增的文件顺带删除。不能可靠复核时中止。

## 4. 事件、任务与重新连接

[事件](https://v2.tauri.app/develop/calling-frontend/) 负载是 `{ apiVersion: 1, data }`，只发给已授权窗口。监听完成后再取快照，缓存这段时间内的消息。事件只通知更新，客户端可随时通过命令重新取数。v1 无需传递整个树或大型二进制流。

| 事件名 | data | 消费规则 |
| --- | --- | --- |
| `fm:launch` | `{}` | 已打开的项目收到定位请求时唤醒前端。订阅后主动调用一次 project_launch，避免丢失启动时的请求 |
| `fm:sources-dropped` | `{ sources, position? }` | 只发给接收拖放的窗口。`position` 为窗口物理像素坐标，用于定位画布暂存卡片。连线选定父节点后才调用 `change_preview` |
| `fm:tree-changed` | `sessionId, revision, origin, changedIds, parentIds, removedIds, reset` | changedIds 重取，parentIds 重读子页，removedIds 移出缓存。总 ID 超过 500 时置 reset 并清空三数组 |
| `fm:job-changed` | `Job` | 按 sessionId、jobId 和递增 seq 去重。进度最多每秒 10 次，终态立即发出。丢消息可用 job_get 核对，过期的后台扫描可通过 project_state 刷新现状 |
| `fm:issues-changed` | `sessionId, revision, count` | `count` 为待处理告警数，不含普通缺失。更新问题数，按需重新分页。不得推进树的消费游标 |
| `fm:appearance-changed` | `Appearance` | 按本机设置版本去重，刷新主题变量并重绘可见画布 |

每次项目修订提交后必发一条树事件，只有问题清单发生变化时也发送空 ID 数组。消费者丢弃旧会话和已消费的树版本。发现修订跳号、reset 或任务成功版本迟迟未收到时，读取 `project_state` 并重新获取当前可见分页。恢复焦点时核对修订号。命令结果与事件可能先后倒置，不能依赖送达顺序。

```text
queued → running → committing → succeeded
queued / running → cancelling → cancelled
queued / running / committing → failed
running / cancelling / committing → needsRepair
```

- `processed` 统计已检查的条目，`total` 未知为 null。进度 100% 也不能代替终态。`seq` 在单任务内递增。
- 取消与提交通过同一个状态切换点竞争。进入 committing 后不再接受取消。暂存清理及补偿成功才返回 cancelled 或 failed。无法确认磁盘最终状态进入 needsRepair 并登记问题。
- `resultNodeId` 在成功时指向新建、导入或更新的节点。删除后指向父节点，`projectBin` 表示是否使用了项目回收站。扫描时指向扫描根。失败和需修复状态的 `error` 采用统一 Fault。调用端在成功后展开目标父节点并选择结果。
- 同一会话中，重复提交已受理的 `planId` 始终返回原 `JobRef`，即使换了请求 ID 或计划已过预览有效期。任务执行结果另查 `job_get`。内容写入重试返回第一次保存的结果，需要最新正文时重新读取。
- 关闭项目后不再提供已结束任务的历史查询。重开先核对操作记录和磁盘，未解决的问题可查 `issues_list`。旧客户端查询原任务收到 `NOT_FOUND` 时应刷新项目状态和受影响节点，不能据此判断写入失败或重新发起写操作。过期的外部来源授权不可复用。
- `REPAIR_REQUIRED` 可能发生在内容已写入、导入目标已可见或系统已回收文件之后。展示具体错误消息并保留编辑内容，核对受影响位置，禁止自动重试。回收中断且无法安全撤回时，通过 `issues_list` 的 `interrupted` 告警提供可核对的项目内相对路径。

## 5. 错误处理

`error.code` 决定分支逻辑。`message` 用于本地显示。`retryable=true` 表示条件改变后可重新尝试，不授权自动重放。已失败的调用采用新请求 ID，曾经成功受理但响应丢失则使用原 ID 查询或重试。

| code | 客户端处理 |
| --- | --- |
| `UNSUPPORTED_VERSION`、`INVALID_ARGUMENT`、`REQUEST_REUSED` | 核对版本、类型、名称和请求 ID，修正后再发 |
| `FORBIDDEN`、`OUTSIDE_ROOT`、`UNSAFE_LINK`、`CYCLE` | 停止操作，说明范围或结构限制，禁止自动放宽权限 |
| `SESSION_CLOSED`、`SOURCE_EXPIRED`、`PLAN_EXPIRED` | 重开项目、重新选择来源或重新预览 |
| `STALE_PLAN`、`STALE_VERSION`、`CURSOR_STALE` | 重新取数，保留草稿和选择。范围变化后再次确认 |
| `NOT_FOUND`、`SOURCE_CHANGED`、`CONTENT_CHANGED` | 核对位置和内容，保留本地编辑，避免直接覆盖 |
| `NAME_CONFLICT` | 显示建议名，选择保留两者或取消 |
| `RUNNING_APP`、`FILE_IN_USE` | 提示关闭相关应用后重试。拒绝该顶层项，不提供绕过按钮 |
| `ACCESS_DENIED`、`DISK_FULL`、`IO_ERROR` | 显示失败范围，条件恢复后可重新预览 |
| `NO_HANDLER`、`UNSUPPORTED_CONTENT` | 提供定位，安全类型允许外部打开 |
| `READ_ONLY`、`INDEX_INVALID`、`INDEX_BUSY`、`REPAIR_REQUIRED` | 根据原因只读查看、等待、恢复备份或核对受影响分支 |
| `TRASH_UNAVAILABLE`、`TOO_LATE`、`INTERNAL` | 分别停止删除、继续跟踪任务、核对最终状态。不得静默改用永久删除 |

## 6. 联调场景与验证

以“毕业设计”为根。`s1` 为会话，`d1` 为“核心代码”。[联调样本](contracts/v1/examples.json) 固定了从导入预览、确认、进度、分支发布到重新读取的消息，以及运行中应用拒绝、外部改名和正文冲突。前后端以相同样本校验，拒绝把任务受理误当成成功。

在项目根目录运行 `python contracts/v1/check.py`，使用 Python 标准库和 SQLite 创建隔离的内存数据库，核对文档、示例及数据库不变量。再运行 `python contracts/v1/check.py --tsc tsc`，使用本机的 TypeScript 5.9 编译器严格检查正反例。也可向 `--tsc` 传入 `typescript/lib/tsc.js` 的绝对路径，由 Node 执行。测试不需要启动应用或访问用户资料。

Rust 实现阶段必须让同一组 JSON 通过 serde 往返测试，并对真实 Windows 文件、拖放、监听、回收站、断电恢复与 WebView2 离线安装做集成验收。当前契约测试不替代这些验证。
