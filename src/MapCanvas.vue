<script setup lang="ts">
import {onMounted,onUnmounted,ref,watch,nextTick} from 'vue'
import {Minus,Plus,Scan,ChevronRight} from 'lucide-vue-next'
import {useMind} from './store'
import {layout,type Box} from './layout'
import type {NodeView} from '../contracts/v1/ipc'
const store=useMind()
const emit=defineEmits<{open:[NodeView],add:[NodeView],move:[NodeView,NodeView]}>()
const canvas=ref<HTMLCanvasElement>(),scale=ref(1),hover=ref(''),dragging=ref(false)
let tx=0,ty=0,width=0,height=0,boxes:Box[]=[],start:{x:number;y:number;bx:number;by:number;box?:Box}|null=null
const colors=['#6866e4','#189f91','#e39141','#408ed9','#db7799']
const symbols:Record<string,string>={text:'T',docx:'W',xlsx:'X',pptx:'P',url:'↗',file:'≡',image:'◩',directory:''}
const ink:Record<string,string>={docx:'#3f80dd',xlsx:'#209f72',pptx:'#de7649',directory:'#ecad40',image:'#ca6e9b',url:'#278ea9'}
let frame=0
const paint=()=>{cancelAnimationFrame(frame);frame=requestAnimationFrame(draw)}
function refresh(){
 const ctx=canvas.value?.getContext('2d')
 if(!store.project||!ctx)return
 ctx.font='600 14px "Microsoft YaHei UI", sans-serif'
 boxes=layout(store.project.root,store.children,s=>ctx.measureText(s).width)
 paint()
}
function draw(){
 const el=canvas.value;if(!el)return
 const c=el.getContext('2d')!,css=getComputedStyle(el),v=(x:string)=>css.getPropertyValue('--'+x).trim()
 const ratio=devicePixelRatio
 c.setTransform(ratio,0,0,ratio,0,0);c.clearRect(0,0,width,height)
 c.translate(tx,ty);c.scale(scale.value,scale.value)
 const x0=-tx/scale.value,y0=-ty/scale.value,x1=x0+width/scale.value,y1=y0+height/scale.value
 const index=new Map<string,Box>()
 for(const b of boxes){
 index.set(b.node.nodeId,b)
 const a=index.get(b.node.parentId??'')
 if(!a||a.x+a.w>x1||b.x<x0||Math.min(a.y,b.y)>y1||Math.max(a.y,b.y)<y0)continue
 const x=a.x+a.w
 c.beginPath();c.moveTo(x,a.y);c.bezierCurveTo(x+43,a.y,b.x-45,b.y,b.x,b.y)
 c.lineWidth=2;c.strokeStyle=colors[b.color]+'99';c.stroke()
 }
 function rounded(x:number,y:number,w:number,h:number,r:number,bg:string,stroke?:string){
 c.beginPath();c.roundRect(x,y,w,h,r);c.fillStyle=bg;c.fill()
 if(stroke){c.strokeStyle=stroke;c.stroke()}
 }
 for(const b of boxes){
 const {x,y,w,h,node:n}=b
 if(x>x1||x+w+35<x0||y+36<y0||y-36>y1)continue
 const root=!n.parentId,selected=n.nodeId===store.selected?.nodeId,hot=hover.value===n.nodeId
 const col=root?v('brand'):colors[b.color],active=selected||hot
 c.lineWidth=active?1.8:1
 if(active)rounded(x-4,y-h/2-4,w+8,h+8,16,col+'20')
 c.shadowColor='#16244710';c.shadowBlur=7;c.shadowOffsetY=3
 rounded(x,y-h/2,w,h,12,root?v('brand'):v('panel'),active?col:v('line'))
 c.shadowColor='transparent';c.shadowBlur=0;c.shadowOffsetY=0
 const accent=root?'#ffffff':(ink[n.kind]??col)
 if(n.kind==='directory'){
 rounded(x+15,y-9,10,6,2,accent);rounded(x+15,y-6,21,15,3,accent)
 c.fillStyle=root?'#dcdcff':'#ffcf6a';c.fillRect(x+16,y-4,19,2)
 }else{
 rounded(x+16,y-11,19,22,4,accent);c.font='bold 14px Arial';c.fillStyle='white';c.fillText(symbols[n.kind],x+20,y+5)
 }
 c.font='600 14px "Microsoft YaHei UI", sans-serif'
 c.fillStyle=n.state!=='ok'?'#e16954':root?'#fff':v('ink')
 let s=n.title
 if(c.measureText(s).width>w-57){s=s.slice(0,30);while(s.length&&c.measureText(s+'…').width>w-57)s=s.slice(0,-1);s+='…'}
 c.fillText(s,x+46,y+5)
 if(n.childCount!==0||active){
 c.lineWidth=1.3;rounded(x+w-10,y-10,20,20,10,v('panel'),col)
 c.fillStyle=col;c.font='bold 13px Arial';c.textAlign='center'
 c.fillText(n.childCount===0?'+':n.collapsed||n.childCount===null?'›':'−',x+w,y+4);c.textAlign='left'
 }
 }
}
function zoom(delta:number,x=width/2,y=height/2){
 const a=scale.value,b=Math.min(2.4,Math.max(.25,a*delta))
 tx=x-(x-tx)*b/a;ty=y-(y-ty)*b/a;scale.value=b;paint()
}
function fit(){
 const right=Math.max(...boxes.map(b=>b.x+b.w+12),1)
 const maxH=boxes.reduce((m,b)=>Math.max(m,Math.abs(b.y)*2+60),1)
 scale.value=Math.min(1,Math.max(.25,Math.min((width-128)/right,(height-150)/maxH)))
 tx=Math.max(56,(width-right*scale.value)/2);ty=height/2;paint()
}
function focus(id:string){
 const b=boxes.find(v=>v.node.nodeId===id)
 if(b){tx=width/2-(b.x+b.w/2)*scale.value;ty=height/2-b.y*scale.value;paint()}
}
function hit(x:number,y:number){
 const a=(x-tx)/scale.value,b=(y-ty)/scale.value
 return boxes.find(i=>a>=i.x&&a<=i.x+i.w+12&&Math.abs(i.y-b)<i.h/2)
}
function down(e:PointerEvent){
 const box=hit(e.offsetX,e.offsetY)
 if(box){
 store.selectedId=box.node.nodeId
 if((e.offsetX-tx)/scale.value>box.x+box.w-12){
 if(box.node.childCount===0)emit('add',box.node);else void store.guard(()=>store.toggle(box.node))
 return
 }}
 start={x:e.offsetX,y:e.offsetY,bx:tx,by:ty,box}
 canvas.value?.setPointerCapture(e.pointerId)
}
function move(e:PointerEvent){
 const b=hit(e.offsetX,e.offsetY)
 hover.value=b?.node.nodeId??''
 if(!start)return
 const dx=e.offsetX-start.x,dy=e.offsetY-start.y
 if(Math.hypot(dx,dy)<6)return
 dragging.value=true
 if(!start.box){tx=start.bx+dx;ty=start.by+dy;paint()}
}
function up(e:PointerEvent){
 const b=hit(e.offsetX,e.offsetY)
 if(dragging.value&&start?.box?.node.parentId&&b&&b!==start.box)emit('move',start.box.node,b.node)
 dragging.value=false;start=null
}
function dropAt(x:number,y:number){
 const rect=canvas.value?.getBoundingClientRect()
 return rect?hit(x/devicePixelRatio-rect.left,y/devicePixelRatio-rect.top)?.node:undefined
}
function resize(){
 if(!canvas.value)return
 width=canvas.value.clientWidth;height=canvas.value.clientHeight
 canvas.value.width=width*devicePixelRatio;canvas.value.height=height*devicePixelRatio;paint()
}
const observer=new ResizeObserver(resize)
watch(()=>[store.children,store.project?.root],refresh,{deep:true})
watch(()=>[hover.value,store.selectedId,store.appearance],()=>nextTick(paint),{deep:true})
onMounted(()=>{observer.observe(canvas.value!);resize();refresh();fit()})
onUnmounted(()=>{observer.disconnect();cancelAnimationFrame(frame)})
defineExpose({fit,focus,dropAt})
</script>
<template>
<canvas ref="canvas" :style="{cursor:dragging?'grabbing':hover?'pointer':'grab'}" @wheel.prevent="zoom(Math.exp(-$event.deltaY*.0014),$event.offsetX,$event.offsetY)" @pointerdown="down" @pointermove="move" @pointerup="up" @pointercancel="start=null;dragging=false" @dblclick="store.selected && hit($event.offsetX,$event.offsetY) && emit('open',store.selected)"/>
<div class="zoom float"><button title="缩小" @click="zoom(1/1.2)"><Minus/></button><span>{{Math.round(scale*100)}}%</span><button title="放大" @click="zoom(1.2)"><Plus/></button><i/><button title="适合画布" @click="fit"><Scan/></button></div>
<button v-if="store.selected && store.more[store.selected.nodeId]" class="next float" @click="store.guard(()=>store.page(store.selectedId,true))">加载更多子节点 <ChevronRight/></button>
</template>
