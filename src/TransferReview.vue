<script setup lang="ts">
import { computed } from 'vue'
import { Files, LoaderCircle, Scissors, Trash2 } from 'lucide-vue-next'
import type { Review } from './transfers'

const props = defineProps<{ review: Review; running: boolean; preparing: boolean }>()
const emit = defineEmits<{ submit: []; cancel: [] }>()
const verb = computed(() => ({ copy: '复制', move: '移动', trash: '移入回收站' })[props.review.action])
const working = computed(() => props.preparing || props.running)
</script>

<template>
  <div class="modal-backdrop" @mousedown.self="!working && emit('cancel')">
    <section class="modal transfer-review" role="dialog" aria-modal="true" aria-labelledby="transfer-title">
      <div class="transfer-title">
        <component :is="review.action==='trash' ? Trash2 : review.action==='move' ? Scissors : Files"/>
        <h2 id="transfer-title">{{ verb }} {{ review.items.length }} 项</h2>
      </div>
      <p v-if="review.destination" class="transfer-target">
        目标 <b>{{ review.destination.name }}</b>
        <span v-if="review.destination.createCompanion">将创建伴生目录</span>
        <span v-else-if="review.destination.folder">{{ review.destination.folder }}</span>
      </p>
      <ul class="transfer-list">
        <li v-for="item in review.items" :key="item.node?.nodeId ?? item.source?.sourceId">
          <span>{{ item.plan?.from ?? item.source?.displayPath ?? item.path ?? item.name }}</span>
          <small v-if="item.node?.container">含 {{ item.node.container }}</small>
        </li>
      </ul>
      <template v-if="!working">
        <template v-if="review.action==='trash'">
          <p class="notice">同时移入 {{ review.descendants }} 个已收录的下级节点。优先使用系统回收站。</p>
          <div v-if="review.unindexed.length" class="unindexed-list">
            <p>以下 {{ review.unindexed.length }} 个尚未收录的项目也将一起移入</p>
            <code v-for="path in review.unindexed" :key="path">{{ path }}</code>
          </div>
          <label v-if="review.unindexed.length" class="check-line danger-check">
            <input v-model="review.acknowledged" type="checkbox">我已核对以上完整清单
          </label>
          <label class="check-line"><input v-model="review.allowBin" type="checkbox">系统回收站不可用时移入项目回收站</label>
        </template>
        <template v-else>
          <label class="transfer-policy">遇到同名项
            <select v-model="review.keepBoth">
              <option :value="true">保留两者，自动编号</option>
              <option :value="false">跳过同名项</option>
            </select>
          </label>
          <p v-if="review.skipped" class="queue-note">{{ review.skipped }} 项已在目标位置，已跳过。</p>
        </template>
      </template>
      <p v-else class="transfer-status" role="status">
        <LoaderCircle class="spin" :size="16"/>
        {{ preparing ? '正在核对' : '已完成 ' + review.completed + ' 项' }} · {{ review.current }}
      </p>
      <div class="transfer-actions">
        <button class="secondary" :disabled="review.stopped" @click="emit('cancel')">{{ working ? '停止后续操作' : '取消' }}</button>
        <button v-if="!working" class="primary transfer-submit" :class="{ danger: review.action==='trash' }"
          :disabled="!!review.unindexed.length && !review.acknowledged" @click="emit('submit')">确认{{ verb }}</button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.transfer-title,.transfer-actions,.transfer-status,.transfer-policy { display:flex; align-items:center; gap:12px }
.transfer-title svg { color:var(--brand) }
.transfer-title h2 { margin:0 }
.transfer-target,.transfer-policy,.transfer-status { font-size:13px; color:var(--muted); overflow-wrap:anywhere }
.transfer-target b { margin:0 8px; color:var(--ink) }
.transfer-list { list-style:none; border:1px solid var(--line); border-radius:12px; padding:0 14px; max-height:28vh; overflow:auto; margin:16px 0 }
.transfer-list li { display:flex; justify-content:space-between; align-items:center; gap:12px; font-size:13px; padding:10px 0; overflow-wrap:anywhere }
.transfer-list li+li { border-top:1px solid var(--line) }
.transfer-list small { color:var(--muted) }
.transfer-policy { justify-content:space-between }
.transfer-policy select { padding:7px 8px; border:1px solid var(--line); background:var(--panel); color:var(--ink); border-radius:8px }
.transfer-actions { justify-content:flex-end; margin-top:22px }
</style>
