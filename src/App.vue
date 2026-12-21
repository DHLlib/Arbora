<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  AlertTriangle, Check, ChevronRight, ExternalLink, File, FilePlus2,
  FileText, Folder, FolderOpen, FolderPlus, Image, Import, Link2, LoaderCircle,
  MapPin, Plus, RefreshCw, Save, Search, Settings, Trash2, X,
} from 'lucide-vue-next'
import MapCanvas from './MapCanvas.vue'
import { call, native, useMind } from './store'
import type {
  Appearance, Change, DocumentValue, Draft, IndexMode, NodeView, Page, Plan,
  ProjectPreview, Source, Theme,
} from '../contracts/v1/ipc'

const store = useMind()
const map = ref<InstanceType<typeof MapCanvas>>()
const searchInput = ref<HTMLInputElement>()
const opening = ref(false)
const rootPreview = ref<ProjectPreview>()
const modal = ref<'root' | 'create' | 'import' | 'rename' | 'attach' | 'confirm' | 'settings' | 'issues'>()
const parent = ref<NodeView>()
const plan = ref<Plan>()
const unindexed = ref<string[]>([])
const trashAck = ref(false)
const busy = ref(false)
const createKind = ref<Draft['kind']>('directory')
const createTitle = ref('')
const createUrl = ref('https://')
const conflict = ref<'fail' | 'keepBoth'>('fail')
const importQueue = ref<Source[]>([])
const importMode = ref<IndexMode>('full')
const renameName = ref('')
const renameConflict = ref<'fail' | 'keepBoth'>('fail')
const attachCandidates = ref<NodeView[]>([])
const attachDirectoryId = ref('')
const titleDraft = ref('')
const query = ref('')
const results = ref<NodeView[]>([])
const partial = ref(false)
const searching = ref(false)
const documentValue = ref<DocumentValue>()
const textDraft = ref('')
const urlDraft = ref('')
const imageUrl = ref('')
const contentLoading = ref(false)
const drafts = new Map<string, { value: DocumentValue; text: string; url: string }>()
let contentSequence = 0
let searchSequence = 0
let searchTimer = 0
let unlistenClose: (() => void) | undefined

const kinds: { id: Draft['kind']; name: string; hint: string }[] = [
  { id: 'directory', name: '文件夹', hint: '可直接容纳子节点' },
  { id: 'text', name: '文本', hint: 'TXT · 应用内编辑' },
  { id: 'docx', name: 'Word', hint: 'DOCX · 系统应用编辑' },
  { id: 'xlsx', name: 'Excel', hint: 'XLSX · 系统应用编辑' },
  { id: 'pptx', name: 'PPT', hint: 'PPTX · 系统应用编辑' },
  { id: 'url', name: '网址', hint: 'URL · 保存 HTTP(S) 链接' },
]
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
const selectedIsDocument = computed(() => ['text', 'url'].includes(store.selected?.kind ?? ''))

