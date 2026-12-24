<script setup lang="ts">
import {computed, nextTick, onMounted, onUnmounted, ref, watch} from 'vue'
import {Check, ExternalLink, GripVertical, LoaderCircle, Minus, Save, AlertCircle, Link2} from 'lucide-vue-next'
import {call, useMind} from './store'
import type {NodeView, Change} from '../contracts/v1/ipc'
import {isTextFormat, textDraftStem, textFormats, type TextDraft, type TextFormat} from './staging'

const modifier = navigator.platform.startsWith('Mac') ? '⌘' : 'Ctrl'
const props = defineProps<{
  node?: NodeView
  draft?: TextDraft
  parent?: NodeView
  localStatus: 'saving' | 'saved' | 'error'
  snap: boolean
}>()
const emit = defineEmits<{
  edit: [string, string, TextFormat]
  close: [force?: boolean]
  created: [string | undefined]
  recover: [string, string, TextFormat]
  flush: []
  drag: [PointerEvent]
}>()
const store = useMind()
const target = props.node && store.target(props.node.nodeId)
const file = ref(props.node)
const draftFormat = ref<TextFormat>(props.draft?.format ?? 'txt')
const extension = computed(() => file.value?.name.match(/\.[^.]+$/)?.[0] ?? '.' + draftFormat.value)
const format = computed(() => {
  const suffix = extension.value.slice(1).toLowerCase()
  return isTextFormat(suffix) ? suffix : 'txt'
})
const originalStem = computed(() => file.value?.name.slice(0, -extension.value.length))
const title = ref(originalStem.value ?? props.draft?.title ?? '')
const text = ref(props.draft?.text ?? '')
const original = ref('')
const contentVersion = ref('')
const loading = ref(!!file.value), saving = ref(false)
const error = ref(''), conflict = ref(false)
const heading = ref<HTMLInputElement>(), body = ref<HTMLTextAreaElement>()
// Preserve the exact name on content-only edits, including names like notes.txt.txt.
const originalTitle = computed(() => title.value === originalStem.value)
const stem = computed(() => originalTitle.value ? title.value : textDraftStem(title.value, format.value))
const filename = computed(() => stem.value + extension.value)
const dirty = computed(() => !!file.value && (filename.value !== file.value.name || text.value !== original.value))
const canEdit = computed(() => !saving.value && !loading.value && (!file.value || !!contentVersion.value))
const status = computed(() => {
  if (saving.value) return '正在保存…'
  if (loading.value) return '正在读取…'
  if (file.value) return dirty.value ? '未保存' : '已保存'
  if (props.localStatus === 'error') return '无法暂存到本机'
  if (props.localStatus === 'saving') return '暂存中…'
  return props.parent ? '创建到「' + props.parent.name + '」' : '已暂存'
})
const count = computed(() => text.value.length)
let disposed = false
watch([title, text, draftFormat], () => {
  if (props.draft) emit('edit', title.value, text.value, draftFormat.value)
  if (!conflict.value && canEdit.value) error.value = ''
}, {flush:'sync'})

function changeFormat(event: Event) {
  const next = (event.target as HTMLSelectElement).value
  if (file.value || !isTextFormat(next)) return
  // A typed suffix matching the old selection should not become part of the new stem.
  title.value = textDraftStem(title.value, draftFormat.value)
  draftFormat.value = next
}

async function readFile() {
  if (!target) return
  loading.value = true
  error.value = ''
  try {
    const {node} = await call('node_get', target)
    const data = await call('content_read', target)
    if (disposed) return
    if (data.content.kind !== 'text') throw Error('文件类型已改变')
    file.value = node
    title.value = originalStem.value ?? ''
    original.value = text.value = data.content.text
    contentVersion.value = data.contentVersion
    conflict.value = false
  } catch (e:any) {
    error.value = e?.message ?? '无法读取文件'
  } finally { loading.value = false }
}
function flagConflict() {
  conflict.value = true
  error.value = '磁盘文件已变化。可暂存当前修改，再打开最新版本。'
}
async function checkDisk() {
  if (!target || saving.value || loading.value || disposed || !contentVersion.value) return
  const before = contentVersion.value
  try {
    const data = await call('content_read', target)
    if (!disposed && !saving.value && before === contentVersion.value && data.contentVersion !== before) flagConflict()
  } catch {
    if (!disposed && !saving.value && before === contentVersion.value) flagConflict()
  }
}
watch(() => store.selected?.version, () => {
  if (file.value && store.selected?.nodeId === file.value.nodeId && store.selected.version !== file.value.version) void checkDisk()
})
watch(() => props.parent?.nodeId, () => { error.value = ''; heading.value?.focus() })
onMounted(() => {
  if (target) {
    void readFile()
    window.addEventListener('focus', checkDisk)
  } else {
    heading.value?.focus({preventScroll:true})
    heading.value?.select()
  }
})
onUnmounted(() => { disposed = true; window.removeEventListener('focus', checkDisk) })

