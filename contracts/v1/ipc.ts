/**
 * FileMind v1 · Vue ↔ Tauri Rust 的 JSON 线格式。无运行时依赖。
 * 字段约束、命令权限、重试及状态迁移见 ../../FileMind-IPC-v1.md。
 */
export type Id = string
export type Revision = number
export type NodeKind = 'directory' | 'text' | 'docx' | 'xlsx' | 'pptx' | 'image' | 'url' | 'file'
export type IndexMode = 'full' | 'lazy' | 'entryOnly'
export type Theme = 'system' | 'light' | 'dark' | 'forest'

export interface NodeView {
  nodeId: Id
  parentId: Id | null
  kind: NodeKind
  /** v1 兼容值。custom 只在详情中用于查看和复制旧标题。 */
  title: string
  titleMode: 'auto' | 'custom'
  /** 真实名称，含文件扩展名。根为当前打开的目录名。 */
  name: string
  container: string | null
  version: Revision
  state: 'ok' | 'missing' | 'conflict' | 'inaccessible'
  /** 仅表示当前会话的展开状态，不能据此推断地图版本变化。 */
  collapsed: boolean
  childCount: number | null
  indexMode: IndexMode
  scan: 'unscanned' | 'scanning' | 'complete' | 'excluded' | 'incomplete'
}
export interface SearchResult extends NodeView {
  /** 项目根目录下的相对磁盘路径，仅用于显示。 */
  relativePath: string
}
export interface Coverage {
  unscanned: number
  scanning: number
  incomplete: number
  excluded: number
  conflicts: number
  issues: number
}
export interface DirectoryInfo extends Snapshot {
  version: Revision
  description: string
  previousDescription: string | null
  needsUpgrade: boolean
}
export interface Session { sessionId: Id }
export interface Target extends Session { nodeId: Id }
export interface Versioned extends Target { expectedVersion: Revision }
export interface Snapshot { revision: Revision }
export interface Project extends Session, Snapshot {
  projectId: Id
  root: NodeView
  readOnly: boolean
  activeJobIds: Id[]
  firstPage?: Page<NodeView>
  issueCount: number
  /** 当前缺失的主体和伴生目录数量，不计入待处理告警。 */
  missingCount?: number
}
export interface Source {
  sourceId: Id
  name: string
  kind: 'directory' | 'file'
  displayPath: string
  expiresAt: string
}
export interface RecentProject {
  recentId: Id
  name: string
  displayRoot: string
  lastOpenedAt: string
}
export type OpenMode = 'bind' | 'open' | 'readOnly' | 'restoreBackup' | 'rebuild'
export interface ProjectPreview {
  previewId: Id
  expiresAt: string
  displayRoot: string
  status: 'new' | 'ready' | 'damaged' | 'missing' | 'newer' | 'foreign'
  choices: OpenMode[]
  sampleNames: string[]
  warnings: string[]
}
export interface PageQuery { cursor: string | null; limit: number }
export interface Page<T> extends Snapshot { items: T[]; nextCursor: string | null }
export type Draft =
  | { kind: 'directory' | 'docx' | 'xlsx' | 'pptx'; title: string }
  | { kind: 'text'; title: string; text?: string; format?: 'txt' | 'md' | 'csv' | 'json' }
  | { kind: 'url'; title: string; url: string }
export type Title =
  | { titleMode: 'auto' }
  | { titleMode: 'custom'; title: string }
export type ConflictPolicy = 'fail' | 'keepBoth'
export interface ShellMenuState { supported: boolean; enabled: boolean; needsRepair: boolean }

