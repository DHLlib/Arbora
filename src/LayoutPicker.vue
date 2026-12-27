<script setup lang="ts">
import {computed, nextTick, onBeforeUnmount, ref} from 'vue'
import {Check,ChevronDown,Columns3,GalleryVerticalEnd,Network,Rows3,Waypoints} from 'lucide-vue-next'
import type {LayoutMode} from './layout'

const props=defineProps<{mode:LayoutMode}>()
const emit=defineEmits<{choose:[mode:LayoutMode]}>()
const options=[
  {id:'auto',label:'智能布局',icon:Waypoints,detail:'按目录和画布空间选择'},
  {id:'horizontal',label:'横向布局',icon:Network,detail:'从左到右查看层级'},
  {id:'vertical',label:'纵向布局',icon:Columns3,detail:'根节点下并排，第三级起缩进'},
  {id:'compact',label:'紧凑布局',icon:Rows3,detail:'在一屏内浏览更多文件'},
  {id:'mixed',label:'混合布局',icon:GalleryVerticalEnd,detail:'目录分栏，深层分支横向延伸'},
] as const
const current=computed(()=>options.find(o=>o.id===props.mode)!)
const host=ref<HTMLDivElement>(),trigger=ref<HTMLButtonElement>()
const open=ref(false)
function close(){
  open.value=false
  window.removeEventListener('pointerdown',outside,true)
  window.removeEventListener('focusin',outside,true)
  window.removeEventListener('blur',close)
}
function outside(e:Event){
  if(!host.value?.contains(e.target as Node))close()
}
function step(direction=0){
  const items=Array.from(host.value?.querySelectorAll<HTMLButtonElement>('[role=menuitemradio]')??[])
  if(!items.length)return
  const i=direction?items.findIndex(el=>el===document.activeElement):options.indexOf(current.value)
  items[(i+direction+items.length)%items.length].focus({preventScroll:true})
}
function toggle(){
  if(open.value)return close()
  open.value=true
  window.addEventListener('pointerdown',outside,true)
  window.addEventListener('focusin',outside,true)
  window.addEventListener('blur',close)
  void nextTick(()=>step())
}
function finish(mode?:LayoutMode){
  close()
  trigger.value?.focus({preventScroll:true})
  if(mode)emit('choose',mode)
}
function keydown(e:KeyboardEvent){
  if(!open.value)return
  e.stopPropagation()
  if(e.key==='Escape'){e.preventDefault();finish()}
  if(e.key==='Tab')close()
}
onBeforeUnmount(close)
</script>
<template>
<div class="layout-picker float" ref="host" @keydown="keydown">
  <button ref="trigger" type="button" class="layout-toggle" title="切换布局"
    aria-haspopup="menu" :aria-expanded="open" @click="toggle" @keydown.down.prevent="!open && toggle()">
    <component :is="current.icon" :size="16"/>{{current.label}}<ChevronDown :size="14"/>
  </button>
  <div v-if="open" class="layout-options" role="menu" aria-label="切换布局"
    @keydown.down.stop.prevent="step(1)" @keydown.up.stop.prevent="step(-1)">
    <button v-for="opt in options" :key="opt.id" :data-layout="opt.id" role="menuitemradio" tabindex="-1"
      :aria-checked="mode===opt.id" @click="finish(opt.id)">
      <component :is="opt.icon" :size="17"/>
      <span>{{opt.label}}<small>{{opt.id==='auto'&&mode==='auto'?'重新评估当前已加载的分支':opt.detail}}</small></span>
      <Check v-if="mode===opt.id" :size="16"/>
    </button>
  </div>
</div>
</template>
<style scoped>
.layout-picker{right:164px;bottom:16px;height:35px;padding:3px;z-index:9}
.layout-picker button{display:flex;align-items:center;gap:7px;color:var(--ink);background:transparent;border:0;border-radius:6px;font:inherit;cursor:pointer}
.layout-toggle{padding:0 7px;height:27px;font-size:12px!important;color:var(--muted)!important}
.layout-toggle[aria-expanded=true],.layout-picker button:hover,.layout-picker button:focus-visible{background:var(--soft);color:var(--brand)!important}
.layout-options{position:absolute;right:-1px;bottom:42px;width:236px;border-radius:13px;background:var(--panel);border:1px solid var(--line);padding:6px;box-shadow:0 8px 32px #2322461c}
.layout-options button{width:100%;text-align:left;padding:9px 10px;font-size:13px;gap:11px}
.layout-options button[aria-checked=true]{color:var(--brand);font-weight:600}
.layout-options span{flex:1}
.layout-options small{display:block;color:var(--muted);font-size:11px;margin-top:3px;font-weight:400}
</style>
