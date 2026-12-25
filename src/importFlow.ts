import type { Change, ConflictPolicy, Fault, IndexMode, NodeView, Plan, Source } from '../contracts/v1/ipc'

export function uniqueSources(sources: Source[]) {
  const ids = new Set<string>()
  const paths = new Set<string>()
  return sources.filter(source => {
    if (ids.has(source.sourceId) || paths.has(source.displayPath)) return false
    ids.add(source.sourceId)
    paths.add(source.displayPath)
    return true
  })
}

export interface ImportTarget {
  parentId: string
  name: string
  folder: string
  createCompanion: boolean
}

// Resolve the selected node through its actual folders, including file parents.
// A lost selection must never silently turn into an import to the project root.
export function importTarget(parentId: string, root: NodeView, children: Record<string, NodeView[]>): ImportTarget {
  const nodes = new Map([[root.nodeId, root]])
  for (const list of Object.values(children)) for (const n of list) nodes.set(n.nodeId, n)
  const target = nodes.get(parentId)
  const parts: string[] = []
  let node = target
  while (node) {
    if (node.state !== 'ok') throw Error(`「${node.name}」状态异常，请先与磁盘核对`)
    if (node.indexMode === 'entryOnly' || node.scan === 'excluded') {
      throw Error(`「${node.name}」仅登记目录，请先在节点详情中更改索引方式`)
    }
    if (node === root && target) {
      return {
        parentId, name: target.name, folder: parts.reverse().join('/'),
        createCompanion: target.kind !== 'directory' && !target.container,
      }
    }
    if (!node.parentId || parts.length >= nodes.size) break
    if (node.kind === 'directory') parts.push(node.name)
    else if (node.container) parts.push(node.container)
    else if (node !== target) break
    node = nodes.get(node.parentId)
  }
  throw Error('导入目标已不可见，请重新选择目标')
}

export function importChange(target: ImportTarget, source: Source, mode: IndexMode, conflict: ConflictPolicy): Change {
  if (!(Date.parse(source.expiresAt) > Date.now())) throw Object.assign(Error('来源已过期'), { code: 'SOURCE_EXPIRED' })
  return {
    op: 'import', parentId: target.parentId, sourceId: source.sourceId,
    indexMode: source.kind === 'directory' ? mode : 'full', conflict,
  }
}

export function plannedFolder(target: ImportTarget, plan: Plan) {
  const parts = plan.to?.replaceAll('\\', '/').split('/') ?? []
  const file = parts.pop()
  const folder = parts.join('/')
  const companion = plan.companionTo?.replaceAll('\\', '/')
  if (target.createCompanion) parts.pop()
  // A move or copy may also carry the source file's own companion.
  const paired = !!plan.companionFrom && (plan.op === 'move' || plan.op === 'copy')
  if (!['import','move','copy'].includes(plan.op) || !file || parts.join('/') !== target.folder ||
    (target.createCompanion && !folder) ||
    (paired ? !companion || companion.split('/').slice(0,-1).join('/') !== folder :
      target.createCompanion ? folder !== companion : !!companion)) {
    throw Error('导入位置已改变，请核对目标后再导入')
  }
  return folder
}

export interface ImportProblem {
  kind: 'conflict' | 'expired' | 'uncertain' | 'retry'
  message: string
}

export function importFailure(error: unknown, submitted: boolean): ImportProblem {
  const fault = error as Partial<Fault> | undefined
  const code = fault?.code
  const message = fault?.message || String(error || '无法确认导入结果')
  if (code === 'NAME_CONFLICT') return { kind: 'conflict', message: `${message}。保留两者会为副本自动改名。` }
  if (code === 'SOURCE_EXPIRED' || code === 'SOURCE_CHANGED') {
    return { kind: 'expired', message: `${message}。请重新选择或拖入来源。` }
  }
  // An interrupted acknowledgement or failed index update can follow a disk write.
  if (submitted && code !== 'PLAN_EXPIRED' && code !== 'STALE_PLAN' && code !== 'INDEX_BUSY' && message !== '已取消任务') {
    return { kind: 'uncertain', message: `${message}。请核对目标位置，避免重复导入。` }
  }
  return { kind: 'retry', message }
}