function minimize() {
  if (saving.value) return
  if (dirty.value) emit('recover', title.value, text.value, format.value)
  else emit('close', true)
}
async function save(close = false): Promise<boolean> {
  if (saving.value) return false
  if (!target && !props.parent) {
    emit('flush')
    if (close) emit('close', true)
    return true
  }
  if (target && !dirty.value) {
    if (close) emit('close', true)
    return true
  }
  if (!canEdit.value || conflict.value) return false
  if (!stem.value) {
    error.value = '请输入文件名'
    heading.value?.focus()
    return false
  }
  error.value = ''
  saving.value = true
  let wroteText = false
  try {
    if (!target && props.parent) {
      const plan = await store.plan({op:'create',parentId:props.parent.nodeId,
        draft:{kind:'text',title:stem.value,text:text.value,format:format.value},conflict:'fail'})
      const created = await store.commit(plan)
      emit('created', created?.nodeId)
      return true
    }
    if (!target || !file.value) return false
    const node = file.value
    const rename: Change | undefined = filename.value !== node.name ? {
      op:'rename',nodeId:node.nodeId,newName:filename.value,conflict:'fail',
      title:node.titleMode === 'custom' ? {titleMode:'custom',title:node.title} : {titleMode:'auto'},
    } : undefined
    // Validate the requested name before writing. Saving content changes the
    // file key and version, so an earlier rename plan must not be committed.
    if (rename) {
      const {node: current} = await call('node_get', target)
      if (current.version !== node.version || (await call('content_read', target)).contentVersion !== contentVersion.value) {
        flagConflict()
        return false
      }
      await store.plan(rename)
    }
    if (text.value !== original.value) {
      const result = await call('content_write', {...target, expectedVersion:node.version,
        contentVersion:contentVersion.value,content:{kind:'text',text:text.value}})
      file.value = result.node
      original.value = text.value
      contentVersion.value = result.contentVersion
      wroteText = true
    }
    if (rename) {
      const updated = await store.commit(await store.plan(rename))
      if (!updated || updated.nodeId !== node.nodeId) throw Error('请重新打开文件检查名称')
      file.value = updated
      title.value = originalStem.value ?? ''
    } else await store.reload()
    if (close) emit('close', true)
    return true
  } catch (e:any) {
    if (['STALE_VERSION','SOURCE_CHANGED','CONTENT_CHANGED','NOT_FOUND'].includes(e?.code)) flagConflict()
    else error.value = (wroteText ? '正文已保存。' : '') + (e?.code === 'NAME_CONFLICT' ? '名称已存在，请换一个名称' : e?.message ?? '未能保存，请重试')
    return false
  } finally { saving.value = false }
}
async function systemOpen() {
  if (target && (!dirty.value || await save())) {
    await store.guard(() => call('node_open', {...target,action:'open'}))
  }
}
async function toggleBranch() {
  const node = file.value
  if (!node || loading.value || saving.value) return
  // A view-only toggle keeps the version. A scan during expansion can change
  // it, so never advance the draft's write version past its original snapshot.
  saving.value = true
  try {
    const updated = await store.toggle(node)
    if (updated.version !== node.version) flagConflict()
    else file.value = updated
  } catch (e:any) {
    if (e?.code === 'STALE_VERSION') flagConflict()
    else throw e
  } finally { saving.value = false }
}
function hotkey(e:KeyboardEvent) {
  if (e.isComposing || e.keyCode === 229) return
  if (e.key === 'Escape') { e.preventDefault(); minimize() }
  else if ((e.ctrlKey || e.metaKey) && (e.key.toLowerCase()==='s' || e.key==='Enter')) {
    e.preventDefault()
    if (props.parent && e.key !== 'Enter') emit('flush')
    else void save()
  } else if (e.key === 'Enter' && e.target === heading.value) {
    e.preventDefault()
    void nextTick(() => body.value?.focus())
  }
}
function reloadFile() {
  if (!dirty.value || window.confirm('放弃当前修改，重新读取磁盘文件吗？')) void readFile()
}
defineExpose({save, minimize, dirty, saving, hotkey, toggleBranch})
</script>
<template>
  <section class="text-card" :class="{snap}" :data-mode="node?'file':parent?'create':'draft'"
    :aria-label="node?'编辑文本文件':parent?'新建文本文件':'暂存文本'" @keydown.stop="hotkey" @contextmenu.stop>
    <header>
      <button v-if="draft && !parent" class="grip" title="拖动文本卡片" @pointerdown="emit('drag',$event)"><GripVertical/></button>
      <span class="type-t">T</span>
      <input v-model="title" ref="heading" class="note-title" aria-label="文件名" placeholder="未命名文本" maxlength="240" :disabled="!canEdit" spellcheck="false">
      <select v-if="!node" class="note-format" aria-label="文本格式" :value="draftFormat" :disabled="!canEdit" @change="changeFormat">
        <option v-for="item in textFormats" :key="item" :value="item">{{ item.toUpperCase() }}</option>
      </select>
      <span v-else-if="originalTitle || !title.trimEnd().toLowerCase().endsWith(extension.toLowerCase())" class="ext">{{ extension }}</span>
      <button v-if="node" title="用系统程序打开" :disabled="saving" @click="systemOpen"><ExternalLink/></button>
      <button :disabled="saving" :title="dirty?'暂存修改并收起 (Esc)':'收起 (Esc)'" aria-label="收起文本卡片" @click="minimize"><Minus/></button>
    </header>
    <textarea v-model="text" ref="body" aria-label="正文" placeholder="正文…" :disabled="!canEdit" spellcheck="false"/>
    <div v-if="error" class="note-error" role="alert"><AlertCircle/>{{ error }}</div>
    <footer>
      <span class="note-status" :title="status">
        <LoaderCircle v-if="saving || loading" class="spin"/>
        <Link2 v-else-if="!file"/><i v-else-if="dirty"/><Check v-else/>
        <span>{{ status }}</span>
      </span>
      <span class="count">{{ count }} 字</span>
      <button v-if="parent" class="action confirm-create" :disabled="!canEdit" :title="modifier + ' + Enter'" @click="save()">确认创建</button>
      <button v-else-if="!node" class="action" @click="minimize">收起</button>
      <template v-else-if="conflict || (!loading && !contentVersion)">
        <button class="reload" @click="reloadFile">重读</button>
        <button v-if="dirty" class="action" @click="minimize">暂存副本</button>
      </template>
      <button v-else class="action note-save" :disabled="!canEdit || !dirty" :title="modifier + ' + S'" @click="save()"><Save/>保存</button>
    </footer>
  </section>
