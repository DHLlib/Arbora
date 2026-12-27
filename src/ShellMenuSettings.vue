<script setup lang="ts">
import { onMounted, ref } from 'vue'
import type { ShellMenuState } from '../contracts/v1/ipc'
import { call, native } from './store'

const menu = ref<ShellMenuState>()
const busy = ref(false)
const error = ref('')

async function update(enabled?: boolean) {
  if (busy.value) return
  busy.value = true
  try {
    menu.value = enabled === undefined
      ? await call('shell_menu_get', {})
      : await call('shell_menu_set', { enabled })
    error.value = ''
  } catch (e) {
    const fault = e as { code?: string; message?: string } | null
    error.value = fault?.code && fault.message ? fault.message : '右键菜单状态未确认，请重新检查。'
    // A lost reply may follow a successful change. Never replay the write.
    menu.value = undefined
    if (enabled !== undefined) {
      menu.value = await call('shell_menu_get', {}).catch(() => undefined)
    }
  } finally {
    busy.value = false
  }
}

onMounted(() => {
  if (native && navigator.platform.startsWith('Win')) void update()
})
</script>

<template>
  <section v-if="menu?.supported || (!menu && error)" class="shell-menu" aria-labelledby="shell-menu-title" :aria-busy="busy">
    <div class="menu-row">
      <strong id="shell-menu-title">资源管理器右键菜单</strong>
      <template v-if="menu">
        <span role="status">{{ menu.needsRepair ? '需要修复' : menu.enabled ? '已开启' : '已关闭' }}</span>
        <button v-if="menu.needsRepair || menu.enabled" type="button" class="secondary" :disabled="busy" @click="update(false)">关闭</button>
        <button v-if="menu.needsRepair || !menu.enabled" type="button" class="secondary" :disabled="busy" @click="update(true)">
          {{ menu.needsRepair ? '修复' : '开启' }}
        </button>
      </template>
      <button v-else type="button" class="secondary" :disabled="busy" @click="update()">重新读取</button>
    </div>
    <p>右键点击文件夹或文件夹内的空白处，选择「用 Arbora 打开」。Windows 11 可能需先点「显示更多选项」。</p>
    <p v-if="menu?.needsRepair">菜单不完整或程序位置已变化。修复后将使用当前的 Arbora。</p>
    <p v-else>安装版首次安装时自动开启，升级时保留你的选择。便携版可手动开启，移动后可在这里修复。</p>
    <p v-if="error" role="alert">{{ error }}</p>
  </section>
</template>

<style scoped>
.shell-menu { margin-top: 20px; padding-top: 16px; border-top: 1px solid var(--line); color: var(--muted); font-size: 12px; }
.menu-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
strong { margin-right: auto; color: var(--ink); font-size: 13px; }
button.secondary { min-height: 30px; padding: 0 12px; font-size: 12px; }
p { margin: 6px 0 0; line-height: 1.6; overflow-wrap: anywhere; }
[role="alert"] { color: var(--ink); font-weight: 600; }
</style>
