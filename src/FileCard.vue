<script setup lang="ts">
import {computed, onUnmounted, ref, watch} from 'vue'
import {AlertCircle, ExternalLink, File, FileSpreadsheet, FileText, Image as ImageIcon, Link2, LoaderCircle, Minus, Presentation} from 'lucide-vue-next'
import {call, useMind} from './store'
import type {NodeView} from '../contracts/v1/ipc'

const props = defineProps<{node: NodeView}>()
const emit = defineEmits<{close: []}>()
const store = useMind()
const loading = ref(false)
const error = ref('')
const text = ref('')
const address = ref('')
const imageUrl = ref('')
let requestSequence = 0

const extension = computed(() => props.node.name.match(/\.[^.]+$/)?.[0].toLowerCase() ?? '')
const textPreview = computed(() => props.node.kind === 'text' && extension.value !== '.txt')
// Mirror the native node_open allowlist for generic files.
const canOpen = computed(() => props.node.kind !== 'file' || /\.(pdf|csv)$/.test(props.node.name))
const typeName = computed(() => {
  switch (props.node.kind) {
    case 'docx': return 'Word 文档'
    case 'xlsx': return 'Excel 表格'
    case 'pptx': return 'PowerPoint 演示'
    case 'image': return '图片'
    case 'url': return '网址'
    case 'text': return extension.value === '.md' ? 'Markdown 文本' : '文本'
    case 'directory': return '文件夹'
    default: return extension.value ? `${extension.value.slice(1).toUpperCase()} 文件` : '文件'
  }
})
const kindIcon = computed(() => {
  switch (props.node.kind) {
    case 'docx':
    case 'text': return FileText
    case 'xlsx': return FileSpreadsheet
    case 'pptx': return Presentation
    case 'image': return ImageIcon
    case 'url': return Link2
    default: return File
  }
})
const status = computed(() => {
  if (loading.value) return props.node.kind === 'image' ? '正在生成预览…' : '正在读取…'
  if (error.value) return '预览不可用'
  return ['image', 'url', 'text'].includes(props.node.kind) ? `${typeName.value} · 只读预览` : typeName.value
})

function stateError() {
  switch (props.node.state) {
    case 'missing': return '文件已不存在'
    case 'conflict': return '文件状态存在冲突，请刷新后重试'
    case 'inaccessible': return '无法访问此文件'
    default: return ''
  }
}
async function loadPreview() {
  const sequence = ++requestSequence
  loading.value = false
  error.value = stateError()
  text.value = ''
  address.value = ''
  imageUrl.value = ''
  if (error.value || (!textPreview.value && !['image', 'url'].includes(props.node.kind))) return
  loading.value = true
  try {
    if (props.node.kind === 'image') {
      const image = await call('image_preview', {...store.target(props.node.nodeId), maxEdge: 1200})
      if (sequence === requestSequence) imageUrl.value = `data:${image.mime};base64,${image.base64}`
    } else {
      const data = await call('content_read', store.target(props.node.nodeId))
      if (sequence !== requestSequence) return
      if (props.node.kind === 'url') {
        if (data.content.kind !== 'url') throw Error('文件类型已改变')
        address.value = data.content.url
      } else {
        if (data.content.kind !== 'text') throw Error('文件类型已改变')
        text.value = data.content.text
      }
    }
  } catch (e: any) {
    if (sequence === requestSequence) error.value = e?.message ?? '无法读取文件预览'
  } finally {
    if (sequence === requestSequence) loading.value = false
  }
}
function retry() {
  if (!loading.value) void loadPreview()
}
function imageError() {
  imageUrl.value = ''
  error.value = '无法显示图片预览'
}
async function systemOpen() {
  await store.guard(() => call('node_open', {...store.target(props.node.nodeId), action: 'open'}))
}

watch([() => props.node.nodeId, () => props.node.kind, () => props.node.state, () => props.node.version],
  loadPreview, {immediate: true})
onUnmounted(() => { requestSequence++ })
</script>

