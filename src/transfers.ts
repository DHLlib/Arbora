import { ref, shallowRef } from 'vue'
import type { NodeView, Plan, Source, Change, Page } from '../contracts/v1/ipc'
import { call, useMind } from './store'
import { topLevel } from './selection'
import { importTarget, importChange, plannedFolder } from './importFlow'

type Action = 'copy' | 'move' | 'trash'
interface Item {
  name: string
  path?: string
  node?: NodeView
  source?: Source
  plan?: Plan
}
export interface Review {
  action: Action
  items: Item[]
  destination?: ReturnType<typeof importTarget>
  unindexed: string[]
  descendants: number
  skipped: number
  allowBin: boolean
  acknowledged: boolean
  keepBoth: boolean
  completed: number
  stopped: boolean
  current: string
  fromCut: boolean
}
export function useTransfers(reveal: (id: string) => Promise<void>) {
  const store = useMind()
  const review = ref<Review>()
  const preparing = shallowRef(false)
  const running = shallowRef(false)
  const active = () => topLevel(store.selection, store.nodes)

  function clearCut() { store.cutIds = [] }

  async function copySelection(mode: 'copy' | 'cut' | 'path') {
    const text = mode === 'path'
    const nodeIds = (text ? store.selection : active()).map(n => n.nodeId)
    if (!nodeIds.length) return store.say('请选中项目内的文件或目录')
    const sessionId = store.session.sessionId
    const result = await call('clipboard_write', { sessionId, nodeIds, text })
    if (store.session.sessionId !== sessionId) return
    store.cutIds = mode === 'cut' ? result.nodeIds : []
    const count = result.nodeIds.length
    if (mode === 'cut') store.say(`已剪切 ${count} 项，请在本项目内选择目标后粘贴`)
    else if (text) store.say(`已复制 ${count} 个真实路径`)
    else store.say(`已复制 ${count} 项` + (result.system ? '' : '，仅可在本项目内粘贴'))
  }

  async function paste(destination: NodeView) {
    const session = store.session
    const { nodes, sources } = await call('clipboard_read', session).catch(error => {
      if (session.sessionId === store.session.sessionId && error?.code === 'SOURCE_CHANGED') clearCut()
      throw error
    })
    if (session.sessionId !== store.session.sessionId) return
    const move = nodes.length > 0 && nodes.length === store.cutIds.length &&
      nodes.every((n, i) => store.cutIds[i] === n.nodeId)
    if (!move) clearCut()
    if (!nodes.length && !sources.length) return store.say('剪贴板中没有可粘贴的文件或目录')
    await prepare(move ? 'move' : 'copy', destination, nodes, sources, move)
  }

  async function prepare(action: Action, target?: NodeView, nodes = active(), sources: Source[] = [], fromCut = false) {
    const project = store.project
    if (!project || preparing.value || running.value || review.value) return
    const sessionId = project.sessionId
    const items: Item[] = nodes.map(node => {
      const parts = [node.name]
      let parent = node.parentId
      while (parent && parent !== project.root.nodeId) {
        const folder = store.nodes.get(parent)
        if (!folder || parts.length > store.nodes.size) break
        parts.push(folder.container ?? folder.name)
        parent = folder.parentId
      }
      return { name: node.name, node, path: (parent === project.root.nodeId ? '' : '…/') + parts.reverse().join('/') }
    })
    for (const source of sources) items.push({ name: source.name, source })
    if (!items.length) throw Error('请选择项目内的文件或目录')
    const destination = target ? importTarget(target.nodeId, project.root, store.children) : undefined
    const next: Review = {
      action, items, destination, unindexed: [], descendants: 0, allowBin: true,
      acknowledged: false, keepBoth: true, completed: 0, skipped: 0, stopped: false, current: '', fromCut,
    }
    if (target) {
      const { ancestors } = await call('node_get', { sessionId, nodeId: target.nodeId })
      const invalid = new Set([...ancestors, target.nodeId])
      if (nodes.some(node => invalid.has(node.nodeId))) throw Error('目标不能是所选节点自身或其后代')
      if (action === 'move') {
        next.items = items.filter(item => item.node?.parentId !== target.nodeId)
        if (!next.items.length) throw Error('所选节点已在目标位置')
        next.skipped = items.length - next.items.length
      }
    }
    if (sessionId !== store.session.sessionId) return
    review.value = next
    const state = review.value
    if (action !== 'trash') return
    preparing.value = true
    try {
      // Bind the exact deletion plans and complete unindexed lists to the
      // confirmation. Never silently regenerate an expired or changed plan.
      for (const item of state.items) {
        if (state.stopped) break
        state.current = item.name
        const plan = await store.plan({ op: 'trash', nodeId: item.node!.nodeId })
        item.plan = plan
        state.descendants += plan.affectedDescendants ?? 0
        let cursor: string | null = null
        while (plan.unindexedCount && !state.stopped) {
          const page: Page<string> = await call('change_unindexed', { sessionId, planId: plan.planId, cursor, limit: 500 })
          state.unindexed.push(...page.items)
          cursor = page.nextCursor
          if (!cursor) break
        }
      }
      if (state.stopped) review.value = undefined
    } catch (error) {
      review.value = undefined
      throw error
    } finally { preparing.value = false }
  }

  async function transferPlan(state: Review, item: Item) {
    if (state.action === 'trash') {
      if (!item.plan) throw Error('移入回收站前请重新核对')
      return item.plan
    }
    const dest = state.destination!
    const live = await call('node_get', store.target(dest.parentId))
    if (live.node.name !== dest.name || live.node.state !== 'ok') throw Error('目标已发生变化，请重新选择')
    const conflict = state.keepBoth ? 'keepBoth' : 'fail'
    let change: Change
    if (item.source) change = importChange(dest, item.source, 'full', conflict)
    else {
      const node = item.node!
      const current = (await call('node_get', store.target(node.nodeId))).node
      if (current.parentId !== node.parentId || current.name !== node.name ||
          current.version !== node.version || current.state !== 'ok') throw Error('来源已发生变化，请重新选择')
      const where = { nodeId: node.nodeId, parentId: dest.parentId, conflict } as const
      change = state.action === 'move' ? { op: 'move', ...where, beforeId: null } : { op: 'copy', ...where }
    }
    const result = await store.plan(change)
    dest.folder = plannedFolder(dest, result)
    dest.createCompanion = false
    return result
  }

  async function confirm() {
    const state = review.value
    if (!state || preparing.value || running.value || (state.unindexed.length && !state.acknowledged)) return
    const sessionId = store.session.sessionId
    const verb = { copy: '复制', move: '移动', trash: '移入回收站' }[state.action]
    running.value = store.bulk = true
    let last: string | null | undefined
    let reason = ''
    try {
      for (const item of state.items) {
        if (state.stopped || sessionId !== store.session.sessionId) break
        state.current = item.name
        let plan: Plan
        try { plan = await transferPlan(state, item) }
        catch (error: any) {
          if (!state.keepBoth && state.action !== 'trash' && error?.code === 'NAME_CONFLICT') {
            state.skipped++
            continue
          }
          throw error
        }
        if (state.stopped) break
        const job = await call('change_commit', { sessionId, planId: plan.planId,
          ...(state.action === 'trash' ? { allowProjectBin: state.allowBin } : {}) })
        last = await store.wait(job.jobId)
        state.completed++
        if (state.fromCut) store.cutIds = store.cutIds.filter(id => id !== item.node!.nodeId)
      }
    } catch (error: any) {
      reason = `「${state.current}」${error?.message ?? '操作结果未知，请核对文件位置'}`
    } finally {
      store.bulk = false
      try {
        if (sessionId === store.session.sessionId) {
          if (state.fromCut && state.completed) clearCut()
          if (state.action === 'trash' && state.completed) store.selectMany([])
          await store.reload()
          if (last && state.action !== 'trash') await reveal(last)
        }
      } catch { reason += ' 请刷新查看实际位置，勿重复提交。' }
      running.value = false
      review.value = undefined
    }
    const note = state.skipped ? `，跳过 ${state.skipped} 项` : ''
    const outcome = state.stopped ? '，已停止后续操作' : ''
    store.say(`已${verb} ${state.completed} 项${note}${outcome}${reason ? '。' + reason : ''}`)
  }
  function cancel() {
    if (!review.value) return
    if (running.value || preparing.value) review.value.stopped = true
    else review.value = undefined
  }
  return { review, preparing, running, clearCut, copySelection, paste, prepare, confirm, cancel }
}
