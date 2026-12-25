<script setup lang="ts">
import {computed, onUnmounted, ref, watch} from 'vue'
import {
  AlertCircle, BookOpen, ExternalLink, File, FileArchive, FileAudio, FileSpreadsheet,
  FileText, FileVideo, Folder, Image as ImageIcon, Link2, LoaderCircle, MapPin, Minus, Presentation,
} from 'lucide-vue-next'
import {fileType, type FileType} from './fileAssociations'
import {call, useMind} from './store'
import type {NodeView} from '../contracts/v1/ipc'

const props = defineProps<{node: NodeView}>()
const emit = defineEmits<{close: []}>()
const store = useMind()
const loading = ref(false)
const error = ref('')
const address = ref('')
const imageUrl = ref('')
let requestSequence = 0

const types = {
  docx: ['Word 文档', FileText],
  xlsx: ['Excel 表格', FileSpreadsheet],
  pptx: ['PowerPoint 演示', Presentation],
  image: ['图片', ImageIcon],
  url: ['网址', Link2],
  directory: ['文件夹', Folder],
  video: ['视频', FileVideo],
  audio: ['音频', FileAudio],
  archive: ['压缩包', FileArchive],
  pdf: ['PDF 文档', FileText],
  document: ['文档', FileText],
  spreadsheet: ['电子表格', FileSpreadsheet],
  presentation: ['演示文稿', Presentation],
  text: ['文本', FileText],
  ebook: ['电子书', BookOpen],
} as const satisfies Record<FileType | Exclude<NodeView['kind'], 'file'>, readonly [string, typeof File]>

// Classification changes the summary only. Preview and URL validation use the native kind.
const type = computed(() => props.node.kind === 'file' ? fileType(props.node.name) : props.node.kind)
const canOpen = computed(() => type.value !== undefined)
const kindIcon = computed(() => type.value ? types[type.value][1] : File)
const typeName = computed(() => {
  const ext = props.node.name.match(/\.([a-z0-9]{1,10})$/i)?.[1].toUpperCase()
  if (!type.value) return ext ? `${ext} 文件` : '文件'
  const label = types[type.value][0]
  return props.node.kind === 'file' && ext && type.value !== 'pdf' ? `${ext} ${label}` : label
})
const status = computed(() => {
  if (loading.value) return props.node.kind === 'image' ? '正在生成预览…' : '正在读取…'
  if (error.value) return '预览不可用'
  return ['image', 'url'].includes(props.node.kind) ? `${typeName.value} · 只读预览` : typeName.value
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
  address.value = ''
  imageUrl.value = ''
  if (error.value || !['image', 'url'].includes(props.node.kind)) return
  loading.value = true
  try {
    if (props.node.kind === 'image') {
      const image = await call('image_preview', {...store.target(props.node.nodeId), maxEdge: 1200})
      if (sequence === requestSequence) imageUrl.value = `data:${image.mime};base64,${image.base64}`
    } else {
      const data = await call('content_read', store.target(props.node.nodeId))
      if (sequence !== requestSequence) return
      if (data.content.kind !== 'url') throw Error('文件类型已改变')
      address.value = data.content.url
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
async function fileAction() {
  const action = canOpen.value ? 'open' : 'reveal'
  await store.guard(() => call('node_open', {...store.target(props.node.nodeId), action}))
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
      <button v-if="canOpen" type="button" title="用系统程序打开" aria-label="用系统程序打开" @click="fileAction"><ExternalLink/></button>
      <button v-else type="button" title="定位文件" aria-label="定位文件" @click="fileAction"><MapPin/>定位</button>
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
    <div v-else-if="node.kind === 'url'" class="url-preview" tabindex="0" aria-label="网址">{{ address }}</div>
    <div v-else class="file-summary">
      <component :is="kindIcon" class="summary-icon"/>
      <strong>{{ typeName }}</strong>
      <span class="summary-name">{{ node.name }}</span>
      <small v-if="!canOpen">为安全起见，此文件仅支持定位</small>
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
  .url-preview { flex:1; min-height:0; margin:0; padding:12px 16px; box-sizing:border-box; overflow:auto; overscroll-behavior:contain; color:var(--ink); background:transparent; font:13px/1.65 'Cascadia Mono','Microsoft YaHei UI',monospace; white-space:pre-wrap; overflow-wrap:anywhere; user-select:text; }
  .url-preview { word-break:break-all; }
  .file-summary { display:flex; flex-direction:column; align-items:center; justify-content:center; gap:8px; padding:16px; text-align:center; }
  .summary-icon { width:34px; height:34px; color:var(--branch,var(--brand)); }
  .file-summary strong { font-size:14px; }
  .summary-name { max-width:100%; color:var(--muted); font-size:12px; overflow-wrap:anywhere; }
  .file-summary small { color:var(--muted); font-size:11px; }
  footer { gap:6px; min-height:36px; padding:6px 12px 7px 15px; box-sizing:border-box; border-top:1px solid var(--line); color:var(--muted); font-size:11px; }
  footer svg { width:13px; color:var(--branch,var(--brand)); }
  footer span { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  .preview-message,.image-preview,.url-preview,.file-summary,footer,header button { opacity:var(--detail,1); }
}
</style>