<template>
  <section class="file-card" :data-kind="node.kind" aria-label="文件预览" @contextmenu.stop>
    <header>
      <span class="type-icon" aria-hidden="true"><component :is="kindIcon"/></span>
      <span class="file-name" :title="node.name">{{ node.name }}</span>
      <button v-if="canOpen" type="button" title="用系统程序打开" aria-label="用系统程序打开" @click="systemOpen"><ExternalLink/></button>
      <button type="button" title="收起 (Esc)" aria-label="收起文件卡片" @click="emit('close')"><Minus/></button>
    </header>

    <div v-if="loading" class="preview-message" role="status">
      <LoaderCircle class="spin"/>
      <span>{{ node.kind === 'image' ? '正在生成图片预览…' : '正在读取文件…' }}</span>
    </div>
    <div v-else-if="error" class="preview-message error" role="alert">
      <AlertCircle/>
      <span>{{ error }}</span>
      <button v-if="node.state === 'ok'" type="button" @click="retry">重试</button>
    </div>
    <div v-else-if="node.kind === 'image'" class="image-preview">
      <img v-if="imageUrl" :src="imageUrl" :alt="node.name" @error="imageError">
    </div>
    <pre v-else-if="textPreview" class="text-preview" tabindex="0" aria-label="只读文本预览">{{ text }}</pre>
    <div v-else-if="node.kind === 'url'" class="url-preview" tabindex="0" aria-label="网址">{{ address }}</div>
    <div v-else class="file-summary">
      <component :is="kindIcon" class="summary-icon"/>
      <strong>{{ typeName }}</strong>
      <span class="summary-name">{{ node.name }}</span>
      <small v-if="!canOpen">可右键节点，选择「定位文件」查看</small>
    </div>

    <footer>
      <LoaderCircle v-if="loading" class="spin"/>
      <component :is="kindIcon" v-else/>
      <span>{{ status }}</span>
    </footer>
  </section>
</template>

<style scoped lang="scss">
.file-card {
  position:absolute; z-index:6; width:100%; height:100%; min-width:0; min-height:0;
  box-sizing:border-box; display:flex; flex-direction:column; color:var(--ink); background:var(--panel);
  border:1.5px solid var(--branch,var(--brand)); border-radius:12px; overflow:hidden;
  box-shadow:0 2px 7px #16244710,0 0 0 4px color-mix(in srgb,var(--branch,var(--brand)) 13%,transparent);
  header,footer { display:flex; align-items:center; flex:none; }
  header { height:min(50px,100%); gap:10px; padding:0 10px 0 14px; border-bottom:1px solid var(--line); }
  .type-icon { display:grid; place-items:center; flex:none; width:21px; height:21px; border-radius:5px; color:white; background:var(--branch,var(--brand)); }
  .type-icon svg { width:13px; height:13px; }
  .file-name { flex:1; min-width:0; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; font-size:15px; font-weight:600; }
  button { border:0; border-radius:7px; background:none; color:var(--muted); padding:6px; display:inline-flex; align-items:center; justify-content:center; gap:5px; }
  button:hover { background:var(--soft); color:var(--branch,var(--brand)); }
  button svg,footer svg { width:15px; height:15px; flex:none; }
  .preview-message,.file-summary { flex:1; min-height:0; overflow:auto; overscroll-behavior:contain; }
  .preview-message { display:flex; flex-direction:column; align-items:center; justify-content:center; gap:10px; padding:16px; color:var(--muted); font-size:12px; text-align:center; }
  .preview-message > svg { width:28px; height:28px; }
  .preview-message.error { color:#ce6745; }
  .preview-message.error span { overflow-wrap:anywhere; }
  .preview-message button { color:var(--branch,var(--brand)); background:var(--soft); padding:5px 12px; }
  .image-preview { display:flex; flex:1; min-height:0; margin:0; padding:10px; box-sizing:border-box; }
  .image-preview img { display:block; width:100%; height:100%; min-height:0; object-fit:contain; margin:auto; }
  .text-preview,.url-preview { flex:1; min-height:0; margin:0; padding:12px 16px; box-sizing:border-box; overflow:auto; overscroll-behavior:contain; color:var(--ink); background:transparent; font:13px/1.65 'Cascadia Mono','Microsoft YaHei UI',monospace; white-space:pre-wrap; overflow-wrap:anywhere; user-select:text; }
  .url-preview { word-break:break-all; }
  .file-summary { display:flex; flex-direction:column; align-items:center; justify-content:center; gap:8px; padding:16px; text-align:center; }
  .summary-icon { width:34px; height:34px; color:var(--branch,var(--brand)); }
  .file-summary strong { font-size:14px; }
  .summary-name { max-width:100%; color:var(--muted); font-size:12px; overflow-wrap:anywhere; }
  .file-summary small { color:var(--muted); font-size:11px; }
  footer { gap:6px; min-height:36px; padding:6px 12px 7px 15px; box-sizing:border-box; border-top:1px solid var(--line); color:var(--muted); font-size:11px; }
  footer svg { width:13px; color:var(--branch,var(--brand)); }
  footer span { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  .preview-message,.image-preview,.text-preview,.url-preview,.file-summary,footer,header button { opacity:var(--detail,1); }
}
</style>
