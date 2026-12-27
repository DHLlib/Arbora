<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  AlertTriangle, ArrowLeft, Check, ChevronRight, File, Pencil, Copy, Scissors, ClipboardPaste, CopyCheck,
  FileText, Folder, FolderOpen, FolderPlus, Image, Import, Link2, LoaderCircle,
  MapPin, Plus, RefreshCw, Save, Search, Settings, Trash2, X, Info,
} from 'lucide-vue-next'
import MapCanvas from './MapCanvas.vue'
import DirectoryDescription from './DirectoryDescription.vue'
import DirectoryStatus from './DirectoryStatus.vue'
import ShellMenuSettings from './ShellMenuSettings.vue'
import TransferReview from './TransferReview.vue'
import { useTransfers } from './transfers'
import { useNodeSearch } from './nodeSearch'
import { importChange, importFailure, importTarget, plannedFolder, uniqueSources, type ImportProblem, type ImportTarget } from './importFlow'
import './searchImport.scss'
import { kinds } from './nodeKinds'
import { call, native, on, useMind } from './store'
import type {
  Appearance, Change, DocumentValue, Draft, IndexMode, NodeView, Page, Plan,
  RecentProject, Source, Theme,
} from '../contracts/v1/ipc'

const store = useMind()
const modifier = navigator.platform.startsWith('Mac') ? '⌘' : 'Ctrl'
const windowTransparency = navigator.platform.startsWith('Win')
const map = ref<InstanceType<typeof MapCanvas>>()
const menu = ref<{node?: NodeView; x: number; y: number; anchor: {x: number; y: number}}>()
const menuEl = ref<HTMLElement>()
const searchInput = ref<HTMLInputElement>()
const description = ref<InstanceType<typeof DirectoryDescription>>()
const detailNode = ref<NodeView>()
const descriptionBusy = computed(() => description.value?.dirty || description.value?.saving)
const opening = ref(false)
const openError = ref('')
const closing = ref(false)
const navigating = ref(false)
const recentProjects = ref<RecentProject[]>([])
const modal = ref<'details' | 'import' | 'rename' | 'attach' | 'confirm' | 'settings' | 'transfer'>()
const plan = ref<Plan>()
const unindexed = ref<string[]>([])
const trashAck = ref(false)
const allowProjectBin = ref(true)
const busy = ref(false)
const multiple = computed(() => store.selection.length > 1)
const transfers = useTransfers(async id => {
  const visible = await store.locate(id)
  await nextTick()
  await map.value?.focus(visible)
})
const { review, preparing, running } = transfers
watch(review, value => {
  if (value) modal.value = 'transfer'
  else if (modal.value === 'transfer') modal.value = undefined
}, { flush: 'sync' })
const syncing = ref('')
const batch = ref<{ target: ImportTarget; sources: Source[]; dropped: boolean }>()
const importError = ref<ImportProblem>()
const picking = ref(false)
const importMode = ref<IndexMode>('full')
const renameName = ref('')
const renameConflict = ref<'fail' | 'keepBoth'>('fail')
const attachCandidates = ref<NodeView[]>([])
const attachDirectoryId = ref('')
const query = ref('')
const search = useNodeSearch(input => call('nodes_search', input))
const { results, searching, page: searchPage, error: searchError, summary } = search
const resultList = ref<HTMLElement>()
const documentValue = ref<DocumentValue>()
const textDraft = ref('')
const urlDraft = ref('')
const imageUrl = ref('')
const selectionGone = computed(() => !!store.selectedId && store.selectedId !== store.selected?.nodeId ||
  modal.value === 'details' && detailNode.value?.nodeId !== store.selected?.nodeId)
const descriptionNode = computed<NodeView | undefined>(() => {
  if (modal.value !== 'details') return
  const node = store.selected
  if (!selectionGone.value && node && (node.kind === 'directory' || node.container)) return node
  // Keep the editor mounted if a refresh hid the original node or its companion.
  const previous = detailNode.value
  if (previous && (previous.kind === 'directory' || previous.container)) return { ...previous, state: 'missing' }
})
const contentLoading = ref(false)
let contentSequence = 0
let recentSequence = 0
let unlistenClose: (() => void) | undefined

const kindNames: Record<string, string> = {
  directory: '文件夹', text: '文本', docx: 'Word', xlsx: 'Excel',
  pptx: 'PPT', image: '图片', url: '网址', file: '文件',
}
const currentSource = computed(() => batch.value?.sources[0])
const connecting = computed(() => busy.value && batch.value?.dropped ? currentSource.value?.sourceId ?? '' : '')
const scanning = computed(() => !!syncing.value || store.indexing || store.job?.op === 'scan')
const canRefresh = computed(() => !!store.project && !map.value?.editing && !map.value?.saving &&
  !scanning.value && !store.job && !modal.value && !busy.value && !closing.value && !picking.value && !navigating.value)
const scope = computed(() => {
  const node = store.selected
  if (!node) return ''
  if (!node.parentId) return '整个项目的已收录分支'
  if (node.indexMode === 'entryOnly') return `「${node.name}」本身，目录内容已排除`
  return node.kind === 'directory' ? `「${node.name}」分支` : `「${node.name}」的所在目录（仅本层）`
})
const scanLabels = {
  unscanned: '尚未覆盖，待扫描', scanning: '正在扫描', complete: '已扫描本层',
  excluded: '仅登记目录，已排除目录内容', incomplete: '扫描未完成，请重新核对',
}
const stateLabels = { missing: '原位置缺失', inaccessible: '无法访问', conflict: '身份冲突' }
const dirty = computed(() => {
  const content = documentValue.value?.content
  return content?.kind === 'text' ? content.text !== textDraft.value
    : content?.kind === 'url' ? content.url !== urlDraft.value : false
})

