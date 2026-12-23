<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  AlertTriangle, ArrowLeft, Check, ChevronRight, ExternalLink, File, FilePlus2,
  FileText, Folder, FolderOpen, FolderPlus, Image, Import, Link2, LoaderCircle,
  MapPin, Plus, RefreshCw, Save, Search, Settings, Trash2, X, Info,
} from 'lucide-vue-next'
import MapCanvas from './MapCanvas.vue'
import { kinds } from './nodeKinds'
import { call, native, useMind } from './store'
import type {
  Appearance, Change, DocumentValue, Draft, IndexMode, NodeView, Page, Plan,
  RecentProject, SearchResult, Source, Theme,
} from '../contracts/v1/ipc'

const store = useMind()
const map = ref<InstanceType<typeof MapCanvas>>()
const menu = ref<{node?: NodeView; x: number; y: number; anchor: {x: number; y: number}}>()
const menuEl = ref<HTMLElement>()
const searchInput = ref<HTMLInputElement>()
const opening = ref(false)
const recentProjects = ref<RecentProject[]>([])
const modal = ref<'details' | 'import' | 'rename' | 'attach' | 'confirm' | 'settings' | 'issues'>()
const parent = ref<NodeView>()
const plan = ref<Plan>()
const unindexed = ref<string[]>([])
const trashAck = ref(false)
const allowProjectBin = ref(true)
const connecting = ref('')
const busy = ref(false)
const ignoringIssue = ref('')
const conflict = ref<'fail' | 'keepBoth'>('fail')
const importQueue = ref<Source[]>([])
const importMode = ref<IndexMode>('full')
const renameName = ref('')
const renameConflict = ref<'fail' | 'keepBoth'>('fail')
const attachCandidates = ref<NodeView[]>([])
const attachDirectoryId = ref('')
const titleDraft = ref('')
const query = ref('')
const results = ref<SearchResult[]>([])
const partial = ref(false)
const searching = ref(false)
const documentValue = ref<DocumentValue>()
const textDraft = ref('')
const urlDraft = ref('')
const imageUrl = ref('')
const selectionGone = computed(() => !!store.selectedId && store.selectedId !== store.selected?.nodeId)
const contentLoading = ref(false)
let contentSequence = 0
let searchSequence = 0
let recentSequence = 0
let searchTimer = 0
let unlistenClose: (() => void) | undefined

const kindNames: Record<string, string> = {
  directory: '文件夹', text: '文本', docx: 'Word', xlsx: 'Excel',
  pptx: 'PPT', image: '图片', url: '网址', file: '文件',
}
const currentSource = computed(() => importQueue.value[0])
const dirty = computed(() => {
  const content = documentValue.value?.content
  return content?.kind === 'text' ? content.text !== textDraft.value
    : content?.kind === 'url' ? content.url !== urlDraft.value : false
})