</template>
<style scoped lang="scss">
.text-card {
  position:absolute; z-index:6; width:min(368px, calc(100% - 32px)); height:248px;
  display:flex; flex-direction:column; color:var(--ink); background:var(--panel);
  border:1.5px solid var(--brand); border-radius:16px; overflow:hidden;
  box-shadow:0 12px 38px #1e215122,0 0 0 4px color-mix(in srgb,var(--brand) 10%,transparent);
  transform-origin:var(--origin, 20% 50%); animation:expand-note .16s ease-out;
  &[data-mode="draft"] { border-style:dashed; }
  &[data-mode="file"] {
    animation:none;
    border-color:var(--branch);
    border-radius:12px;
    box-shadow:0 2px 7px #16244710,0 0 0 4px color-mix(in srgb,var(--branch) 13%,transparent);
    header { height:min(50px,100%); gap:10px; }
    .type-t { flex:none; background:var(--branch); }
    input:focus { box-shadow:inset 0 -1px var(--branch); }
    .action { background:var(--branch); }
    .note-status svg { color:var(--branch); }
    textarea,footer,.note-error,header button,.ext { opacity:var(--detail,1); }
  }
  &.snap { border-style:solid; box-shadow:0 0 0 6px color-mix(in srgb,var(--brand) 20%,transparent); }
  header,footer { display:flex;align-items:center;gap:7px;flex:none; }
  header { height:50px; padding:0 10px 0 14px; border-bottom:1px solid var(--line); }
  .type-t { background:#169d91; color:white; font:bold 13px/21px 'Segoe UI'; width:21px; border-radius:5px; text-align:center; }
  input,textarea { background:transparent; color:inherit; outline:none; border:none; min-width:0; flex:1; }
  input { font-size:15px; font-weight:600; padding:4px 0; }
  input:focus { box-shadow:inset 0 -1px var(--brand); }
  .note-format { flex:none; padding:4px 6px; border:1px solid var(--line); border-radius:6px; background:var(--panel); color:var(--ink); font-size:12px; }
  .note-format:focus-visible { outline:2px solid var(--brand); }
  textarea { resize:none; padding:12px 16px; min-height:42px; font-size:14px; line-height:1.65; overscroll-behavior:contain; }
  .ext,.count,.note-status { font-size:11px;color:var(--muted); }
  button { border:0;border-radius:7px;background:none;color:var(--muted);padding:6px;display:inline-flex;align-items:center;gap:5px; }
  button:hover { background:var(--soft);color:var(--brand); }
  button svg,.note-status svg,.note-error svg { width:15px;height:15px;flex:none; }
  .grip { cursor:grab; padding:6px 0; touch-action:none; }
  .note-error { display:flex;align-items:center;gap:6px;padding:6px 14px;font-size:12px;color:#ce6745;overflow-wrap:anywhere;max-height:58px;overflow:auto; }
  footer { padding:7px 12px 8px 15px; border-top:1px solid var(--line); font-size:12px; }
  .action { background:var(--brand);color:white;min-height:28px;padding:5px 11px; }
  .action:hover { background:color-mix(in srgb,var(--brand) 90%,black);color:white; }
  .action:disabled { opacity:.55; }
  .note-status { display:flex;align-items:center;gap:5px;flex:1;min-width:0; }
  .note-status span { text-overflow:ellipsis;overflow:hidden;white-space:nowrap; }
  .note-status svg { color:var(--brand);width:13px; }
  .note-status i { width:6px;height:6px;border-radius:50%;background:#df9440; }
}
@keyframes expand-note { from { opacity:.4; transform:scale(.68); } to { opacity:1;transform:scale(1); } }
@media (prefers-reduced-motion:reduce) { .text-card { animation:none; } }
</style>
