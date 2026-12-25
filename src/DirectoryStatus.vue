<script setup lang="ts">
import { onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { AlertTriangle, ChevronDown, ChevronRight, LoaderCircle } from 'lucide-vue-next'
import type { Issue, Project } from '../contracts/v1/ipc'
import { call, useMind } from './store'

const props = defineProps<{ project: Project; scope: string; scanning: boolean; disabled: boolean }>()
const emit = defineEmits<{ locate: [nodeId: string] }>()
const store = useMind()
const panel = ref<HTMLElement>()
const trigger = ref<HTMLButtonElement>()
const open = ref(false)
const expanded = ref(false)

function close() {
  open.value = false
  expanded.value = false
}
function dismiss(e: Event) {
  if (open.value && e.target instanceof Node && !panel.value?.contains(e.target)) close()
}
function escape(e: KeyboardEvent) {
  if (!open.value || e.key !== 'Escape' || e.isComposing) return
  e.preventDefault()
  e.stopPropagation()
  close()
  trigger.value?.focus()
}
function locate(id: string) {
  close()
  emit('locate', id)
}
watch([() => props.disabled, () => props.project.sessionId], close)
watch(() => props.project.missingCount, count => { if (!count) expanded.value = false })
onMounted(() => {
  document.addEventListener('pointerdown', dismiss, true)
  document.addEventListener('focusin', dismiss)
  window.addEventListener('keydown', escape, true)
  window.addEventListener('blur', close)
})
onUnmounted(() => {
  document.removeEventListener('pointerdown', dismiss, true)
  document.removeEventListener('focusin', dismiss)
  window.removeEventListener('keydown', escape, true)
  window.removeEventListener('blur', close)
})

// Only load rows while their section is visible. A new revision invalidates
// both the in-flight response and the cursor for the previous snapshot.
function records(filter: 'active' | 'missing') {
  const state = reactive({ items: [] as Issue[], cursor: null as string | null, busy: false, error: '' })
  let generation = 0
  async function read() {
    if (state.busy) return
    const id = generation
    const { sessionId, revision } = props.project
    state.busy = true
    state.error = ''
    try {
      const page = await call('issues_list', { sessionId, filter, cursor: state.cursor, limit: 50 })
      if (id !== generation) return
      if (page.revision !== revision) throw { code: 'CURSOR_STALE' }
      state.items.push(...page.items)
      state.cursor = page.nextCursor
    } catch (e: any) {
      if (id !== generation) return
      if (e?.code === 'CURSOR_STALE') {
        state.items = []
        state.cursor = null
        state.error = '项目已更新'
        await store.guard(store.reload)
      } else state.error = e?.message || '读取失败'
    } finally {
      if (id === generation) state.busy = false
    }
  }
  watch(() => {
    const count = filter === 'active' ? props.project.issueCount : expanded.value && props.project.missingCount
    return open.value && count ? props.project.revision : null
  }, (revision, _, cleanup) => {
    cleanup(() => { generation++ })
    Object.assign(state, { items: [], cursor: null, busy: false, error: '' })
    if (revision !== null) void read()
  })
  return Object.assign(state, { read })
}
const active = records('active')
const missing = records('missing')
</script>

<template>
  <div ref="panel" class="status-menu">
    <button ref="trigger" class="issue-button" :disabled="disabled" :aria-expanded="open" aria-label="目录状态"
      :title="project.issueCount ? '目录状态 · ' + project.issueCount + ' 项需检查' : '目录状态'"
      @click="open ? close() : open = true">
      <AlertTriangle v-if="project.issueCount" class="attention"/><ChevronDown v-else/>
    </button>
    <section v-if="open" class="status-panel" aria-label="目录状态">
      <header><strong>目录状态</strong><span>{{ scanning ? '刷新中…' : '刷新范围' }}<kbd>F5</kbd></span></header>
      <p class="scope">{{ scope }}</p>
      <template v-if="project.issueCount">
        <p class="label">项目中有 {{ project.issueCount }} 项需检查</p>
        <div v-for="issue in active.items" :key="issue.issueId" class="issue-row">
          <div><b>{{ issue.message }}</b><span>{{ issue.paths.join('、') }}</span></div>
          <button v-if="issue.nodeId" @click="locate(issue.nodeId)">查看</button>
        </div>
        <button v-if="active.cursor || active.busy || active.error" class="more" :disabled="active.busy" @click="active.read">
          <LoaderCircle v-if="active.busy" class="spin"/>{{ active.busy ? '读取中' : active.error ? active.error + '，重试' : '加载更多' }}
        </button>
      </template>
      <template v-if="project.missingCount">
        <button class="missing-summary" :aria-expanded="expanded" @click="expanded = !expanded">
          <ChevronRight :class="{expanded}"/>项目中有 {{ project.missingCount }} 项在原位置未找到
        </button>
        <div v-if="expanded" class="missing-list">
          <div v-for="item in missing.items" :key="item.issueId">
            <span v-if="item.part==='container'">伴生目录</span>{{ item.paths.join('、') || '路径未知' }}
          </div>
          <button v-if="missing.cursor || missing.busy || missing.error" class="more" :disabled="missing.busy" @click="missing.read">
            <LoaderCircle v-if="missing.busy" class="spin"/>{{ missing.busy ? '读取中' : missing.error ? missing.error + '，重试' : '加载更多' }}
          </button>
        </div>
      </template>
      <p v-if="!project.issueCount && !project.missingCount && !scanning" class="empty">已收录范围内暂无异常</p>
    </section>
  </div>
</template>

<style scoped lang="scss">
.status-menu { position:relative; }
button { display:flex; align-items:center; gap:6px; padding:0; border:0; background:none; color:var(--brand); }
.issue-button {
  width:23px; height:34px; justify-content:center; border-radius:0 8px 8px 0; color:var(--muted);
  &:hover, &[aria-expanded=true] { background:var(--soft); color:var(--brand); }
  svg { width:14px; }
  .attention { width:16px; color:#c57d28; }
}
.status-panel {
  position:absolute; top:43px; right:0; z-index:2; width:min(362px, calc(100vw - 120px));
  max-height:min(440px, calc(100vh - 82px)); overflow:auto; overscroll-behavior:contain;
  padding:15px 17px; border:1px solid var(--line); border-radius:12px;
  background:var(--panel); box-shadow:0 8px 28px #18193c1a; color:var(--ink); font-size:12px; line-height:1.6;
  header, header span { display:flex; align-items:center; gap:6px; }
  header { justify-content:space-between; font-size:14px; }
  header span { font-size:11px; color:var(--muted); }
  p { margin:0; overflow-wrap:anywhere; }
  .scope { margin:5px 0 12px; color:var(--muted); }
  .label, .empty, .missing-summary { padding-top:10px; border-top:1px solid var(--line); }
  .label { font-weight:600; }
  .empty { color:var(--muted); }
  button:hover { color:var(--brand); text-decoration:underline; }
}
.issue-row { display:flex; align-items:flex-start; gap:9px; padding:9px 0; }
.issue-row div { flex:1; min-width:0; overflow-wrap:anywhere; user-select:text; }
.issue-row span { display:block; color:var(--muted); }
.missing-summary { width:100%; color:var(--muted); text-align:left; }
.missing-summary svg { width:14px; height:14px; }
.expanded { transform:rotate(90deg); }
.missing-list { margin:7px 0 0 20px; user-select:text; overflow-wrap:anywhere; }
.missing-list div { padding:4px 0; }
.missing-list span { color:var(--muted); margin-right:6px; }
.more { padding:7px 0; }
.more svg { width:14px; height:14px; }
</style>