function closeModal() {
  if (busy.value) return
  if (modal.value === 'details' && dirty.value && !window.confirm('正文修改尚未保存，放弃修改吗？')) return
  modal.value = undefined
  importQueue.value = []
  plan.value = undefined
}
function showChange(next: Change) {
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
  })
}
async function openProject(recent?: RecentProject) {
  if (opening.value || store.project) return
  opening.value = true
  try {
    const project = recent
      ? await call('project_recent_open', { recentId: recent.recentId })
      : await call('project_pick_open', {})
    if (project) {
      store.start(project)
      await nextTick()
      map.value?.fit()
    }
  } catch (error) { store.report(error) }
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
  results.value = []
  query.value = ''
  searchSequence++
  if (node) store.selectedId = node.nodeId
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
  menu.value = undefined
  store.selectedId = node.nodeId
  titleDraft.value = node.title
  modal.value = 'details'
  void loadContent(node)
}
function activate(node: NodeView) {
  if (node.kind === 'image' || (node.kind === 'text' && !/\.txt$/i.test(node.name))) details(node)
  else {
    store.selectedId = node.nodeId
    void openSelected()
  }
}
async function beginImport(sources: Source[], target?: NodeView) {
  if (!sources.length || !store.project) return
  parent.value = target ?? store.selected ?? store.project.root
  importQueue.value = [...sources]
  importMode.value = 'full'
  conflict.value = 'fail'
  modal.value = 'import'
}
async function connectSource(node: NodeView, source: Source, indexMode: IndexMode) {
  if (busy.value || modal.value || connecting.value) return
  const session = store.session.sessionId
  connecting.value = source.sourceId
  try {
    const copy = await store.plan({
      op: 'import', parentId: node.nodeId, sourceId: source.sourceId, indexMode, conflict: 'fail',
    })
    if (session !== store.session.sessionId) return
    const result = await store.commit(copy)
    if (session !== store.session.sessionId) return
    const remaining = map.value?.removeSource(source.sourceId)
    await nextTick()
    if (result && !remaining) map.value?.focus(result.nodeId)
  } catch (e: any) {
    if (e?.code === 'NAME_CONFLICT') store.say('目标已有同名项，未覆盖。请换一个节点或使用工具栏导入并保留两者')
    else store.report(e)
  } finally { connecting.value = '' }
}
async function chooseImport(kind: 'file' | 'folder' = 'file') {
  await store.guard(async () => {
    const { sources } = await call('sources_pick', { kind, multiple: true })
    await beginImport(sources)
  })
}
async function submitImport() {
  const source = currentSource.value
  if (!source || !parent.value) return
  await commitPlan({
    op: 'import', parentId: parent.value.nodeId, sourceId: source.sourceId,
    indexMode: source.kind === 'file' ? 'full' : importMode.value, conflict: conflict.value,
  })
}
async function commitPlan(change?: Change) {
  if (busy.value) return
  busy.value = true
  try {
    const action = change ? await store.plan(change) : plan.value
    if (!action) return
    await store.commit(action,allowProjectBin.value)
    const completedImport = importQueue.value.length > 0 && action.op === 'import'
    if (completedImport) map.value?.removeSource(importQueue.value.shift()!.sourceId)
    modal.value = undefined
    plan.value = undefined
    await nextTick()
    if (store.selectedId) map.value?.focus(store.selectedId)
    if (completedImport && importQueue.value.length) {
      conflict.value = 'fail'
      modal.value = 'import'
    }
  } catch (error) { store.report(error) }
  finally { busy.value = false }
}
function rename(node?: NodeView) {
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
  if (!node?.parentId) return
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
  })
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
  const node = store.selected
  if (node?.parentId) void showChange({ op: 'trash', nodeId: node.nodeId })
}
async function openProjectBin() {
  if (!store.project) return
  try { await call('node_open',{...store.target(store.project.root.nodeId),action:'projectBin'}) }
  catch (e:any) { if(e?.code==='NOT_FOUND')store.say('项目回收站为空');else store.report(e) }
}
async function saveTitle() {
  const node = store.selected
  if (!node || !titleDraft.value.trim() || titleDraft.value.trim() === node.title) return
  await store.guard(async () => {
    await call('node_title', {
      ...store.target(node.nodeId), expectedVersion: node.version,
      titleMode: 'custom', title: titleDraft.value.trim(),
    })
    await store.reload()
    store.say('导图标题已更新，磁盘名称未改变')
  })
}
async function resetTitle() {
  const node = store.selected
  if (!node) return
  await store.guard(async () => {
    await call('node_title', {
      ...store.target(node.nodeId), expectedVersion: node.version, titleMode: 'auto',
    })
    await store.reload()
  })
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
  if (!node || !value || !dirty.value || selectionGone.value) return
  const content = value.content.kind === 'text'
    ? { kind: 'text' as const, text: textDraft.value }
    : { kind: 'url' as const, url: urlDraft.value }
  await store.guard(async () => {
    const result = await call('content_write', {
      ...store.target(node.nodeId), expectedVersion: node.version,
      contentVersion: value.contentVersion, content,
    })
    documentValue.value = { content: result.content, contentVersion: result.contentVersion }
    await store.reload()
    store.say('已保存到磁盘')
  })
}
async function openSelected(action: 'open' | 'reveal' = 'open') {
  const node = store.selected
  if (!node) return
  await store.guard(() => call('node_open', { ...store.target(node.nodeId), action }))
}
async function moveNode(node: NodeView, destination: NodeView) {
  await showChange({
    op: 'move', nodeId: node.nodeId, parentId: destination.nodeId,
    beforeId: null, conflict: 'fail',
  })
}
async function search() {
  const sequence = ++searchSequence
  if (!query.value.trim() || !store.project) { results.value = []; searching.value = false; return }
  searching.value = true
  await store.guard(async () => {
    const page = await call('nodes_search', {
      ...store.session, query: query.value.trim(), cursor: null, limit: 100,
    })
    if (sequence !== searchSequence) return
    results.value = page.items
    partial.value = page.partial
  })
  if (sequence === searchSequence) searching.value = false
}
function queueSearch() {
  searchSequence++
  window.clearTimeout(searchTimer)
  searchTimer = window.setTimeout(() => void search(), 180)
}
async function locate(node: NodeView) {
  results.value = []
  query.value = ''
  searchSequence++
  searching.value = false
  await locateIssue(node.nodeId)
}
async function locateIssue(nodeId: string) {
  modal.value = undefined
  await store.guard(async () => {
    const visible = await store.locate(nodeId)
    await nextTick()
    map.value?.focus(visible)
    if (visible !== nodeId) store.say('原位置已缺失，已定位到上级节点')
  })
}
async function ignoreIssue(issueId: string) {
  if (ignoringIssue.value || !store.project) return
  ignoringIssue.value = issueId
  try {
    await call('issue_ignore', { ...store.session, issueId })
    await store.reload()
  } catch (error) {
    store.report(error)
    await store.guard(() => store.reload())
  } finally {
    ignoringIssue.value = ''
  }
}
async function sync() {
  const node = store.selected ?? store.project?.root
  if (!node) return
  await store.guard(async () => {
    const job = await call('sync_scan', store.target(node.nodeId))
    await store.wait(job.jobId)
    await store.reload()
    store.say(store.selected?.state==='ok'?'已与磁盘核对':'该节点仍有异常，请查看核对问题')
  })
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
  if (map.value && !map.value.prepareClose()) return
  if (dirty.value && !window.confirm('当前编辑尚未保存，仍要关闭项目吗？')) return
  await store.guard(async () => {
    await store.close()
    query.value = ''
    searchSequence++
    searching.value = false
    window.clearTimeout(searchTimer)
    documentValue.value = undefined
    results.value = []
  })
}
function cancelJob() {
  if (store.job) void store.guard(() => call('job_cancel', {
    ...store.session, jobId: store.job!.jobId,
  }))
}
function keydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229 || map.value?.editing) return
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
    event.preventDefault(); void saveContent()
  }
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f') {
    event.preventDefault(); searchInput.value?.focus()
  }
  if (event.key === 'Escape') { menu.value = undefined; results.value = []; closeModal() }
}
watch(modal, (next, previous) => {
  if (previous === 'details' && next !== 'details') {
    contentSequence++
    documentValue.value = undefined
    imageUrl.value = ''
  }
})
watch(() => store.selected?.title, value => { titleDraft.value = value ?? '' })
watch(() => store.project?.revision, (next, previous) => {
  if (next !== previous && query.value.trim()) queueSearch()
})
watch(() => store.selected?.version, () => {
  if (modal.value === 'details' && !selectionGone.value && store.selected && !dirty.value) void loadContent(store.selected)
})
watch(selectionGone, gone => {
  if (gone) menu.value = undefined
})
watch(() => store.job?.op, (next, previous) => {
  if (previous === 'scan' && !next && query.value && partial.value) queueSearch()
})
watch(() => store.appearance, value => {
  document.documentElement.dataset.theme = value.theme
  document.documentElement.style.setProperty('--background-opacity', String(value.backgroundOpacity))
}, { deep: true, immediate: true })
onMounted(() => {
  window.addEventListener('keydown', keydown)
  window.addEventListener('pointerdown', dismissMenu, true)
  window.addEventListener('wheel', dismissMenu, true)
  window.addEventListener('blur', dismissMenu)
  window.addEventListener('resize', dismissMenu)
  if (native) void getCurrentWindow().onCloseRequested(event => {
    if (map.value?.saving || (store.job && store.job.op !== 'scan')) {
      event.preventDefault()
      store.say('文件任务仍在执行，请等待完成或先取消任务')
    } else if ((map.value && !map.value.prepareClose()) || (dirty.value && !window.confirm('当前编辑尚未保存，仍要退出吗？'))) {
      event.preventDefault()
    }
  }).then(unlisten => { unlistenClose = unlisten })
  store.install((sources, position) => {
    menu.value = undefined
    if (!store.project || !map.value) return store.say('请先打开项目，再把文件拖到画布上')
    if (!sources.length) return store.say('无法读取拖入的来源，请检查文件和访问权限')
    map.value.stage(sources, position)
  })
})
onUnmounted(() => {
  window.removeEventListener('keydown', keydown)
  window.removeEventListener('pointerdown', dismissMenu, true)
  window.removeEventListener('wheel', dismissMenu, true)
  window.removeEventListener('blur', dismissMenu)
  window.removeEventListener('resize', dismissMenu)
  window.clearTimeout(searchTimer)
  unlistenClose?.()
})
</script>