function canLeaveDetails() {
  if (description.value?.saving) {
    store.say('正在保存目录描述，请稍候')
    return false
  }
  const drafts = [dirty.value && '正文', description.value?.dirty && '目录描述'].filter(Boolean)
  return !drafts.length || window.confirm(`${drafts.join('和')}尚未保存，放弃修改吗？`)
}
function closeModal() {
  if (review.value) { transfers.cancel(); return }
  if (busy.value || !canLeaveDetails()) return
  modal.value = undefined
  batch.value = undefined
  plan.value = undefined
}
function showChange(next: Change) {
  if (busy.value || descriptionBusy.value || dirty.value) return
  busy.value = true
  return store.guard(async () => {
    plan.value = await store.plan(next)
    unindexed.value = []
    trashAck.value = false
    allowProjectBin.value = true
    if (plan.value.op === 'trash') {
      let cursor: string | null = null
      do {
        const page: Page<string> = await call('change_unindexed', {
          ...store.session, planId: plan.value.planId, cursor, limit: 500,
        })
        unindexed.value.push(...page.items)
        cursor = page.nextCursor
      } while (cursor)
    }
    modal.value = 'confirm'
  }).finally(() => { busy.value = false })
}
async function openProject(recent?: RecentProject) {
  if (opening.value || store.project) return
  openError.value = ''
  opening.value = true
  try {
    const project = recent
      ? await call('project_recent_open', { recentId: recent.recentId })
      : await call('project_pick_open', {})
    if (project) {
      store.start(project)
    }
  } catch (error: any) {
    if (error?.code === 'ACCESS_DENIED') openError.value = error.message
    else store.report(error)
  }
  finally { opening.value = false }
}
watch(() => store.project?.sessionId, id => {
  const sequence = ++recentSequence
  recentProjects.value = []
  if (native && !id) void store.guard(async () => {
    const { projects } = await call('project_recent_list', {})
    if (sequence === recentSequence && !store.project) recentProjects.value = projects
  })
}, { immediate: true })
async function showMenu(node: NodeView | undefined, x: number, y: number) {
  if (modal.value || map.value?.editing) return
  cancelSearch()
  if (node && !store.selectedIds.has(node.nodeId)) store.selectedId = node.nodeId
  if (!node) store.selectMany([])
  menu.value = { node, x, y, anchor: { x, y } }
  await nextTick()
  if (!menu.value || !menuEl.value) return
  const el = menuEl.value
  menu.value.x = Math.max(8, Math.min(x, innerWidth - el.offsetWidth - 8))
  menu.value.y = Math.max(8, Math.min(y, innerHeight - el.offsetHeight - 8))
  el.querySelector('button')?.focus({ preventScroll: true })
}
function dismissMenu(event: Event) {
  if (!(event.target instanceof Node) || !menuEl.value?.contains(event.target)) menu.value = undefined
}
function stepMenu(delta: number) {
  const buttons = Array.from(menuEl.value?.querySelectorAll('button') ?? [])
  buttons[(buttons.indexOf(document.activeElement as HTMLButtonElement) + delta + buttons.length) % buttons.length]?.focus()
}
function add(to = store.selected, kind: Draft['kind'] = 'directory') {
  menu.value = undefined
  if (to) void map.value?.beginCreate(to, kind)
}
function addFromMenu(kind: Draft['kind']) {
  const location = menu.value
  if (!location) return
  if (location.node) return add(location.node, kind)
  menu.value = undefined
  map.value?.stageDraft(kind, location.anchor)
}
function details(node: NodeView) {
  if (busy.value || !canLeaveDetails()) return
  menu.value = undefined
  detailNode.value = node
  store.selectedId = node.nodeId
  modal.value = 'details'
  void loadContent(node)
}
function resolveTarget(id: string) {
  if (!store.project || store.project.readOnly) throw Error('请先打开可写项目')
  return importTarget(id, store.project.root, store.children)
}
async function chooseImport(kind: 'file' | 'folder') {
  if (busy.value || picking.value || navigating.value || closing.value || modal.value || !store.project) return
  const session = store.session.sessionId
  const parentId = store.selectedId || store.project.root.nodeId
  picking.value = true
  try {
    if (map.value && !await map.value.prepareNavigate()) return
    if (session !== store.session.sessionId) return
    const target = resolveTarget(parentId)
    const { sources } = await call('sources_pick', { kind, multiple: true })
    if (!sources.length || session !== store.session.sessionId) return
    batch.value = { target, sources: uniqueSources(sources), dropped: false }
    importMode.value = 'full'
    importError.value = undefined
    modal.value = 'import'
  } catch (error) { store.report(error) }
  finally { picking.value = false }
}
async function connectSource(node: NodeView, source: Source, indexMode: IndexMode) {
  if (busy.value || picking.value || navigating.value || closing.value || modal.value) {
    return store.say('请先完成当前操作，再连接暂存卡片')
  }
  try {
    batch.value = { target: resolveTarget(node.nodeId), sources: [source], dropped: true }
    importMode.value = indexMode
    importError.value = undefined
    await submitImport()
  } catch (error) { store.report(error) }
}
watch([currentSource, busy], ([source, working], _, cleanup) => {
  if (!source || working || importError.value?.kind === 'uncertain') return
  const timer = window.setTimeout(() => {
    importError.value = { kind: 'expired', message: '来源已过期，请重新选择或拖入。' }
  }, Math.max(0, Date.parse(source.expiresAt) - Date.now()))
  cleanup(() => window.clearTimeout(timer))
})
function advanceImport() {
  const current = batch.value
  if (!current) return
  const source = current.sources.shift()
  const remaining = current.dropped && source && importError.value?.kind !== 'uncertain'
    ? map.value?.removeSource(source.sourceId) : 0
  importError.value = undefined
  if (!current.sources.length) {
    batch.value = undefined
    modal.value = undefined
  }
  return remaining
}
async function submitImport() {
  const current = batch.value
  const source = currentSource.value
  if (!current || !source || busy.value || importError.value?.kind === 'uncertain' || importError.value?.kind === 'expired') return
  const sessionId = store.session.sessionId
  const target = current.target
  const conflict = importError.value?.kind === 'conflict' ? 'keepBoth' : 'fail'
  busy.value = true
  let submitted = false
  try {
    const live = resolveTarget(target.parentId)
    if (live.folder !== target.folder || live.createCompanion !== target.createCompanion || live.name !== target.name) {
      throw Error('导入目标已改变，请取消并重新选择目标')
    }
    const copy = await store.plan(importChange(target, source, importMode.value, conflict))
    if (sessionId !== store.session.sessionId) return
    const folder = plannedFolder(target, copy)
    submitted = true
    const job = await call('change_commit', { sessionId, planId: copy.planId })
    if (sessionId !== store.session.sessionId) return
    const result = await store.wait(job.jobId)
    if (sessionId !== store.session.sessionId) return

    // Retire the source before any fallible view refresh. Never replay a completed copy.
    target.folder = folder
    target.createCompanion = false
    const remaining = advanceImport()
    try {
      const visible = result ? await store.locate(result) : undefined
      await nextTick()
      if (sessionId !== store.session.sessionId) return
      if (visible && !remaining) await map.value?.focus(visible)
      if (!result || visible !== result) throw Error('暂时无法定位新副本')
      store.say(`已复制到 ${copy.to}`)
    } catch (error: any) {
      await store.guard(store.reload)
      store.say(`已复制到 ${copy.to}。刷新失败，请核对位置，勿重复导入。\n${error?.message ?? ''}`)
    }
  } catch (error) {
    if (sessionId !== store.session.sessionId) return
    importError.value = importFailure(error, submitted)
    if (importError.value.kind === 'uncertain' && current.dropped) map.value?.removeSource(source.sourceId)
    modal.value = 'import'
  } finally { busy.value = false }
}
async function commitPlan(change?: Change) {
  if (busy.value) return
  busy.value = true
  try {
    const action = change ? await store.plan(change) : plan.value
    if (!action) return
    await store.commit(action,allowProjectBin.value)
    modal.value = undefined
    plan.value = undefined
    await nextTick()
    if (store.selectedId) map.value?.focus(store.selectedId)
  } catch (error) { store.report(error) }
  finally { busy.value = false }
}
function rename(node?: NodeView) {
  if (busy.value || descriptionBusy.value || dirty.value) return
  const target = node ?? store.selected
  if (!target?.parentId) return
  store.selectedId = target.nodeId
  renameName.value = target.name
  renameConflict.value = 'fail'
  modal.value = 'rename'
}
async function submitRename() {
  const node = store.selected
  if (!node) return
  await commitPlan({
      op: 'rename', nodeId: node.nodeId, newName: renameName.value,
      title: node.titleMode === 'custom'
        ? { titleMode: 'custom', title: node.title } : { titleMode: 'auto' },
      conflict: renameConflict.value,
  })
}
async function openAttach() {
  const node = store.selected
  if (!node?.parentId || busy.value || descriptionBusy.value || dirty.value) return
  busy.value = true
  await store.guard(async () => {
    const items: NodeView[] = []
    let cursor: string | null = null
    do {
      const page: Page<NodeView> = await call('nodes_children', {
        ...store.target(node.parentId!), cursor, limit: 500,
      })
      items.push(...page.items)
      cursor = page.nextCursor
    } while (cursor)
    attachCandidates.value = items.filter(item => item.kind === 'directory' && item.state === 'ok')
    attachDirectoryId.value = attachCandidates.value[0]?.nodeId ?? ''
    modal.value = 'attach'
  }).finally(() => { busy.value = false })
}
function submitAttach() {
  if (!store.selected || !attachDirectoryId.value) return
  void commitPlan({
    op: 'attach', nodeId: store.selected.nodeId, directoryId: attachDirectoryId.value,
  })
}
function changeIndexMode(event: Event) {
  const node = store.selected
  if (!node) return
  const mode = (event.target as HTMLSelectElement).value as IndexMode
  if (mode !== node.indexMode) void showChange({ op: 'indexMode', nodeId: node.nodeId, mode })
}
function requestTrash() {
  menu.value = undefined
  if (multiple.value) return void fileAction('trash')
  const node = store.selected
  if (node?.parentId) void showChange({ op: 'trash', nodeId: node.nodeId })
}
async function openProjectBin() {
  if (!store.project) return
  try { await call('node_open',{...store.target(store.project.root.nodeId),action:'projectBin'}) }
  catch (e:any) { if(e?.code==='NOT_FOUND')store.say('项目回收站为空');else store.report(e) }
}
async function clearLegacyTitle() {
  const node = store.selected
  if (node?.titleMode !== 'custom' || selectionGone.value || dirty.value || descriptionBusy.value || busy.value) return
  if (!window.confirm(`清除「${node.name}」的旧标题吗？清除后无法恢复，请先复制需要保留的文字。磁盘名称不会改变。`)) return
  busy.value = true
  try {
    await call('node_title', {
      ...store.target(node.nodeId), expectedVersion: node.version, titleMode: 'auto',
    })
    await store.reload()
  } catch (error) { store.report(error) }
  finally { busy.value = false }
}
async function loadContent(node?: NodeView) {
  const sequence = ++contentSequence
  imageUrl.value = ''
  contentLoading.value = false
  documentValue.value = undefined
  if (!node || node.state !== 'ok') return
  if (!['text', 'url', 'image'].includes(node.kind)) return
  contentLoading.value = true
  try {
    if (node.kind === 'image') {
      const image = await call('image_preview', { ...store.target(node.nodeId), maxEdge: 1200 })
      if (sequence === contentSequence) imageUrl.value = `data:${image.mime};base64,${image.base64}`
    } else {
      const value = await call('content_read', store.target(node.nodeId))
      if (sequence !== contentSequence) return
      documentValue.value = value
      textDraft.value = value.content.kind === 'text' ? value.content.text : ''
      urlDraft.value = value.content.kind === 'url' ? value.content.url : ''
    }
  } catch (error) {
    if (sequence === contentSequence) store.report(error)
  } finally {
    if (sequence === contentSequence) contentLoading.value = false
  }
}
async function saveContent() {
  const node = store.selected
  const value = documentValue.value
  if (!node || !value || !dirty.value || selectionGone.value || busy.value || descriptionBusy.value) return
  const content = value.content.kind === 'text'
    ? { kind: 'text' as const, text: textDraft.value }
    : { kind: 'url' as const, url: urlDraft.value }
  busy.value = true
  await store.guard(async () => {
    const result = await call('content_write', {
      ...store.target(node.nodeId), expectedVersion: node.version,
      contentVersion: value.contentVersion, content,
    })
    documentValue.value = { content: result.content, contentVersion: result.contentVersion }
    await store.reload()
    store.say('已保存到磁盘')
  }).finally(() => { busy.value = false })
}
async function openSelected(action: 'open' | 'reveal') {
  const node = store.selected
  if (!node || selectionGone.value) return
  await store.guard(() => call('node_open', { ...store.target(node.nodeId), action }))
}
async function moveNode(node: NodeView, destination: NodeView) {
  if (multiple.value && store.selectedIds.has(node.nodeId)) return fileAction('move', destination)
  await showChange({
    op: 'move', nodeId: node.nodeId, parentId: destination.nodeId,
    beforeId: null, conflict: 'fail',
  })
}
type FileAction = 'copy' | 'cut' | 'path' | 'paste' | 'move' | 'trash'
async function fileAction(action: FileAction, destination?: NodeView) {
  menu.value = undefined
  if (!store.project || modal.value || busy.value || closing.value || picking.value || navigating.value ||
      map.value?.editing || selectionGone.value) return
  map.value?.cancelClick()
  busy.value = true
  try {
    if (action === 'paste') {
      if (multiple.value || !store.selected) return store.say('请选择一个粘贴位置')
      await transfers.paste(store.selected)
    } else if (action === 'move' || action === 'trash') {
      await transfers.prepare(action, destination)
    } else await transfers.copySelection(action)
  } catch (error) { store.report(error) }
  finally { busy.value = false }
}
async function confirmTransfer() {
  if (busy.value) return
  busy.value = true
  try { await transfers.confirm() }
  finally { busy.value = false }
}
function cancelSearch(refocus = false) {
  query.value = ''
  if (refocus) searchInput.value?.focus()
}
async function loadMore(event: MouseEvent) {
  if (searching.value) return
  const count = results.value.length
  const button = event.currentTarget
  const keyboard = document.activeElement === button
  await search.read(true)
  await nextTick()
  if (!resultList.value || searchError.value) return
  const first = resultList.value.querySelectorAll('button')[count]
  if (keyboard && (document.activeElement === button || document.activeElement === document.body)) {
    if (first) first.focus()
    else searchInput.value?.focus()
  }
}
async function locate(nodeId: string, fromSearch = false) {
  if (navigating.value || closing.value || picking.value || busy.value) return
  const session = store.session.sessionId
  const originalQuery = query.value
  navigating.value = true
  try {
    if (map.value && !await map.value.prepareNavigate()) return
    if (session !== store.session.sessionId || (fromSearch && originalQuery !== query.value)) return
    if (fromSearch) cancelSearch()
    else modal.value = undefined
    const visible = await store.locate(nodeId)
    await nextTick()
    if (session !== store.session.sessionId) return
    await map.value?.focus(visible)
    if (visible !== nodeId) store.say('原位置已缺失，已定位到上级节点')
  } catch (error) { store.report(error) }
  finally { navigating.value = false }
}
function refreshKey(event: KeyboardEvent) {
  if (event.key !== 'F5' || !store.project || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return
  // Catch WebView reload even when a text editor stops bubbling key events.
  event.preventDefault()
  if (event.repeat || event.isComposing || !canRefresh.value || document.querySelector('.layout-options')) return
  menu.value = undefined
  void sync()
}
async function sync() {
  const node = store.selected
  if (!node || !canRefresh.value) return
  const session = store.session.sessionId
  syncing.value = scope.value
  try {
    const job = await call('sync_scan', store.target(node.nodeId))
    if (session !== store.session.sessionId) return
    await store.wait(job.jobId)
    if (session !== store.session.sessionId) return
    await store.reload()
    if (!store.project || session !== store.session.sessionId) return
    if (store.selected?.nodeId === node.nodeId && store.selected.scan === 'incomplete') {
      store.say(`${syncing.value} · 部分内容无法读取`)
    }
  } catch (error) {
    if (session === store.session.sessionId) {
      store.report(error)
      await store.guard(store.reload)
    }
  } finally {
    if (session === store.session.sessionId) syncing.value = ''
  }
}
async function setAppearance(theme: Theme, backgroundOpacity = store.appearance.backgroundOpacity) {
  const old: Appearance = { ...store.appearance }
  store.appearance = { ...old, theme, backgroundOpacity }
  await store.guard(async () => {
    store.appearance = await call('appearance_set', {
      expectedVersion: old.version, theme, backgroundOpacity,
    })
  })
}
async function closeProject() {
  if (busy.value || picking.value || closing.value || navigating.value || !canLeaveDetails()) return
  closing.value = true
  try {
    if (map.value && !await map.value.prepareCloseAsync()) return
    await store.close()
    modal.value = undefined
    batch.value = undefined
    documentValue.value = undefined
  } catch (error) { store.report(error) }
  finally { closing.value = false }
}
function cancelJob() {
  if (store.job) void store.guard(() => call('job_cancel', {
    ...store.session, jobId: store.job!.jobId,
  }))
}
function keydown(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return
  if (review.value) {
    if (event.key === 'Escape') transfers.cancel()
    return
  }
  if (!modal.value && (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f') {
    event.preventDefault()
    searchInput.value?.focus()
    return
  }
  if (map.value?.editing && !modal.value) return
  if (store.project && !modal.value && !busy.value && !picking.value && !navigating.value && !event.altKey &&
      !(event.target instanceof Element && event.target.closest('input,textarea,select,[contenteditable]'))) {
    const cmd = event.ctrlKey || event.metaKey
    const key = event.key.toLowerCase()
    if (cmd && ['a','c','x','v'].includes(key) && (!event.shiftKey || key === 'c')) {
      event.preventDefault()
      if (event.repeat) return
      map.value?.cancelClick()
      if (key === 'a') {
        menu.value = undefined
        store.selectMany([...store.nodes.values()].filter(n => n.parentId).map(n => n.nodeId))
      } else void fileAction(key === 'c' ? event.shiftKey ? 'path' : 'copy' : key === 'x' ? 'cut' : 'paste')
      return
    }
    if (!cmd && !event.shiftKey && (key === 'delete' || key === 'f2')) {
      event.preventDefault()
      if (event.repeat || selectionGone.value || !store.selection.length) return
      menu.value = undefined
      map.value?.cancelClick()
      if (key === 'delete') requestTrash()
      else if (!multiple.value) rename()
      return
    }
    if (key === 'escape' && !menu.value && !query.value) {
      transfers.clearCut()
      store.selectMany([])
    }
  }
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
    event.preventDefault()
    if (busy.value || description.value?.saving || selectionGone.value) return
    if (description.value?.dirty) void description.value.save()
    else void saveContent()
  }
  if (event.key === 'Escape') {
    menu.value = undefined
    if (modal.value) closeModal()
    else if (query.value) cancelSearch(true)
  }
}
let launchChain = Promise.resolve()
function queueLaunch() {
  launchChain = launchChain.then(() => store.guard(async () => {
    const initial = !store.project
    if (initial) { opening.value = true; openError.value = '' }
    try {
      const r = await call('project_launch', {})
      if (!r) return
      if (r.project && !store.project) {
        store.start(r.project)
        await nextTick()
      }
      if (store.session.sessionId !== r.sessionId) return
      if (modal.value || busy.value || picking.value || closing.value || navigating.value || batch.value) {
        store.say('请先完成当前操作，再从资源管理器打开目录')
        return
      }
      cancelSearch()
      await locate(r.nodeId)
      if (r.warning) store.say(r.warning)
    } catch (e: any) {
      if (initial) openError.value = e?.message ?? String(e)
      else store.report(e)
    } finally { if (initial) opening.value = false }
  }))
}
watch(modal, (next, previous) => {
  if (previous === 'details' && next !== 'details') {
    detailNode.value = undefined
    contentSequence++
    documentValue.value = undefined
    imageUrl.value = ''
  }
})
watch(query, value => search.start(store.session.sessionId, value), { flush: 'sync' })
watch(() => store.project?.sessionId, () => {
  cancelSearch()
  syncing.value = ''
})
watch(() => store.project?.revision, () => search.refresh())
watch(() => store.selected?.version, () => {
  if (modal.value === 'details' && !selectionGone.value && store.selected && !dirty.value) void loadContent(store.selected)
})
watch(selectionGone, gone => {
  if (gone) menu.value = undefined
})
watch(scanning, () => search.refresh())
watch(() => store.appearance, value => {
  document.documentElement.dataset.theme = value.theme
  document.documentElement.style.setProperty('--background-opacity', String(windowTransparency ? value.backgroundOpacity : 1))
}, { deep: true, immediate: true })
onMounted(() => {
  window.addEventListener('keydown', refreshKey, true)
  window.addEventListener('keydown', keydown)
  window.addEventListener('pointerdown', dismissMenu, true)
  window.addEventListener('wheel', dismissMenu, true)
  window.addEventListener('blur', dismissMenu)
  window.addEventListener('resize', dismissMenu)
  if (native) void getCurrentWindow().onCloseRequested(event => {
    if (busy.value || map.value?.saving || (store.job && store.job.op !== 'scan')) {
      event.preventDefault()
      store.say('文件任务仍在执行，请等待完成或先取消任务')
    } else if (!canLeaveDetails() || (map.value && !map.value.prepareClose())) {
      event.preventDefault()
    }
  }).then(unlisten => { unlistenClose = unlisten })
  store.install((sources, position) => {
    menu.value = undefined
    if (!store.project || !map.value) return store.say('请先打开项目，再把文件拖到画布上')
    if (!sources.length) return store.say('无法读取拖入的来源，请检查文件和访问权限')
    if (batch.value || picking.value) return store.say('请先处理当前导入，再拖入新来源')
    if (!busy.value && !modal.value) map.value.stage(sources, position)
  })
  if (native) void on('fm:launch', queueLaunch).then(queueLaunch).catch(store.report)
})
onUnmounted(() => {
  window.removeEventListener('keydown', refreshKey, true)
  window.removeEventListener('keydown', keydown)
  window.removeEventListener('pointerdown', dismissMenu, true)
  window.removeEventListener('wheel', dismissMenu, true)
  window.removeEventListener('blur', dismissMenu)
  window.removeEventListener('resize', dismissMenu)
  search.cancel()
  unlistenClose?.()
})
</script>

<template>
  <main class="app-shell">
    <header class="topbar" :inert="!!modal || busy || picking || closing">
      <button class="brand" title="返回导图" :disabled="map?.editing" @click="map?.fit()">
        <img class="brand-mark" src="../src-tauri/icons/64x64.png" alt="" draggable="false">
        <span>Arbora</span>
      </button>
      <template v-if="store.project">
        <button class="home-link" title="关闭当前项目并返回首页" @click="closeProject"><ArrowLeft :size="15"/>返回首页</button>
        <div class="project-path"><FolderOpen :size="15"/><span :title="store.project.root.name">{{ store.project.root.name }}</span></div>
        <div class="search-box" @keydown.esc.stop="!$event.isComposing && cancelSearch(true)">
          <Search :size="16"/>
          <input ref="searchInput" v-model="query" placeholder="搜索节点" aria-label="搜索节点"
            @keydown.down.prevent="resultList?.querySelector('button')?.focus()">
          <LoaderCircle v-if="searching" class="spin" :size="15"/>
          <button v-if="query" class="search-cancel" aria-label="取消搜索" title="取消搜索 (Esc)" @click="cancelSearch(true)"><X/></button>
          <kbd v-else>{{ modifier }} F</kbd>
          <div v-if="query.trim()" class="search-results" :aria-busy="searching">
            <div class="search-summary" role="status">
              <span v-if="searchPage" class="search-count">{{ searchPage.nextCursor ? '已加载' : '共' }} {{ results.length }} 条{{ searchPage.nextCursor ? '，还有更多' : '' }}</span>
              <span v-if="searching">{{ searchPage ? '正在更新…' : '正在搜索…' }}</span>
              <small v-if="summary" class="partial">{{ summary }}</small>
            </div>
            <div v-if="results.length" ref="resultList" class="search-list">
              <button v-for="node in results" :key="node.nodeId" :title="node.relativePath" @click="locate(node.nodeId, true)">
                <FileText v-if="node.kind === 'text'"/><Folder v-else-if="node.kind === 'directory'"/><File v-else/>
                <span><b>{{ node.name }}</b><small>{{ node.relativePath }}</small></span><ChevronRight/>
              </button>
            </div>
            <p v-else-if="!searching && !searchError">已收录的节点中没有匹配项</p>
            <template v-if="searchError">
              <p role="alert">{{ searchError }}{{ results.length ? '。上次结果可能已过期' : '' }}</p>
              <button class="search-retry" @mousedown.prevent @click="search.read()">刷新结果</button>
            </template>
            <button v-else-if="searchPage?.nextCursor" class="search-more" :aria-disabled="searching" @mousedown.prevent @click="loadMore">继续加载</button>
          </div>
        </div>
        <nav class="top-actions">
          <button title="选择文件导入" :disabled="multiple" @click="chooseImport('file')"><Import/></button>
          <button title="选择文件夹导入" :disabled="multiple" @click="chooseImport('folder')"><FolderPlus/></button>
          <div class="refresh-actions">
            <button class="sync-button" :title="scanning ? '正在刷新' : '刷新 · '+scope+' (F5)'" aria-label="刷新" aria-keyshortcuts="F5"
              :disabled="!canRefresh" @click="sync"><RefreshCw :class="{spin:scanning}"/></button>
            <DirectoryStatus :project="store.project" :scope="scope" :disabled="!!map?.editing || navigating"
              :scanning="scanning" @locate="locate" />
          </div>
          <button title="打开项目回收站" :disabled="map?.editing" @click="openProjectBin"><Trash2/></button>
          <button title="设置" :disabled="map?.editing" @click="modal='settings'"><Settings/></button>

        </nav>
      </template>
      <button v-else class="home-settings" title="设置" :disabled="opening" @click="modal='settings'"><Settings :size="18"/></button>
    </header>

    <section v-if="!store.project" class="welcome" :inert="!!modal">
      <div class="welcome-art" aria-hidden="true">
        <span class="art-root"><Folder/></span><i class="line one"/><i class="line two"/><i class="line three"/>
        <span class="art-node n1"><FileText/></span><span class="art-node n2"><Image/></span><span class="art-node n3"><Link2/></span>
      </div>
      <h1>让文件各就其位</h1>
      <button class="primary open-root" :disabled="opening" @click="openProject()">
        <LoaderCircle v-if="opening" class="spin"/><FolderOpen v-else/>选择根文件夹
      </button>
      <div v-if="openError" class="open-error" role="alert">
        <AlertTriangle :size="16" aria-hidden="true"/><span>{{ openError }}</span>
      </div>
      <section class="recent-projects" aria-labelledby="recent-title">
        <h2 id="recent-title">已打开列表</h2>
        <p v-if="!recentProjects.length">暂无记录</p>
        <ul v-else>
          <li v-for="project in recentProjects" :key="project.recentId">
            <button class="recent-project" :disabled="opening" :title="project.displayRoot" @click="openProject(project)">
              <FolderOpen aria-hidden="true"/><span><b>{{ project.name }}</b><small>{{ project.displayRoot }}</small></span><ChevronRight aria-hidden="true"/>
            </button>
          </li>
        </ul>
      </section>
    </section>

    <section v-else class="workspace" :aria-busy="scanning" :inert="!!modal || busy">
      <div class="map-wrap">
        <div class="map-heading">
          <div v-if="multiple" class="selection-strip" role="toolbar" aria-label="批量操作">
            <b>已选 {{ store.selection.length }} 项</b>
            <button title="复制" @click="fileAction('copy')"><Copy/></button>
            <button title="剪切" @click="fileAction('cut')"><Scissors/></button>
            <button title="移入回收站" @click="requestTrash"><Trash2/></button>
            <button title="取消选择" @click="store.selectMany([])"><X/></button>
          </div>
          <div v-else title="左键拖动空白处框选，按住右键、中键或空格加左键拖动平移"><span class="live-dot"/>思维导图</div>
          <button v-if="!multiple" class="primary small" :disabled="map?.editing" @click="add()"><Plus/>添加子节点</button>
        </div>
        <MapCanvas ref="map" :connecting="connecting" @move="moveNode" @connect="connectSource" @menu="showMenu"/>
      </div>

    </section>

    <div v-if="menu" ref="menuEl" class="node-menu" role="menu" :aria-label="menu.node?'节点操作':'暂存新建项'"
      :style="{left:menu.x+'px',top:menu.y+'px'}" @contextmenu.prevent
      @keydown.down.prevent="stepMenu(1)" @keydown.up.prevent="stepMenu(-1)" @keydown.tab="menu=undefined">
      <div v-if="multiple"><b>已选 {{ store.selection.length }} 项</b></div>
      <div v-else-if="menu.node" :title="menu.node.name">新增到 <b>{{ menu.node.name }}</b></div>
      <div v-else>暂存新建项</div>
      <template v-if="!multiple">
      <button v-for="kind in kinds" :key="kind.id" role="menuitem" :data-kind="kind.id" @click="addFromMenu(kind.id)">
        <component :is="kind.icon"/>{{ kind.name }}<small v-if="kind.ext">{{ kind.ext.slice(1).toUpperCase() }}</small>
      </button>
      <hr>
      </template>
      <template v-if="menu.node?.parentId">
        <button role="menuitem" class="menu-copy" @click="fileAction('copy')"><Copy/>复制<small>{{ modifier }}+C</small></button>
        <button role="menuitem" class="menu-cut" @click="fileAction('cut')"><Scissors/>剪切<small>{{ modifier }}+X</small></button>
      </template>
      <button v-if="!multiple" role="menuitem" class="menu-paste" @click="fileAction('paste')"><ClipboardPaste/>{{ menu.node ? '粘贴到此节点' : '粘贴到根目录' }}<small>{{ modifier }}+V</small></button>
      <button v-if="menu.node" role="menuitem" class="menu-path" @click="fileAction('path')"><CopyCheck/>复制路径<small>{{ modifier }}+⇧+C</small></button>
      <template v-if="menu.node">
      <hr>
      <template v-if="!multiple">
      <button role="menuitem" class="node-details" @click="details(menu.node)"><Info/>节点详情</button>
      <button v-if="menu.node.kind==='directory'" role="menuitem" @click="menu=undefined;openSelected('open')"><FolderOpen/>打开文件夹</button>
      <button role="menuitem" @click="menu=undefined;openSelected('reveal')"><MapPin/>定位文件</button>
      <button v-if="menu.node.parentId" role="menuitem" @click="menu=undefined;rename()"><Pencil/>重命名<small>F2</small></button>
      </template>
      <button v-if="menu.node.parentId" role="menuitem" class="menu-trash" @click="requestTrash()"><Trash2/>移入回收站<small>Del</small></button>
      </template>
    </div>
    <div v-if="store.job" class="job-card">
      <LoaderCircle class="spin"/><div><b>{{ store.job.state==='cancelling'?'正在取消':store.job.op==='scan'?'正在刷新'+(syncing || '目录'):'正在应用文件变更' }}</b><span>已处理 {{ store.job.processed }} 项<template v-if="store.job.total"> / {{ store.job.total }}</template></span></div>
      <button v-if="store.job.state!=='committing' && store.job.state!=='cancelling'" @click="cancelJob">取消</button>
    </div>
    <Transition name="toast"><div v-if="store.toast" class="toast" role="status"><Info/>{{ store.toast }}</div></Transition>

    <TransferReview v-if="review" :review="review" :preparing="preparing" :running="running"
      @submit="confirmTransfer" @cancel="transfers.cancel"/>
    <div v-else-if="modal" class="modal-backdrop" @mousedown.self="closeModal">
      <section class="modal" role="dialog" aria-modal="true">
        <button class="modal-close" aria-label="关闭" :disabled="busy || description?.saving" @click="closeModal"><X/></button>
        <template v-if="selectionGone && (modal==='details' || modal==='rename' || modal==='attach')">
          <h2>原位置已找不到此文件或目录</h2>
          <p class="modal-subtitle">导图已更新。请检查文件是否已被移走或删除。</p>
          <template v-if="dirty">
            <p>请先复制未保存的修改。</p>
            <textarea readonly class="text-editor" :value="documentValue?.content.kind==='text'?textDraft:urlDraft"/>
          </template>
        </template>
        <template v-else-if="modal==='details' && store.project && store.selected">
          <div class="detail-head">
            <span class="node-type"><Folder v-if="store.selected.kind==='directory'"/><Link2 v-else-if="store.selected.kind==='url'"/><FileText v-else/>{{ kindNames[store.selected.kind] }}</span>
          </div>
          <div class="file-meta">
            <h2 class="detail-name">{{ store.selected.name }}</h2>
            <button v-if="store.selected.parentId" class="secondary rename-button" :disabled="dirty || busy || descriptionBusy" title="重命名磁盘对象" @click="rename()"><Pencil/>重命名</button>
          </div>
          <div v-if="store.selected.titleMode==='custom'" class="legacy-title">
            <span>旧标题</span>
            <span class="legacy-title-value">{{ store.selected.title }}</span>
            <button class="text-button clear-legacy-title" :disabled="dirty || busy || descriptionBusy" @click="clearLegacyTitle">清除旧标题</button>
          </div>
          <div v-if="store.selected.container" class="companion-note"><Folder/>子节点保存在 <b>{{ store.selected.container }}</b></div>
          <button v-else-if="store.selected.parentId && store.selected.kind!=='directory'" class="text-button attach-link" :disabled="dirty || busy || descriptionBusy" @click="openAttach"><Folder/>关联已有目录作为伴生目录</button>
          <template v-if="store.selected.parentId && store.selected.kind==='directory'">
            <label class="field-label" for="node-index-mode">索引方式</label>
            <select id="node-index-mode" class="index-select" :disabled="busy || descriptionBusy" :value="store.selected.indexMode" @change="changeIndexMode">
              <option value="full">完整索引</option><option value="lazy">按需索引</option><option value="entryOnly">仅登记目录</option>
            </select>
          </template>

          <p v-if="store.selected.kind==='directory' || store.selected.container" class="queue-note">{{ scanLabels[store.selected.scan] }}</p>
          <div v-if="contentLoading" class="content-empty"><LoaderCircle class="spin"/><span>正在读取内容</span></div>
          <template v-else-if="documentValue">
            <div class="editor-heading"><span>{{ documentValue.content.kind==='url'?'链接地址':'正文' }}</span><i v-if="dirty">未保存</i></div>
            <textarea v-if="documentValue.content.kind==='text'" v-model="textDraft" :readonly="busy || descriptionBusy" class="text-editor" spellcheck="false" placeholder="开始记录…"/>
            <input v-else v-model="urlDraft" :readonly="busy || descriptionBusy" class="url-editor" type="url" placeholder="https://example.com">
            <button class="primary save-button" :disabled="!dirty || busy || descriptionBusy" @click="saveContent"><Save/>保存修改 <kbd>{{ modifier }} S</kbd></button>
          </template>
          <figure v-else-if="imageUrl" class="image-preview"><img :src="imageUrl" :alt="store.selected.name"></figure>
          <div class="detail-actions">
            <button class="secondary" @click="openSelected('reveal')"><MapPin/>定位文件</button>
            <button v-if="store.selected.kind==='directory'" class="secondary" @click="openSelected('open')"><FolderOpen/>打开文件夹</button>
          </div>
          <p v-if="store.selected.state==='missing'" class="queue-note">原位置未找到{{ store.selected.container ? '关联的伴生目录' : '此项' }}。</p>
          <div v-else-if="store.selected.state!=='ok'" class="state-warning"><AlertTriangle/>{{ stateLabels[store.selected.state] }}，请先与磁盘核对。</div>
        </template>

        <template v-else-if="modal==='import' && currentSource && batch">
          <span class="modal-icon"><Import/></span>
          <p class="eyebrow">复制导入 · 剩余 {{ batch.sources.length }} 项</p>
          <h2>导入到「{{ batch.target.name }}」</h2>
          <p class="modal-subtitle import-target">项目根目录{{ batch.target.folder ? ' / ' + batch.target.folder : '' }}{{ batch.target.createCompanion ? '（将在此创建伴生目录）' : '' }}</p>
          <div class="source-card"><Folder v-if="currentSource.kind==='directory'"/><File v-else/><div><b>{{ currentSource.name }}</b><span :title="currentSource.displayPath">{{ currentSource.displayPath }}</span></div></div>
          <template v-if="currentSource.kind==='directory'">
            <label class="field-label" for="index-mode">目录索引方式</label>
            <select id="index-mode" v-model="importMode" :disabled="busy" class="modal-input">
              <option value="full">完整索引</option><option value="lazy">按需索引</option><option value="entryOnly">仅登记目录</option>
            </select>
            <p v-if="importMode!=='full'" class="queue-note">复制整个目录。{{ importMode==='entryOnly' ? '仅登记目录，内部文件不参与搜索。' : '按需扫描，未覆盖的内容暂不参与搜索。' }}</p>
          </template>
          <div v-if="importError" :class="['notice','import-warning','import-'+importError.kind]" role="alert">{{ importError.message }}</div>
          <p class="queue-note">保留原件，不覆盖同名项。{{ batch.dropped && importError?.kind!=='uncertain' ? '取消后可将暂存卡片连接到其他节点。' : '' }}</p>
          <div class="import-actions">
            <button v-if="busy && store.job?.op==='import'" class="secondary import-cancel-job" :disabled="store.job.state==='committing' || store.job.state==='cancelling'" @click="cancelJob">取消复制</button>
            <button v-else class="secondary import-cancel" :disabled="busy" @click="closeModal">{{ batch.sources.length>1 ? '取消剩余导入' : importError?.kind==='uncertain' ? '关闭' : '取消' }}</button>
            <button v-if="batch.sources.length>1 || importError?.kind!=='uncertain'" class="secondary import-skip" :disabled="busy" @click="advanceImport">{{ batch.dropped ? '跳过并移出暂存' : '跳过' }}</button>
            <button v-if="importError?.kind!=='expired' && importError?.kind!=='uncertain'" class="primary modal-primary import-copy"
              :class="{'import-keep-both':importError?.kind==='conflict'}" :disabled="busy" @click="submitImport">
              <LoaderCircle v-if="busy" class="spin"/>{{ busy ? '正在导入…' : importError?.kind==='conflict' ? '保留两者' : '确认复制' }}
            </button>
          </div>
        </template>

        <template v-else-if="modal==='rename' && store.selected">
          <p class="eyebrow">RENAME ON DISK</p><h2>重命名磁盘对象</h2>
          <p v-if="store.selected.kind!=='directory'" class="modal-subtitle">保留原扩展名。</p>
          <label class="field-label" for="rename-name">新名称</label><input id="rename-name" v-model="renameName" class="modal-input" autofocus :disabled="busy" @keydown.enter="!$event.isComposing && submitRename()">
          <label class="check-line"><input v-model="renameConflict" type="checkbox" true-value="keepBoth" false-value="fail" :disabled="busy">遇到同名项时，自动追加编号</label>
          <button class="primary modal-primary" :disabled="busy || !renameName.trim()" @click="submitRename">确认重命名</button>
        </template>

        <template v-else-if="modal==='confirm' && plan">
          <span class="modal-icon"><Check/></span><p class="eyebrow">REVIEW THE CHANGE</p><h2>确认文件变更</h2>
          <dl class="plan-paths">
            <div v-if="plan.from"><dt>原位置</dt><dd>{{ plan.from }}</dd></div>
            <div v-if="plan.op!=='trash'"><dt>{{ plan.op==='import'?'复制到':'目标位置' }}</dt><dd>{{ plan.to }}</dd></div>
            <div v-if="plan.companionTo"><dt>伴生目录</dt><dd v-if="plan.op==='trash'">{{ plan.companionFrom }}</dd><dd v-else>{{ plan.companionFrom }} <template v-if="plan.companionFrom">→</template> {{ plan.companionTo }}</dd></div>
          </dl>
          <div v-if="plan.affectedDescendants!==null" class="notice">此操作会影响 {{ plan.affectedDescendants }} 个已索引后代节点。</div>
          <template v-if="plan.op==='trash'">
            <div v-if="unindexed.length" class="unindexed-list"><p>以下 {{ unindexed.length }} 个真实项目尚未收录，也会一起移入回收站：</p><code v-for="path in unindexed" :key="path">{{ path }}</code></div>
            <label v-if="unindexed.length" class="check-line danger-check"><input v-model="trashAck" type="checkbox">我已核对以上完整清单</label>
            <div v-else class="notice">已核对整棵分支，没有发现未收录项目。优先移入系统回收站。</div>
            <label class="check-line"><input v-model="allowProjectBin" :disabled="busy" type="checkbox">系统回收站不可用时，移入项目回收站（.filemind-recycle）</label>
          </template>
          <div v-if="plan.warnings.length" class="warning-list"><p v-for="warning in plan.warnings" :key="warning"><AlertTriangle/>{{ warning }}</p></div>
          <button class="primary modal-primary" :class="{danger:plan.op==='trash'}" :disabled="busy || (plan.op==='trash' && unindexed.length>0 && !trashAck)" @click="commitPlan()"><LoaderCircle v-if="busy" class="spin"/><Check v-else/>{{ plan.op==='trash'?'确认移入回收站':'确认并执行' }}</button>
          <button class="text-button centered" :disabled="busy" @click="closeModal">取消</button>
        </template>

        <template v-else-if="modal==='attach' && store.selected">
          <span class="modal-icon"><Folder/></span><p class="eyebrow">ATTACH A COMPANION</p><h2>关联已有目录</h2>
          <p class="modal-subtitle">关联同级目录并保留子节点关系。</p>
          <label class="field-label">普通目录</label>
          <select v-model="attachDirectoryId" class="modal-input"><option v-for="node in attachCandidates" :key="node.nodeId" :value="node.nodeId">{{ node.name }} · {{ node.childCount??'?' }} 个子项</option></select>
          <div v-if="!attachCandidates.length" class="notice">当前同级没有可关联的普通目录。请先创建或导入目录。</div>
          <button class="primary modal-primary" :disabled="busy || !attachDirectoryId" @click="submitAttach">确认关联</button>
        </template>

        <template v-else-if="modal==='settings'">
          <p class="eyebrow">Arbora</p><h2>设置</h2>
          <label class="field-label">系统配色</label>
          <div class="theme-grid"><button v-for="theme in (['system','light','dark','forest'] as Theme[])" :key="theme" :class="['theme-'+theme,{selected:store.appearance.theme===theme}]" @click="setAppearance(theme)"><i/><span>{{ {system:'跟随系统',light:'明亮',dark:'深色',forest:'森林'}[theme] }}</span><Check v-if="store.appearance.theme===theme"/></button></div>
          <template v-if="windowTransparency">
            <label class="field-label" for="opacity">背景不透明度 <b>{{ Math.round(store.appearance.backgroundOpacity*100) }}%</b></label>
            <input id="opacity" class="opacity-range" type="range" min="0.55" max="1" step="0.05" :value="store.appearance.backgroundOpacity" @change="setAppearance(store.appearance.theme,Number(($event.target as HTMLInputElement).value))">
          </template>
          <ShellMenuSettings/>
        </template>

        <div v-if="descriptionNode" class="detail-description" :inert="busy || dirty">
          <DirectoryDescription ref="description" :node="descriptionNode"/>
        </div>
        <p v-if="descriptionNode && description?.dirty && descriptionNode.state!=='ok'" class="queue-note">目录状态异常，请先复制未保存的描述。</p>
        <p v-else-if="descriptionNode && (dirty || descriptionBusy)" class="queue-note">请先保存{{ dirty ? '正文' : '目录描述' }}再进行其他编辑。</p>
      </section>
    </div>
  </main>
</template>