function closeModal() {
  if (!busy.value) modal.value = undefined
}
function showChange(next: Change) {
  return store.guard(async () => {
    plan.value = await store.plan(next)
    unindexed.value = []
    trashAck.value = false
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
async function chooseRoot() {
  await store.guard(async () => {
    opening.value = true
    try {
      const { sources } = await call('sources_pick', { kind: 'folder', multiple: false })
      if (!sources[0]) return
      rootPreview.value = await call('project_preview', { sourceId: sources[0].sourceId })
      modal.value = 'root'
    } finally { opening.value = false }
  })
}
async function confirmRoot() {
  if (!rootPreview.value?.choices[0]) return
  busy.value = true
  await store.guard(async () => {
    await store.start(rootPreview.value!.previewId, rootPreview.value!.choices[0] as 'open' | 'bind')
    modal.value = undefined
    await nextTick()
    map.value?.fit()
    if (store.project) await loadContent(store.project.root)
  })
  busy.value = false
}
function add(to?: NodeView) {
  parent.value = to ?? store.selected ?? store.project?.root
  if (!parent.value) return
  createKind.value = 'directory'
  createTitle.value = ''
  createUrl.value = 'https://'
  conflict.value = 'fail'
  modal.value = 'create'
}
async function previewCreate() {
  if (!parent.value || !createTitle.value.trim()) return
  const draft = {
    kind: createKind.value,
    title: createTitle.value.trim(),
    ...(createKind.value === 'url' ? { url: createUrl.value.trim() } : {}),
  } as Draft
  try {
    plan.value = await store.plan({
      op: 'create', parentId: parent.value.nodeId, draft, conflict: conflict.value,
    })
    modal.value = 'confirm'
  } catch (error: any) {
    if (error?.code === 'NAME_CONFLICT') {
      conflict.value = 'keepBoth'
      store.say('发现同名项。再次点击“核对变更”将自动保留两者')
    } else store.report(error)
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
async function chooseImport(kind: 'file' | 'folder' = 'file') {
  await store.guard(async () => {
    const { sources } = await call('sources_pick', { kind, multiple: true })
    await beginImport(sources)
  })
}
async function previewImport() {
  const source = currentSource.value
  if (!source || !parent.value) return
  try {
    plan.value = await store.plan({
      op: 'import', parentId: parent.value.nodeId, sourceId: source.sourceId,
      indexMode: source.kind === 'file' ? 'full' : importMode.value, conflict: conflict.value,
    })
    modal.value = 'confirm'
  } catch (error: any) {
    if (error?.code === 'NAME_CONFLICT') {
      conflict.value = 'keepBoth'
      store.say('发现同名项。再次核对时将保留两者')
    } else store.report(error)
  }
}
async function commitPlan() {
  if (!plan.value) return
  busy.value = true
  await store.guard(async () => {
    await store.commit(plan.value!)
    const completedImport = importQueue.value.length > 0 && plan.value?.op === 'import'
    if (completedImport) importQueue.value.shift()
    modal.value = undefined
    plan.value = undefined
    await nextTick()
    if (store.selectedId) map.value?.focus(store.selectedId)
    if (completedImport && importQueue.value.length) {
      conflict.value = 'fail'
      modal.value = 'import'
    }
  })
  busy.value = false
}
function rename(node?: NodeView) {
  const target = node ?? store.selected
  if (!target?.parentId) return
  store.selectedId = target.nodeId
  renameName.value = target.name
  renameConflict.value = 'fail'
  modal.value = 'rename'
}
async function previewRename() {
  const node = store.selected
  if (!node) return
  try {
    plan.value = await store.plan({
      op: 'rename', nodeId: node.nodeId, newName: renameName.value,
      title: node.titleMode === 'custom'
        ? { titleMode: 'custom', title: node.title } : { titleMode: 'auto' },
      conflict: renameConflict.value,
    })
    modal.value = 'confirm'
  } catch (error: any) {
    if (error?.code === 'NAME_CONFLICT') {
      renameConflict.value = 'keepBoth'
      store.say('发现同名项。再次核对时将保留两者')
    } else store.report(error)
  }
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
function previewAttach() {
  if (!store.selected || !attachDirectoryId.value) return
  void showChange({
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
  documentValue.value = undefined
  if (!node || node.state !== 'ok') return
  const cached = drafts.get(node.nodeId)
  if (cached) {
    documentValue.value = cached.value
    textDraft.value = cached.text
    urlDraft.value = cached.url
    return
  }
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
  if (!node || !value || !dirty.value) return
  const content = value.content.kind === 'text'
    ? { kind: 'text' as const, text: textDraft.value }
    : { kind: 'url' as const, url: urlDraft.value }
  await store.guard(async () => {
    const result = await call('content_write', {
      ...store.target(node.nodeId), expectedVersion: node.version,
      contentVersion: value.contentVersion, content,
    })
    documentValue.value = { content: result.content, contentVersion: result.contentVersion }
    drafts.delete(node.nodeId)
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
  if (!query.value.trim()) { results.value = []; return }
  const sequence = ++searchSequence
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
  window.clearTimeout(searchTimer)
  searchTimer = window.setTimeout(() => void search(), 180)
}
async function locate(node: NodeView) {
  results.value = []
  await store.guard(async () => {
    await store.locate(node.nodeId)
    await nextTick()
    map.value?.focus(node.nodeId)
  })
}
async function locateIssue(nodeId: string) {
  modal.value = undefined
  await store.guard(async () => {
    await store.locate(nodeId)
    await nextTick()
    map.value?.focus(nodeId)
  })
}
async function sync() {
  const node = store.selected ?? store.project?.root
  if (!node) return
  await store.guard(async () => {
    const job = await call('sync_scan', store.target(node.nodeId))
    await store.wait(job.jobId)
    await store.reload()
    store.say('已与当前目录核对')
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
  if (dirty.value && !window.confirm('当前编辑尚未保存，仍要关闭项目吗？')) return
  await store.guard(async () => {
    await store.close()
    drafts.clear()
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
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
    event.preventDefault(); void saveContent()
  }
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f') {
    event.preventDefault(); searchInput.value?.focus()
  }
  if (event.key === 'Escape') { results.value = []; closeModal() }
}
watch(() => store.selectedId, (next, previous) => {
  if (previous && documentValue.value) drafts.set(previous, {
    value: documentValue.value, text: textDraft.value, url: urlDraft.value,
  })
  titleDraft.value = store.selected?.title ?? ''
  void loadContent(store.selected)
})
watch(() => store.selected?.title, value => { titleDraft.value = value ?? '' })
watch(() => store.project?.revision, (next, previous) => {
  if (next !== previous && store.selected && !dirty.value) void loadContent(store.selected)
})
watch(() => store.appearance, value => {
  document.documentElement.dataset.theme = value.theme
  document.documentElement.style.setProperty('--background-opacity', String(value.backgroundOpacity))
}, { deep: true, immediate: true })
onMounted(() => {
  window.addEventListener('keydown', keydown)
  if (native) void getCurrentWindow().onCloseRequested(event => {
    if (store.job) {
      event.preventDefault()
      store.say('文件任务仍在执行，请等待完成或先取消任务')
    } else if (dirty.value && !window.confirm('当前编辑尚未保存，仍要退出吗？')) {
      event.preventDefault()
    }
  }).then(unlisten => { unlistenClose = unlisten })
  store.install((sources, position) => {
    const target = position ? map.value?.dropAt(position.x, position.y) : undefined
    void store.guard(() => beginImport(sources, target))
  })
})
onUnmounted(() => {
  window.removeEventListener('keydown', keydown)
  window.clearTimeout(searchTimer)
  unlistenClose?.()
})
</script>

<template>
  <main class="app-shell">
    <header class="topbar">
      <button class="brand" title="返回导图" @click="map?.fit()">
        <span class="brand-mark"><i/><i/><i/></span>
        <span>FileMind</span>
      </button>
      <template v-if="store.project">
        <div class="project-path"><FolderOpen :size="15"/><span>{{ store.project.root.title }}</span></div>
        <div class="search-box">
          <Search :size="16"/>
          <input ref="searchInput" v-model="query" placeholder="搜索已索引的节点" @input="queueSearch" @focus="query && search()">
          <LoaderCircle v-if="searching" class="spin" :size="15"/>
          <kbd v-else>Ctrl F</kbd>
          <div v-if="results.length || (query && !searching)" class="search-results">
            <button v-for="node in results" :key="node.nodeId" @click="locate(node)">
              <FileText v-if="node.kind === 'text'"/><Folder v-else-if="node.kind === 'directory'"/><File v-else/>
              <span><b>{{ node.title }}</b><small>{{ node.name }}</small></span><ChevronRight/>
            </button>
            <p v-if="!results.length">没有匹配的已索引节点</p>
            <small v-if="partial" class="partial">部分目录尚未索引，结果可能不完整</small>
          </div>
        </div>
        <nav class="top-actions">
          <button title="选择文件导入" @click="chooseImport('file')"><Import/></button>
          <button title="选择文件夹导入" @click="chooseImport('folder')"><FolderPlus/></button>
          <button title="与磁盘核对" @click="sync"><RefreshCw/></button>
          <button class="issue-button" title="核对问题" @click="modal='issues'">
            <AlertTriangle/><em v-if="store.issues.length">{{ store.issues.length }}</em>
          </button>
          <button title="外观设置" @click="modal='settings'"><Settings/></button>
          <button title="关闭当前项目" @click="closeProject"><X/></button>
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
      <button class="primary open-root" :disabled="opening" @click="chooseRoot">
        <LoaderCircle v-if="opening" class="spin"/><FolderOpen v-else/>选择根文件夹
      </button>
      <small>Windows 离线版 · 文件不会被上传</small>
    </section>

    <section v-else class="workspace">
      <div class="map-wrap">
        <div class="map-heading">
          <div><span class="live-dot"/>思维导图</div>
          <button class="primary small" @click="add()"><Plus/>添加子节点</button>
        </div>
        <MapCanvas ref="map" @open="node => { store.selectedId=node.nodeId; openSelected() }" @add="add" @move="moveNode"/>
        <div class="canvas-hint">拖动空白处平移 · 滚轮缩放 · 拖动节点调整分支 · 将外部文件拖到目标节点</div>
      </div>

      <aside v-if="store.selected" class="inspector">
        <div class="inspector-head">
          <span class="node-type"><Folder v-if="store.selected.kind==='directory'"/><Link2 v-else-if="store.selected.kind==='url'"/><FileText v-else/>{{ kindNames[store.selected.kind] }}</span>
          <button title="在资源管理器中定位" @click="openSelected('reveal')"><MapPin/></button>
        </div>
        <label class="field-label" for="node-title">导图标题</label>
        <div class="title-editor">
          <input id="node-title" v-model="titleDraft" maxlength="160" @keyup.enter="saveTitle">
          <button title="保存标题" :disabled="!titleDraft.trim() || titleDraft.trim()===store.selected.title" @click="saveTitle"><Check/></button>
        </div>
        <button v-if="store.selected.titleMode==='custom'" class="text-button" @click="resetTitle">恢复为文件名称</button>
        <div class="file-meta"><span>磁盘名称</span><button v-if="store.selected.parentId" title="重命名磁盘对象" @click="rename()">{{ store.selected.name }}<FilePlus2/></button><b v-else>{{ store.project.root.title }}</b></div>
        <div v-if="store.selected.container" class="companion-note"><Folder/>子节点保存在 <b>{{ store.selected.container }}</b></div>
        <button v-else-if="store.selected.parentId && store.selected.kind!=='directory'" class="text-button attach-link" @click="openAttach"><Folder/>关联已有目录作为伴生目录</button>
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
        <div v-else-if="!selectedIsDocument && store.selected.kind!=='image'" class="content-empty">
          <component :is="store.selected.kind==='directory'?Folder:File"/>
          <p>{{ store.selected.kind==='directory'?'在导图中组织这个文件夹，或使用系统资源管理器查看。':'使用系统默认应用查看和编辑此文件。' }}</p>
        </div>
        <div class="inspector-actions">
          <button class="secondary" @click="add(store.selected)"><Plus/>添加子节点</button>
          <button class="secondary" @click="openSelected()"><ExternalLink/>{{ store.selected.kind==='url'?'打开链接':'系统打开' }}</button>
        </div>
        <button v-if="store.selected.parentId" class="danger-button" @click="requestTrash"><Trash2/>移入回收站</button>
        <div v-if="store.selected.state!=='ok'" class="state-warning"><AlertTriangle/>此节点与磁盘状态不一致，请先与磁盘核对。</div>
      </aside>
    </section>

    <div v-if="store.job" class="job-card">
      <LoaderCircle class="spin"/><div><b>{{ store.job.op==='scan'?'正在核对目录':'正在应用文件变更' }}</b><span>已处理 {{ store.job.processed }} 项<template v-if="store.job.total"> / {{ store.job.total }}</template></span></div>
      <button v-if="store.job.state!=='committing'" @click="cancelJob">取消</button>
    </div>
    <Transition name="toast"><div v-if="store.toast" class="toast"><Check/>{{ store.toast }}</div></Transition>

    <div v-if="modal" class="modal-backdrop" @mousedown.self="closeModal">
      <section class="modal" role="dialog" aria-modal="true">
        <button class="modal-close" :disabled="busy" @click="closeModal"><X/></button>
        <template v-if="modal==='root' && rootPreview">
          <span class="modal-icon"><FolderOpen/></span><p class="eyebrow">OPEN A ROOT FOLDER</p>
          <h2>{{ rootPreview.status==='new'?'绑定新的根文件夹':rootPreview.choices.length?'打开 FileMind 项目':'需要核对项目索引' }}</h2>
          <p class="path-display">{{ rootPreview.displayRoot }}</p>
          <div v-if="rootPreview.status==='new'" class="notice">将扫描现有文件和文件夹，生成导图及隐藏的 <code>.filemind</code> 索引。原始资料不会被移动。</div>
          <div v-else-if="rootPreview.choices.length" class="notice">将读取现有索引，并核对根目录中的外部变化。</div>
          <div v-else class="notice">检测到无法识别的 <code>.filemind</code> 或旧版索引。当前开发版不会覆盖它，请先在资源管理器中保留原件。</div>
          <div v-if="rootPreview.sampleNames.length" class="sample-list"><span v-for="name in rootPreview.sampleNames" :key="name">{{ name }}</span></div>
          <button v-if="rootPreview.choices.length" class="primary modal-primary" @click="confirmRoot">{{ rootPreview.status==='new'?'绑定并生成导图':'打开项目' }}<ChevronRight/></button>
        </template>

        <template v-else-if="modal==='create'">
          <p class="eyebrow">NEW CHILD NODE</p><h2>添加子节点</h2>
          <p class="modal-subtitle">父节点 · {{ parent?.title }}</p>
          <div class="kind-grid">
            <button v-for="kind in kinds" :key="kind.id" :class="{selected:createKind===kind.id}" @click="createKind=kind.id">
              <Folder v-if="kind.id==='directory'"/><FileText v-else-if="kind.id==='text'"/><Link2 v-else-if="kind.id==='url'"/><File v-else/>
              <b>{{ kind.name }}</b><small>{{ kind.hint }}</small>
            </button>
          </div>
          <label class="field-label">名称</label><input v-model="createTitle" class="modal-input" autofocus placeholder="输入名称，无需填写扩展名" @keyup.enter="previewCreate">
          <template v-if="createKind==='url'"><label class="field-label">网址</label><input v-model="createUrl" class="modal-input" type="url" placeholder="https://example.com"></template>
          <label v-if="conflict==='keepBoth'" class="check-line"><input type="checkbox" checked disabled>发现同名项时保留两者</label>
          <button class="primary modal-primary" :disabled="!createTitle.trim()" @click="previewCreate">核对变更<ChevronRight/></button>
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
          <button class="primary modal-primary" @click="previewImport">核对复制计划<ChevronRight/></button>
        </template>

        <template v-else-if="modal==='rename' && store.selected">
          <p class="eyebrow">RENAME ON DISK</p><h2>重命名磁盘对象</h2>
          <p class="modal-subtitle">导图自定义标题会保留。文件需要保留原扩展名。</p>
          <label class="field-label">新名称</label><input v-model="renameName" class="modal-input" autofocus @keyup.enter="previewRename">
          <button class="primary modal-primary" :disabled="!renameName.trim()" @click="previewRename">核对重命名<ChevronRight/></button>
        </template>

        <template v-else-if="modal==='confirm' && plan">
          <span class="modal-icon"><Check/></span><p class="eyebrow">REVIEW THE CHANGE</p><h2>确认文件变更</h2>
          <dl class="plan-paths">
            <div v-if="plan.from"><dt>原位置</dt><dd>{{ plan.from }}</dd></div>
            <div><dt>{{ plan.op==='import'?'复制到':'目标位置' }}</dt><dd>{{ plan.to }}</dd></div>
            <div v-if="plan.companionTo"><dt>伴生目录</dt><dd>{{ plan.companionFrom }} <template v-if="plan.companionFrom">→</template> {{ plan.companionTo }}</dd></div>
          </dl>
          <div v-if="plan.affectedDescendants!==null" class="notice">此操作会影响 {{ plan.affectedDescendants }} 个已索引后代节点。</div>
          <template v-if="plan.op==='trash'">
            <div v-if="unindexed.length" class="unindexed-list"><p>以下 {{ unindexed.length }} 个真实项目尚未收录，也会一起移入回收站：</p><code v-for="path in unindexed" :key="path">{{ path }}</code></div>
            <label v-if="unindexed.length" class="check-line danger-check"><input v-model="trashAck" type="checkbox">我已核对以上完整清单</label>
            <div v-else class="notice">已核对整棵分支，没有发现未收录项目。目标将进入 Windows 回收站。</div>
          </template>
          <div v-if="plan.warnings.length" class="warning-list"><p v-for="warning in plan.warnings" :key="warning"><AlertTriangle/>{{ warning }}</p></div>
          <button class="primary modal-primary" :class="{danger:plan.op==='trash'}" :disabled="busy || (plan.op==='trash' && unindexed.length>0 && !trashAck)" @click="commitPlan"><LoaderCircle v-if="busy" class="spin"/><Check v-else/>{{ plan.op==='trash'?'确认移入回收站':'确认并执行' }}</button>
          <button class="text-button centered" :disabled="busy" @click="closeModal">取消</button>
        </template>

        <template v-else-if="modal==='attach' && store.selected">
          <span class="modal-icon"><Folder/></span><p class="eyebrow">ATTACH A COMPANION</p><h2>关联已有目录</h2>
          <p class="modal-subtitle">将同级普通目录关联给「{{ store.selected.title }}」。磁盘文件保持原位，原目录节点的子项会转移到该文件下。</p>
          <label class="field-label">普通目录</label>
          <select v-model="attachDirectoryId" class="modal-input"><option v-for="node in attachCandidates" :key="node.nodeId" :value="node.nodeId">{{ node.name }} · {{ node.childCount??'?' }} 个子项</option></select>
          <div v-if="!attachCandidates.length" class="notice">当前同级没有可关联的普通目录。请先创建或导入目录。</div>
          <button class="primary modal-primary" :disabled="!attachDirectoryId" @click="previewAttach">核对关联<ChevronRight/></button>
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
          <div v-if="!store.issues.length" class="content-empty"><Check/><p>目前没有发现需要处理的问题。</p></div>
          <div v-for="issue in store.issues" :key="issue.issueId" class="issue-row"><AlertTriangle/><div><b>{{ issue.message }}</b><span>{{ issue.nodeId??'项目索引' }} · {{ issue.reason }}</span></div><button v-if="issue.nodeId" @click="locateIssue(issue.nodeId)">查看</button></div>
          <button class="secondary modal-primary" @click="modal=undefined;sync()"><RefreshCw/>重新核对当前分支</button>
        </template>
      </section>
    </div>
  </main>
</template>