// 每个意图只作用于一个顶层对象。来源由原生选择器或拖放事件授予。
export type Change =
  | { op: 'create'; parentId: Id; draft: Draft; conflict: ConflictPolicy }
  | { op: 'import'; parentId: Id; sourceId: Id; indexMode: IndexMode; conflict: ConflictPolicy }
  /** 仅 newName 决定磁盘名称。v1 的 title 原样回传，改名保留旧标题。 */
  | { op: 'rename'; nodeId: Id; newName: string; title: Title; conflict: ConflictPolicy }
  | { op: 'move'; nodeId: Id; parentId: Id; beforeId: Id | null; conflict: ConflictPolicy }
  | { op: 'copy'; nodeId: Id; parentId: Id; conflict: ConflictPolicy }
  | { op: 'trash'; nodeId: Id }
  | { op: 'attach'; nodeId: Id; directoryId: Id }
  | { op: 'relink'; nodeId: Id; part: 'self' | 'container'; sourceId: Id }
  | { op: 'indexMode'; nodeId: Id; mode: IndexMode }
export interface Plan extends Snapshot {
  planId: Id
  expiresAt: string
  op: Change['op']
  from: string | null
  to: string | null
  companionFrom: string | null
  companionTo: string | null
  affectedDescendants: number | null
  unindexedCount: number | null
  warnings: string[]
}
export type Content = { kind: 'text'; text: string } | { kind: 'url'; url: string }
export interface DocumentValue { content: Content; contentVersion: string }
export type FaultCode =
  | 'UNSUPPORTED_VERSION' | 'INVALID_ARGUMENT' | 'FORBIDDEN' | 'OUTSIDE_ROOT'
  | 'SESSION_CLOSED' | 'SOURCE_EXPIRED' | 'PLAN_EXPIRED' | 'STALE_PLAN'
  | 'STALE_VERSION' | 'CURSOR_STALE' | 'REQUEST_REUSED' | 'READ_ONLY'
  | 'NOT_FOUND' | 'NAME_CONFLICT' | 'CYCLE' | 'UNSAFE_LINK' | 'RUNNING_APP'
  | 'FILE_IN_USE' | 'ACCESS_DENIED' | 'DISK_FULL' | 'SOURCE_CHANGED'
  | 'CONTENT_CHANGED' | 'UNSUPPORTED_CONTENT' | 'NO_HANDLER' | 'TRASH_UNAVAILABLE'
  | 'INDEX_INVALID' | 'INDEX_BUSY' | 'REPAIR_REQUIRED' | 'TOO_LATE'
  | 'IO_ERROR' | 'INTERNAL'
export interface Fault {
  code: FaultCode
  message: string
  retryable: boolean
  details?: {
    nodeId?: Id
    suggestedName?: string
    currentVersion?: Revision
    processNames?: string[]
    relativePath?: string
    issueId?: Id
    win32Code?: number
  }
}
export interface JobRef extends Session { jobId: Id }
export interface JobBase extends JobRef {
  op: Change['op'] | 'scan'
  seq: number
  processed: number
  total: number | null
  bytesCopied: string
}
export type Job = JobBase & (
  | { state: 'queued' | 'running' | 'cancelling' | 'committing' }
  | { state: 'succeeded'; revision: Revision; resultNodeId: Id | null; projectBin?: boolean }
  | { state: 'failed' | 'needsRepair'; error: Fault }
  | { state: 'cancelled' }
)
export interface Issue {
  issueId: Id
  nodeId: Id | null
  part: 'self' | 'container' | 'project'
  reason: 'missing' | 'ambiguous' | 'replaced' | 'inaccessible' | 'interrupted' | 'invalidIndex'
  message: string
  paths: string[]
}
export interface Appearance {
  theme: Theme
  backgroundOpacity: number
  version: Revision
}
interface Call<Input, Output> { input: Input; output: Output }
type Empty = Record<string, never>
type NodeResult = Snapshot & { node: NodeView }