<template>
  <main class="app-shell">
    <header class="topbar" :inert="map?.editing">
      <button class="brand" title="返回导图" @click="map?.fit()">
        <span class="brand-mark"><i/><i/><i/></span>
        <span>FileMind</span>
      </button>
      <template v-if="store.project">
        <button class="home-link" title="关闭当前项目并返回首页" @click="closeProject"><ArrowLeft :size="15"/>返回首页</button>
        <div class="project-path"><FolderOpen :size="15"/><span>{{ store.project.root.title }}</span></div>
        <div class="search-box">
          <Search :size="16"/>
          <input ref="searchInput" v-model="query" placeholder="搜索已索引的节点" @input="queueSearch" @focus="query && search()">
          <LoaderCircle v-if="searching" class="spin" :size="15"/>
          <kbd v-else>Ctrl F</kbd>
          <div v-if="results.length || (query && !searching)" class="search-results">
            <button v-for="node in results" :key="node.nodeId" :title="node.relativePath" @click="locate(node)">
              <FileText v-if="node.kind === 'text'"/><Folder v-else-if="node.kind === 'directory'"/><File v-else/>
              <span><b>{{ node.title }}</b><small>{{ node.relativePath }}</small></span><ChevronRight/>
            </button>
            <p v-if="!results.length">没有匹配的已索引节点</p>
            <small v-if="partial" class="partial">部分目录尚未索引，结果可能不完整</small>
          </div>
        </div>
        <nav class="top-actions">
          <button title="选择文件导入" @click="chooseImport('file')"><Import/></button>
          <button title="选择文件夹导入" @click="chooseImport('folder')"><FolderPlus/></button>
          <button title="与磁盘核对" @click="sync"><RefreshCw/></button>
          <button title="打开项目回收站" @click="openProjectBin"><Trash2/></button>
          <button class="issue-button" :title="store.project.issueCount ? '核对问题' : '目录核对正常'" @click="modal='issues'">
            <template v-if="store.project.issueCount"><AlertTriangle/><em>{{ store.project.issueCount }}</em></template>
            <Check v-else/>
          </button>
          <button title="外观设置" @click="modal='settings'"><Settings/></button>

        </nav>
      </template>
    </header>

    <section v-if="!store.project" class="welcome">
      <div class="welcome-art" aria-hidden="true">
        <span class="art-root"><Folder/></span><i class="line one"/><i class="line two"/><i class="line three"/>
        <span class="art-node n1"><FileText/></span><span class="art-node n2"><Image/></span><span class="art-node n3"><Link2/></span>
      </div>
      <p class="eyebrow">YOUR FILES, IN CONTEXT</p>
      <h1>让文件各就其位，<br>也让思路清晰可见。</h1>
      <p class="welcome-copy">把一个真实文件夹变成思维导图。资料仍保留在本地，节点关系与文件位置始终对应。</p>
      <button class="primary open-root" :disabled="opening" @click="openProject()">
        <LoaderCircle v-if="opening" class="spin"/><FolderOpen v-else/>选择根文件夹
      </button>
      <small>Windows 离线版 · 文件不会被上传</small>
      <section class="recent-projects" aria-labelledby="recent-title">
        <h2 id="recent-title">已打开列表</h2>
        <p v-if="!recentProjects.length">打开过的文件夹会显示在这里。</p>
        <ul v-else>
          <li v-for="project in recentProjects" :key="project.recentId">
            <button class="recent-project" :disabled="opening" :title="project.displayRoot" @click="openProject(project)">
              <FolderOpen aria-hidden="true"/><span><b>{{ project.name }}</b><small>{{ project.displayRoot }}</small></span><ChevronRight aria-hidden="true"/>
            </button>
          </li>
        </ul>
      </section>
    </section>

    <section v-else class="workspace" :aria-busy="store.indexing">
      <div class="map-wrap">
        <div class="map-heading">
          <div><span class="live-dot"/>思维导图</div>
          <button class="primary small" :disabled="map?.editing" @click="add()"><Plus/>添加子节点</button>
        </div>
        <MapCanvas ref="map" :connecting="connecting" @open="activate" @move="moveNode" @connect="connectSource" @menu="showMenu"/>
      </div>

    </section>

    <div v-if="menu" ref="menuEl" class="node-menu" role="menu" :aria-label="menu.node?'节点操作':'暂存新建项'"
      :style="{left:menu.x+'px',top:menu.y+'px'}" @contextmenu.prevent
      @keydown.down.prevent="stepMenu(1)" @keydown.up.prevent="stepMenu(-1)" @keydown.tab="menu=undefined">
      <div v-if="menu.node">新增到 <b>{{ menu.node.title }}</b></div>
      <div v-else>暂存新建项</div>
      <button v-for="kind in kinds" :key="kind.id" role="menuitem" :data-kind="kind.id" @click="addFromMenu(kind.id)">
        <component :is="kind.icon"/>{{ kind.name }}<small v-if="kind.ext">{{ kind.ext.slice(1).toUpperCase() }}</small>
      </button>
      <template v-if="menu.node">
      <hr>
      <button role="menuitem" class="node-details" @click="details(menu.node)"><Info/>节点详情与编辑</button>
      <button role="menuitem" @click="menu=undefined;openSelected('reveal')"><MapPin/>在资源管理器中定位</button>
      <button v-if="menu.node.parentId" role="menuitem" @click="menu=undefined;rename()"><FilePlus2/>重命名文件或目录</button>
      <button v-if="menu.node.parentId" role="menuitem" class="menu-trash" @click="menu=undefined;requestTrash()"><Trash2/>移入回收站</button>
      </template>
    </div>
    <div v-if="store.job" class="job-card">
      <LoaderCircle class="spin"/><div><b>{{ store.job.op==='scan'?'正在核对目录':'正在应用文件变更' }}</b><span>已处理 {{ store.job.processed }} 项<template v-if="store.job.total"> / {{ store.job.total }}</template></span></div>
      <button v-if="store.job.state!=='committing'" @click="cancelJob">取消</button>
    </div>
    <Transition name="toast"><div v-if="store.toast" class="toast"><Check/>{{ store.toast }}</div></Transition>

    <div v-if="modal" class="modal-backdrop" @mousedown.self="closeModal">
      <section class="modal" role="dialog" aria-modal="true">
        <button class="modal-close" :disabled="busy" @click="closeModal"><X/></button>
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
          <label class="field-label" for="node-title">导图标题</label>
          <div class="title-editor">
            <input id="node-title" v-model="titleDraft" maxlength="160" @keyup.enter="saveTitle">
            <button title="保存标题" :disabled="!titleDraft.trim() || titleDraft.trim()===store.selected.title" @click="saveTitle"><Check/></button>
          </div>
          <button v-if="store.selected.titleMode==='custom'" class="text-button" @click="resetTitle">恢复为文件名称</button>
          <div class="file-meta"><span>磁盘名称</span><button v-if="store.selected.parentId" :disabled="dirty" title="重命名磁盘对象" @click="rename()">{{ store.selected.name }}<FilePlus2/></button><b v-else>{{ store.project.root.title }}</b></div>
          <div v-if="store.selected.container" class="companion-note"><Folder/>子节点保存在 <b>{{ store.selected.container }}</b></div>
          <button v-else-if="store.selected.parentId && store.selected.kind!=='directory'" class="text-button attach-link" :disabled="dirty" @click="openAttach"><Folder/>关联已有目录作为伴生目录</button>
          <template v-if="store.selected.parentId && store.selected.kind==='directory'">
            <label class="field-label" for="node-index-mode">索引方式</label>
            <select id="node-index-mode" class="index-select" :value="store.selected.indexMode" @change="changeIndexMode">
              <option value="full">完整索引</option><option value="lazy">按需索引</option><option value="entryOnly">仅登记目录</option>
            </select>
          </template>

          <div v-if="contentLoading" class="content-empty"><LoaderCircle class="spin"/><span>正在读取内容</span></div>
          <template v-else-if="documentValue">
            <div class="editor-heading"><span>{{ documentValue.content.kind==='url'?'链接地址':'正文' }}</span><i v-if="dirty">未保存</i></div>
            <textarea v-if="documentValue.content.kind==='text'" v-model="textDraft" class="text-editor" spellcheck="false" placeholder="开始记录…"/>
            <input v-else v-model="urlDraft" class="url-editor" type="url" placeholder="https://example.com">
            <button class="primary save-button" :disabled="!dirty" @click="saveContent"><Save/>保存修改 <kbd>Ctrl S</kbd></button>
          </template>
          <figure v-else-if="imageUrl" class="image-preview"><img :src="imageUrl" :alt="store.selected.title"></figure>
          <div class="detail-actions">
            <button class="secondary" @click="openSelected('reveal')"><MapPin/>定位文件</button>
            <button class="secondary" @click="openSelected()"><ExternalLink/>{{ store.selected.kind==='url'?'打开链接':'系统打开' }}</button>
          </div>
          <div v-if="store.selected.state!=='ok'" class="state-warning"><AlertTriangle/>此节点与磁盘状态不一致，请先与磁盘核对。</div>
        </template>

        <template v-else-if="modal==='import' && currentSource">
          <span class="modal-icon"><Import/></span><p class="eyebrow">COPY INTO YOUR MAP</p><h2>导入到「{{ parent?.title }}」</h2>
          <div class="source-card"><Folder v-if="currentSource.kind==='directory'"/><File v-else/><div><b>{{ currentSource.name }}</b><span>{{ currentSource.displayPath }}</span></div></div>
          <div class="notice">导入会复制来源，不会移动或删除原文件。运行中的应用文件夹会被直接拒绝。</div>
          <template v-if="currentSource.kind==='directory'">
            <label class="field-label" for="index-mode">目录索引方式</label>
            <select id="index-mode" v-model="importMode" class="modal-input">
              <option value="full">完整索引 · 自动建立整棵分支</option><option value="lazy">按需索引 · 展开时读取下一层</option><option value="entryOnly">仅登记目录 · 不读取内部条目</option>
            </select>
          </template>
          <p v-if="importQueue.length>1" class="queue-note">本次还有 {{ importQueue.length }} 个顶层项目，将逐项核对。</p>
          <label class="check-line"><input v-model="conflict" type="checkbox" true-value="keepBoth" false-value="fail" :disabled="busy">遇到同名项时，为副本自动改名</label>
          <button class="primary modal-primary" :disabled="busy" @click="submitImport">确认复制</button>
        </template>

        <template v-else-if="modal==='rename' && store.selected">
          <p class="eyebrow">RENAME ON DISK</p><h2>重命名磁盘对象</h2>
          <p class="modal-subtitle">导图自定义标题会保留。文件需要保留原扩展名。</p>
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
            <div v-else class="notice">已核对整棵分支，没有发现未收录项目。优先移入 Windows 回收站。</div>
            <label class="check-line"><input v-model="allowProjectBin" :disabled="busy" type="checkbox">系统回收站不可用时，移入项目回收站（.filemind-recycle）</label>
          </template>
          <div v-if="plan.warnings.length" class="warning-list"><p v-for="warning in plan.warnings" :key="warning"><AlertTriangle/>{{ warning }}</p></div>
          <button class="primary modal-primary" :class="{danger:plan.op==='trash'}" :disabled="busy || (plan.op==='trash' && unindexed.length>0 && !trashAck)" @click="commitPlan()"><LoaderCircle v-if="busy" class="spin"/><Check v-else/>{{ plan.op==='trash'?'确认移入回收站':'确认并执行' }}</button>
          <button class="text-button centered" :disabled="busy" @click="closeModal">取消</button>
        </template>

        <template v-else-if="modal==='attach' && store.selected">
          <span class="modal-icon"><Folder/></span><p class="eyebrow">ATTACH A COMPANION</p><h2>关联已有目录</h2>
          <p class="modal-subtitle">将同级普通目录关联给「{{ store.selected.title }}」。磁盘文件保持原位，原目录节点的子项会转移到该文件下。</p>
          <label class="field-label">普通目录</label>
          <select v-model="attachDirectoryId" class="modal-input"><option v-for="node in attachCandidates" :key="node.nodeId" :value="node.nodeId">{{ node.name }} · {{ node.childCount??'?' }} 个子项</option></select>
          <div v-if="!attachCandidates.length" class="notice">当前同级没有可关联的普通目录。请先创建或导入目录。</div>
          <button class="primary modal-primary" :disabled="busy || !attachDirectoryId" @click="submitAttach">确认关联</button>
        </template>

        <template v-else-if="modal==='settings'">
          <p class="eyebrow">APPEARANCE</p><h2>外观设置</h2>
          <label class="field-label">系统配色</label>
          <div class="theme-grid"><button v-for="theme in (['system','light','dark','forest'] as Theme[])" :key="theme" :class="['theme-'+theme,{selected:store.appearance.theme===theme}]" @click="setAppearance(theme)"><i/><span>{{ {system:'跟随系统',light:'明亮',dark:'深色',forest:'森林'}[theme] }}</span><Check v-if="store.appearance.theme===theme"/></button></div>
          <label class="field-label" for="opacity">背景不透明度 <b>{{ Math.round(store.appearance.backgroundOpacity*100) }}%</b></label>
          <input id="opacity" class="opacity-range" type="range" min="0.55" max="1" step="0.05" :value="store.appearance.backgroundOpacity" @change="setAppearance(store.appearance.theme,Number(($event.target as HTMLInputElement).value))">
          <p class="setting-note">只调整窗口背景，文字和控件保持清晰。</p>
        </template>

        <template v-else-if="modal==='issues'">
          <p class="eyebrow">DISK RECONCILIATION</p><h2>目录核对</h2>
          <p class="modal-subtitle">忽略只会从待处理列表和计数中移除已确认的告警，不会修改磁盘文件或节点关系；文件恢复后再次缺失会重新提醒。</p>
          <div v-if="!store.issues.length" class="content-empty"><Check/><p>目前没有发现需要处理的问题。</p></div>
          <div v-for="issue in store.issues" :key="issue.issueId" class="issue-row">
            <AlertTriangle/><div><b>{{ issue.message }}</b><span>{{ issue.paths.join('、') || issue.nodeId || '项目索引' }}</span></div>
            <div class="issue-actions">
              <button v-if="issue.nodeId" :disabled="!!ignoringIssue" @click="locateIssue(issue.nodeId)">{{ issue.reason==='missing' && issue.part==='self' ? '查看上级' : '查看' }}</button>
              <button class="issue-ignore" :disabled="!!ignoringIssue" @click="ignoreIssue(issue.issueId)"><LoaderCircle v-if="ignoringIssue===issue.issueId" class="spin"/>{{ ignoringIssue===issue.issueId ? '处理中' : '忽略告警' }}</button>
            </div>
          </div>
          <button class="secondary modal-primary" @click="modal=undefined;sync()"><RefreshCw/>重新核对当前分支</button>
        </template>
      </section>
    </div>
  </main>
</template>
