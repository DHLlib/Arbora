<script setup lang="ts">
import {computed, ref} from 'vue'
import {ExternalLink, Folder, Minus} from 'lucide-vue-next'
import type {NodeView} from '../contracts/v1/ipc'
import {call, useMind} from './store'
import DirectoryDescription from './DirectoryDescription.vue'

const props = defineProps<{node: NodeView}>()
const emit = defineEmits<{close: [], drag: [PointerEvent]}>()
const store = useMind()
const description = ref<InstanceType<typeof DirectoryDescription>>()
const dirty = computed(() => !!description.value?.dirty)
const saving = computed(() => !!description.value?.saving)
const modes = {full: '完整索引', lazy: '按需索引', entryOnly: '仅登记目录'}
const scans = {unscanned: '待扫描', scanning: '扫描中', complete: '已扫描', excluded: '已排除', incomplete: '扫描未完成'}
const states = {missing: '目录缺失', inaccessible: '无法访问', conflict: '状态冲突'}
const summary = computed(() => {
  const {state, scan, childCount} = props.node
  if (state !== 'ok') return states[state]
  if (scan === 'excluded') return '子项未纳入索引'
  if (childCount === null || (scan !== 'complete' && childCount === 0)) return '子项数待确认'
  return scan === 'complete' ? `${childCount} 个子项` : `已收录 ${childCount} 个子项`
})

async function save(): Promise<boolean> {
  const editor = description.value
  if (!editor || saving.value) return false
  if (!dirty.value) return true
  try {
    if (await editor.save() && !dirty.value && !saving.value) return true
  } catch (error) { store.report(error) }
  editor.focus()
  return false
}
function systemOpen() {
  void store.guard(() => call('node_open', {...store.target(props.node.nodeId), action: 'open'}))
}
defineExpose({save, dirty, saving})
</script>

<template>
  <section class="directory-card" :data-root="node.parentId === null" aria-label="目录卡片" @contextmenu.stop>
    <header>
      <div class="directory-heading" :class="{movable: node.parentId}" @pointerdown="node.parentId && emit('drag', $event)">
        <Folder aria-hidden="true"/>
        <span class="directory-name" :title="node.name">{{ node.name }}</span>
      </div>
      <button type="button" class="directory-open" title="打开文件夹" aria-label="打开文件夹"
        :disabled="saving || node.state !== 'ok'" @click="systemOpen"><ExternalLink/></button>
      <button type="button" class="directory-close" title="收起 (Esc)" aria-label="收起目录卡片"
        :disabled="saving" @click="emit('close')"><Minus/></button>
    </header>
    <div class="directory-info">
      <span class="directory-index" :data-scan="node.scan">{{ modes[node.indexMode] }} · {{ scans[node.scan] }}</span>
      <span class="directory-summary" :class="{warning: node.state === 'conflict' || node.state === 'inaccessible'}">{{ summary }}</span>
    </div>
    <div class="directory-editor">
      <DirectoryDescription ref="description" :node="node"/>
    </div>
  </section>
</template>

<style scoped lang="scss">
.directory-card {
  position:absolute; z-index:6; display:flex; flex-direction:column;
  width:min(368px, calc(100% - 32px)); height:248px; overflow:hidden;
  color:var(--ink); background:var(--panel); border:1.5px solid var(--branch,var(--brand)); border-radius:12px;
  box-shadow:0 2px 7px #16244710,0 0 0 4px color-mix(in srgb,var(--branch,var(--brand)) 13%,transparent);
  header,.directory-heading,.directory-info { display:flex; align-items:center; gap:8px; }
  header { flex:none; height:min(48px,100%); padding:0 10px 0 15px; gap:5px; }
  .directory-heading { flex:1; min-width:0; }
  .movable { cursor:grab; touch-action:none; user-select:none; }
  .directory-heading svg { width:21px; height:21px; color:#e4a231; fill:#ffca62; }
  .directory-name { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; font-weight:600; font-size:15px; }
  button { display:grid; place-items:center; border:0; border-radius:7px; background:none; color:var(--muted); padding:6px; }
  button:hover:enabled { background:var(--soft); color:var(--brand); }
  button svg { width:15px; height:15px; }
  button,.directory-info,.directory-editor { opacity:var(--detail,1); }
  .directory-info {
    flex:none; justify-content:space-between; padding:0 16px 11px; border-bottom:1px solid var(--line);
    color:var(--muted); font-size:12px; white-space:nowrap;
  }
  .directory-index { overflow:hidden; text-overflow:ellipsis; }
  .warning { color:#ce6745; }
  .directory-editor { flex:1; min-height:0; padding:10px 16px; overflow:auto; overscroll-behavior:contain; }
  .directory-description { min-height:100%; }
  .directory-editor :deep(.description-input) { min-height:64px; }
}
</style>