export interface Commands {
  shell_menu_get: Call<Empty, ShellMenuState>
  shell_menu_set: Call<{ enabled: boolean }, ShellMenuState>
  project_launch: Call<Empty, (Target & { project: Project | null; warning: string | null }) | null>
  clipboard_write: Call<Session & { nodeIds: Id[]; text: boolean }, { nodeIds: Id[]; system: boolean }>
  clipboard_read: Call<Session, { nodes: NodeView[]; sources: Source[] }>
  sources_pick: Call<{ kind: 'folder' | 'file' | 'any'; multiple: boolean }, { sources: Source[] }>
  project_preview: Call<{ sourceId: Id }, ProjectPreview>
  project_open: Call<{ previewId: Id; mode: OpenMode }, Project>
  project_pick_open: Call<Empty, Project | null>
  project_recent_list: Call<Empty, { projects: RecentProject[] }>
  project_recent_open: Call<{ recentId: Id }, Project>
  project_state: Call<Session, Project>
  project_close: Call<Session, { closed: true }>
  nodes_children: Call<Target & PageQuery, Page<NodeView>>
  nodes_search: Call<Session & PageQuery & { query: string }, Page<SearchResult> & { partial: boolean; coverage?: Coverage }>
  directory_info: Call<Target, DirectoryInfo>
  directory_describe: Call<Versioned & { description: string; confirmUpgrade?: boolean; confirmIdentity?: boolean }, Snapshot & { version: Revision }>
  node_get: Call<Target, NodeResult & { ancestors: Id[] }>
  /** 仅用于明确清除旧值，新增或更改旧标题返回 FORBIDDEN。 */
  node_title: Call<Versioned & Title, NodeResult>
  node_collapse: Call<Versioned & { collapsed: boolean }, NodeResult>
  node_open: Call<Target & { action: 'open' | 'reveal' | 'projectBin' }, { launched: true }>
  content_read: Call<Target, DocumentValue>
  content_write: Call<Versioned & { contentVersion: string; content: Content }, NodeResult & DocumentValue>
  image_preview: Call<Target & { maxEdge: number }, { mime: 'image/png'; base64: string }>
  change_preview: Call<Session & { change: Change }, Plan>
  change_unindexed: Call<Session & PageQuery & { planId: Id }, Page<string>>
  change_commit: Call<Session & { planId: Id; allowProjectBin?: boolean }, JobRef>
  job_get: Call<JobRef, Job>
  job_cancel: Call<JobRef, Job>
  sync_scan: Call<Target, JobRef>
  /** 默认只列出待处理问题。缺失项按需另查，使用独立游标。 */
  issues_list: Call<Session & PageQuery & { filter?: 'active' | 'missing' }, Page<Issue>>
  issue_ignore: Call<Session & { issueId: Id }, Snapshot>
  appearance_get: Call<Empty, Appearance>
  appearance_set: Call<{ expectedVersion: Revision; theme: Theme; backgroundOpacity: number }, Appearance>
}
export type Command = keyof Commands
export interface Envelope { apiVersion: 1; requestId: Id }
export type Args<C extends Command> = { request: Envelope & { data: Commands[C]['input'] } }
export type Success<C extends Command> = Envelope & { data: Commands[C]['output'] }
export type Failure = Envelope & { error: Fault }
export type Invoke = <C extends Command>(command: C, args: Args<NoInfer<C>>) => Promise<Success<C>>

// 事件名是 Tauri 的通道名，值是 event.payload 的结构。
export interface Events {
  'fm:launch': Empty
  'fm:sources-dropped': { sources: Source[]; position?: { x: number; y: number } }
  'fm:tree-changed': Session & Snapshot & {
    origin: 'user' | 'external' | 'recovery'
    changedIds: Id[]
    parentIds: Id[]
    removedIds: Id[]
    reset: boolean
  }
  'fm:job-changed': Job
  'fm:issues-changed': Session & Snapshot & { count: number }
  'fm:appearance-changed': Appearance
}
export type Payload<K extends keyof Events> = { apiVersion: 1; data: Events[K] }

// 脱离 Tauri 的测试向量，可由 Rust serde 测试逐条复用。
export type Exchange = {
  [C in Command]: { command: C; args: Args<C> } &
    ({ resolve: Success<C> } | { reject: Failure })
}[Command]
export type Notification = {
  [K in keyof Events]: { event: K; payload: Payload<K> }
}[keyof Events]
