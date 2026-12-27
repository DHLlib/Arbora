<script setup lang="ts">
import {computed, onBeforeUnmount, ref, watch} from 'vue'
import {Check, LoaderCircle, RefreshCw} from 'lucide-vue-next'
import {call, useMind} from './store'
import type {DirectoryInfo, NodeView} from '../contracts/v1/ipc'

const props = defineProps<{node: NodeView}>()
const store = useMind()
const info = ref<DirectoryInfo>()
const editor = ref<HTMLTextAreaElement>()
const value = ref('')
const error = ref('')
const loading = ref(false)
const saving = ref(false)
const count = computed(() => Array.from(value.value).length)
const dirty = computed(() => !!info.value && value.value !== info.value.description)
const editable = computed(() => props.node.state === 'ok' && !!info.value && !saving.value && !loading.value)
const label = computed(() => props.node.kind === 'directory' ? '目录描述' : '伴生目录描述 · ' + props.node.container)
let sequence = 0
onBeforeUnmount(() => ++sequence)

async function load(reset = false) {
  const request = ++sequence
  loading.value = true
  try {
    const next = await call('directory_info', store.target(props.node.nodeId))
    if (sequence !== request) return
    if (!reset && dirty.value && (info.value?.description !== next.description ||
        info.value?.previousDescription !== next.previousDescription)) {
      error.value = '描述已变化，请复制草稿后重新读取。'
      return
    }
    if (reset || !dirty.value) value.value = next.description
    info.value = next
    error.value = ''
  } catch (e:any) {
    if (sequence === request) error.value = e?.message ?? '无法读取描述'
  } finally {
    if (sequence === request) loading.value = false
  }
}
watch(() => props.node.nodeId, () => {
  info.value = undefined
  value.value = ''
  void load(true)
}, {immediate:true})
watch(() => props.node.version, () => {
  if (!saving.value && props.node.version !== info.value?.version) void load()
})
function reread() {
  if (!dirty.value || window.confirm('放弃当前描述草稿，重新读取吗？')) void load(true)
}
async function save(): Promise<boolean> {
  if (saving.value) return false
  if (!dirty.value) return true
  const current = info.value
  if (!editable.value || !current || count.value > 4096) return false
  if (current.needsUpgrade && value.value.trim() && !window.confirm('首次保存目录描述会将当前项目的 .filemind 升级为第 2 版。仅支持第 1 版索引的旧客户端将无法打开这个项目。是否升级并保存？')) return false
  if (current.previousDescription && !window.confirm('旧描述对应的目录身份已变化。确认将当前文字保存给此目录并替换旧描述吗？')) return false
  const request = ++sequence
  saving.value = true
  try {
    const text = value.value.trim() ? value.value : ''
    const saved = await call('directory_describe', {
      ...store.target(props.node.nodeId), expectedVersion:current.version, description:text,
      confirmUpgrade:current.needsUpgrade, confirmIdentity:!!current.previousDescription,
    })
    if (request !== sequence) return false
    info.value = {...saved, description:text, previousDescription:null, needsUpgrade:current.needsUpgrade && !text}
    value.value = text
    error.value = ''
    await store.guard(store.reload)
    return true
  } catch (e:any) {
    if (request === sequence) error.value = e?.message ?? '描述未保存，已保留草稿'
    return false
  } finally {
    if (request === sequence) saving.value = false
  }
}
function focus() { editor.value?.focus() }
defineExpose({dirty, saving, save, focus})
</script>

<template>
  <div class="directory-description">
    <div class="description-tools">
      <strong :title="label">{{ label }}</strong>
      <span :class="{over:count>4096}">{{ count }} / 4096</span>
      <button type="button" class="description-save" :disabled="!editable || !dirty || count>4096" @click="save">
        <LoaderCircle v-if="saving || loading" class="spin"/><Check v-else/>
        {{ saving ? '保存中' : dirty ? '保存' : value ? '已保存' : '保存' }}
      </button>
    </div>
    <details v-if="info?.previousDescription" class="old-description">
      <summary>目录身份待核对，查看旧描述</summary>
      <p>{{ info.previousDescription }}</p>
    </details>
    <textarea ref="editor" class="description-input" :aria-label="label" v-model="value"
      :readonly="!editable" placeholder="写下这个目录的用途、内容或整理方式…"
      @keydown.ctrl.s.prevent.stop="save" @keydown.meta.s.prevent.stop="save" />
    <div v-if="error" role="alert" class="description-error">
      <span>{{ error }}</span>
      <button type="button" @click="reread" :disabled="loading || saving"><RefreshCw/>重新读取</button>
    </div>
  </div>
</template>

<style scoped lang="scss">
.directory-description { display:flex; min-height:139px; flex-direction:column; gap:7px; color:var(--ink); font-size:12px; }
.description-tools,.description-error { display:flex; align-items:center; gap:10px; }
.description-tools strong { flex:1; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
.description-tools span { color:var(--muted); font-variant-numeric:tabular-nums; }
.directory-description button { display:inline-flex; flex:none; align-items:center; gap:4px; background:var(--soft); color:var(--brand); border:0; border-radius:7px; padding:5px 9px; font-size:12px; }
.directory-description button:not(:disabled):hover { background:var(--brand); color:white; }
.directory-description svg { width:14px; height:14px; }
.description-input { box-sizing:border-box; flex:1; min-height:96px; padding:9px 10px; border:1px solid var(--line); border-radius:8px; background:var(--soft); color:var(--ink); font:inherit; font-size:13px; line-height:1.55; resize:none; }
.description-input:focus { border-color:var(--brand); outline:2px solid color-mix(in srgb,var(--brand) 14%,transparent); }
.description-error,.description-tools .over { color:#d55240; }
.old-description { color:var(--muted); }
.old-description p { user-select:text; white-space:pre-wrap; overflow-wrap:anywhere; }
.old-description summary { cursor:pointer; }
</style>
