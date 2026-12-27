<script setup lang="ts">
import {onMounted,onUnmounted,ref,watch,nextTick,reactive,computed,shallowRef} from 'vue'
import {Minus,Plus,Scan,ChevronRight,File,Folder,X,LocateFixed,ChevronDown,LoaderCircle} from 'lucide-vue-next'
import {useMind} from './store'
import TextCard from './TextCard.vue'
import FileCard from './FileCard.vue'
import DirectoryCard from './DirectoryCard.vue'
import LayoutPicker from './LayoutPicker.vue'
import {frameX,layout,placeholderId,verticalLabelPadding,type Box,type LayoutMode,type LayoutSession} from './layout'
import {extendSelection,inMarquee} from './selection'
import {kinds} from './nodeKinds'
import type {NodeView,Source,Draft,IndexMode} from '../contracts/v1/ipc'
import {placeCards,cardWidth,cardHeight,defaultDraftTitle,httpUrl,isTextDraft,restoreTextDrafts,textDraftStem,type TextDraft,type TextFormat,type Point,type Card,type StagedDraft} from './staging'
const store=useMind()
defineProps<{connecting:string}>()
const emit=defineEmits<{move:[NodeView,NodeView],connect:[NodeView,Source,IndexMode],menu:[NodeView|undefined,number,number]}>()
const canvas=ref<HTMLCanvasElement>(),scale=ref(1),hover=ref(''),dragging=ref(false)
const view=reactive({x:0,y:0})
const cards=ref<Card[]>([])
const textCard=ref<InstanceType<typeof TextCard>>()
const directoryCard=ref<InstanceType<typeof DirectoryCard>>()
const note=ref<{node?:NodeView; draft?:TextDraft; parent?:NodeView; anchor:Point}>()
const noteBox=shallowRef<Box>()
const previewNode=computed(()=>{
 const node=note.value?.node
 if(!node||node.kind==='text')return
 const live=noteBox.value?.node
 return live?.kind===node.kind?live:node
})
const viewport=reactive({width:0,height:0})
const draftKey='filemind.text-drafts.v1.'+store.project!.projectId
const localStatus=ref<'saving'|'saved'|'error'>('saved')
let persistTimer=0,storageBlocked=false
try { cards.value=restoreTextDrafts(localStorage.getItem(draftKey)) }
catch { storageBlocked=true; localStatus.value='error'; store.say('本地草稿无法读取，已保留原始数据') }
function flushDrafts(){
 window.clearTimeout(persistTimer)
 if(storageBlocked)return false
 try {
   const saved=cards.value.filter(isTextDraft)
   if(saved.length)localStorage.setItem(draftKey,JSON.stringify(saved))
   else localStorage.removeItem(draftKey)
   localStatus.value='saved'
   return true
 } catch {
   localStatus.value='error'
   store.say('本机暂存空间不足，请先连线创建文件或复制正文')
   return false
 }
}
function editDraft(name:string,text:string,format:TextFormat){
 const draft=note.value?.draft
 if(!draft)return
 draft.title=name;draft.text=text;draft.format=format
 if(storageBlocked)return
 localStatus.value='saving'
 window.clearTimeout(persistTimer)
 persistTimer=window.setTimeout(flushDrafts,250)
}
// The window and project close handlers use a synchronous veto. Never let a
// pending Promise count as permission to close.
function prepareClose():boolean{
 cancelClick()
 if(busy.value)return false
 if(directoryCard.value?.dirty){
   void directoryCard.value.save().then(saved=>{
     if(saved)store.say('目录描述已保存，请再次关闭')
   })
   return false
 }
 if(textCard.value?.dirty&&!window.confirm('文本修改尚未保存，确定放弃修改吗？'))return false
 return flushDrafts()||!cards.value.some(isTextDraft)||window.confirm('本地暂存失败，确定放弃未保存的草稿吗？')
}
async function prepareCloseAsync():Promise<boolean>{
 cancelClick()
 if(busy.value)return false
 if(directoryCard.value&&!await directoryCard.value.save())return false
 return prepareClose()
}
const linkedDraft=ref<StagedDraft>()
const urlOnly=ref(false)
const creatingCards=reactive(new Set<string>())
const line=ref<{path:string;target?:string}>()
const now=ref(Date.now())
let expiryTimer=0,cycle=0
let width=0,height=0,boxes:Box[]=[]
let boxById=new Map<string,Box>()
let topRow:Box[]=[]
const mode=ref<LayoutMode>('auto')
const decisions:LayoutSession['decisions']=new Map()
let deferredRefresh=false,fitting=false
let start:(Point & {pointer:number; origin:Point; box?:Box; handle?:boolean; card?:Card; heading?:boolean; rightPress?:PointerEvent
 pan:boolean; rightTarget?:Box; additive:boolean; range:boolean; marquee:boolean})|undefined
const space=ref(false),band=shallowRef<{x:number;y:number;w:number;h:number;ids:Set<string>}>()
const cut=computed(()=>new Set(store.cutIds))
function spaceUp(e?:KeyboardEvent){if(!e||e.code==='Space')space.value=false}
function resetGesture(){spaceUp();cancelClick();cancel()}
const screen=(p:Point)=>({x:view.x+p.x*scale.value,y:view.y+p.y*scale.value})
const world=(p:Point)=>({x:(p.x-view.x)/scale.value,y:(p.y-view.y)/scale.value})
const draftParent=ref(''), draftKind=ref<Draft['kind']>('directory')
const draftBox=shallowRef<Box>()
const draftPoint=computed(()=>draftBox.value && screen(draftBox.value))
const kindFor=(id:Draft['kind'])=>kinds.find(k=>k.id===id)!
const draftType=computed(()=>kindFor(draftKind.value))
const editing=computed(()=>!!draftParent.value)
const blocking=computed(()=>editing.value || !!note.value?.node || creatingCards.size>0)
const busy=computed(()=>saving.value || !!textCard.value?.saving || !!directoryCard.value?.saving || creatingCards.size>0)
const nameInput=ref<HTMLInputElement>(),urlInput=ref<HTMLInputElement>()
const title=ref(''),address=ref(''),problem=ref(''),saving=ref(false)
const editorWidth=318
const noteWidth=()=>Math.min(368,Math.max(1,width-32))
const noteHeight=248
const cardPort=computed(()=>{
 const b=noteBox.value
 if(!b)return
 const p=screen({x:b.x+b.w,y:b.y})
 const create=b.node.childCount===0
 return {style:{left:p.x+'px',top:p.y+'px',color:colors[b.color]??'var(--brand)'},
   label:create?'新建子节点':b.node.collapsed?'展开下级':'收起下级',
   glyph:create?'+':b.node.collapsed?'›':'−'}
})
const notePosition=computed(()=>{
 const n=note.value
 if(!n)return
 const b=n.node?noteBox.value:n.parent?draftBox.value:undefined
 const p=screen(b??n.draft??n.anchor)
 if(n.node&&b){
   // Use the same box as the branches and hit test, including intermediate frames.
   const w=b.w*scale.value,h=b.h*scale.value
   return {left:p.x+'px',top:(p.y-h/2)+'px',width:w+'px',height:h+'px',
     '--branch':colors[b.color]??'var(--brand)','--detail':Math.min(1,Math.max(0,(h-70)/120))}
 }
 const left=Math.max(16,Math.min(viewport.width-384,p.x-(b?0:184)))
 const top=Math.max(62,Math.min(viewport.height-310,p.y-124))
 return {left:left+'px',top:top+'px','--origin':Math.min(368,Math.max(0,p.x-left+(n.node?50:0)))+'px '+Math.min(248,Math.max(0,p.y-top))+'px'}
})
function newText(point:Point,name='未命名文本',text='',format:TextFormat='txt'){
 const card=reactive<TextDraft>({...point,id:crypto.randomUUID(),type:'draft',kind:'text',title:name,text,format})
 cards.value.push(card)
 flushDrafts()
 return card
}
function showDraft(draft:TextDraft,parent?:NodeView){
 note.value={draft,parent,anchor:{x:draft.x,y:draft.y}}
 if(parent){
   draftKind.value='text'
   draftParent.value=parent.nodeId
   void nextTick(()=>{if(draftPoint.value)reveal(draftPoint.value,368)})
 }
}
function closeNote(force=false){
 if(!force&&textCard.value?.saving)return
 const current=note.value
 if(!current)return
 if(current.draft)flushDrafts()
 note.value=undefined
 noteBox.value=undefined
 draftParent.value=''
 linkedDraft.value=undefined
 urlOnly.value=false
}
function recoverNote(name:string,text:string,format:TextFormat){
 const n=note.value
 if(!n?.node)return
 const [point]=freePositions(screen(n.anchor),1)
 const card=newText(point,name,text,format)
 if(localStatus.value==='error'){cards.value=cards.value.filter(c=>c.id!==card.id);return}
 closeNote()
 store.say('修改已保留为暂存文本，原文件未被覆盖')
}
async function noteCreated(id?:string){
 const draft=note.value?.draft
 if(draft)removeCard(draft.id)
 closeNote(true)
 await nextTick()
 const b=id&&boxById.get(id)
 if(b)reveal(screen(b),b.w*scale.value)
}
function openNote(box:Box){
 noteBox.value=box
 note.value={node:box.node,anchor:{x:box.x,y:box.y}}
}
async function saveAndCloseCard(){
 if(textCard.value)return textCard.value.save(true)
 const current=note.value
 if(current?.node?.kind==='directory'){
   if(!await directoryCard.value?.save()||note.value!==current)return false
 }
 closeNote()
 return true
}
async function prepareNavigate():Promise<boolean>{
 cancelClick()
 if(busy.value||editing.value)return false
 return !note.value||saveAndCloseCard()
}

function reveal(point:Point,w:number){
 const dx=Math.min(width-w-24,Math.max(24,point.x))-point.x
 const dy=Math.min(height-115,Math.max(115,point.y))-point.y
 if(dx||dy){view.x+=dx;view.y+=dy;paint()}
}
function findNode(id:string){
 if(!store.project||!id||id===placeholderId)return
 if(store.project.root.nodeId===id)return store.project.root
 for(const list of Object.values(store.children)){
  const found=list.find(n=>n.nodeId===id)
  if(found)return found
 }
}
function parentProblem(node?:NodeView){
 if(!store.project||!node||node.nodeId===placeholderId)return '父节点无效，请重新选择父节点'
 const current=findNode(node.nodeId)
 if(!current)return '父节点已不存在，请重新选择父节点'
 if(current.state!=='ok'||current.indexMode==='entryOnly')return '请先核对该节点，或在节点详情中更改索引方式'
 return ''
}
const errorMessage=(error:any)=>error?.code==='NAME_CONFLICT'?'名称已存在，请换一个名称':error?.message??'无法创建，请检查名称'
type CreateResult={created?:NodeView;error?:any;failed?:boolean;stale?:boolean}
async function commitCreate(parentId:string,draft:Draft):Promise<CreateResult>{
 const session=store.session.sessionId
 try{
  const plan=await store.plan({op:'create',parentId,draft,conflict:'fail'})
  if(session!==store.session.sessionId)return {stale:true}
  const created=await store.commit(plan)
  if(session!==store.session.sessionId)return {stale:true}
  return {created}
 }catch(error){
  return session===store.session.sessionId?{failed:true,error}:{stale:true}
 }
}
function openLinkedEditor(node:NodeView,card:StagedDraft,options:{title:string;url?:string;problem?:string;onlyUrl?:boolean;focusUrl?:boolean}){
 const name=options.title,url=options.url??'',message=options.problem??'',only=options.onlyUrl??false,focusUrl=options.focusUrl??only
 linkedDraft.value=card
 draftKind.value=card.kind
 title.value=name
 address.value=url
 problem.value=message
 urlOnly.value=only
 draftParent.value=node.nodeId
 void nextTick(()=>{
  if(!draftPoint.value)return
  reveal(draftPoint.value,editorWidth)
  const field=focusUrl?urlInput.value:nameInput.value
  field?.focus({preventScroll:true})
  if(!focusUrl&&message)nameInput.value?.select()
 })
}
async function createStagedNonText(node:NodeView,card:StagedDraft,kind:Exclude<Draft['kind'],'text'|'url'>){
 creatingCards.add(card.id)
 try{
  const draft:Draft={kind,title:defaultDraftTitle(kind)}
  const result=await commitCreate(node.nodeId,draft)
  if(result.stale)return
  if(result.failed){
   openLinkedEditor(node,card,{title:draft.title,problem:errorMessage(result.error)})
   return
  }
  removeCard(card.id)
  await nextTick()
  const b=result.created&&boxById.get(result.created.nodeId)
  if(b)reveal(screen(b),b.w*scale.value)
 }finally{creatingCards.delete(card.id)}
}
async function beginStagedCreate(node:NodeView,card:StagedDraft){
 if(card.type!=='draft'||!cards.value.some(c=>c.id===card.id)||creatingCards.has(card.id))return
 if(blocking.value||busy.value||note.value?.parent){nameInput.value?.focus();return}
 const issue=parentProblem(node)
 if(issue){store.say(issue);return}
 if(note.value&&note.value.draft?.id!==card.id)closeNote()
 const parent=findNode(node.nodeId)!
 store.selectedId=parent.nodeId
 if(card.kind==='url'){
  openLinkedEditor(parent,card,{title:defaultDraftTitle('url'),onlyUrl:true})
  return
 }
 if(isTextDraft(card)){
  creatingCards.add(card.id)
  const session=store.session.sessionId
  try{
   // A compact draft already has everything needed to create the file. Only
   // mount the editor when the user is already editing it or the commit needs
   // an inline correction, such as a duplicate name.
   if(note.value?.draft?.id!==card.id){
    const format=card.format??'txt',name=textDraftStem(card.title,format)
    if(name){
     const result=await commitCreate(parent.nodeId,{kind:'text',title:name,text:card.text,format})
     if(result.stale)return
     if(!result.failed){
      removeCard(card.id)
      await nextTick()
      const b=result.created&&boxById.get(result.created.nodeId)
      if(b)reveal(screen(b),b.w*scale.value)
      return
     }
    }
   }
   showDraft(card,parent)
   flushDrafts()
   await nextTick()
   if(session!==store.session.sessionId)return
   if(note.value?.draft?.id!==card.id||!textCard.value||parentProblem(parent)){
    if(note.value?.draft?.id===card.id)closeNote()
    store.say('父节点已不可用，草稿已保留在暂存区')
    return
   }
   await textCard.value.save()
  }finally{creatingCards.delete(card.id)}
  return
 }
 await createStagedNonText(parent,card,card.kind)
}
async function beginCreate(node:NodeView,kind:Draft['kind']='directory',card?:StagedDraft){
 cancelClick()
 if(card){await beginStagedCreate(node,card);return}
 if(blocking.value||busy.value){nameInput.value?.focus();return}
 const issue=parentProblem(node)
 if(issue){store.say(issue);return}
 const parent=findNode(node.nodeId)!
 store.selectedId=parent.nodeId
 if(kind==='text'){
  const box=boxById.get(parent.nodeId)
  const [point]=freePositions(box?screen({x:box.x+box.w+215,y:box.y}):{x:width*.65,y:height/2},1)
  showDraft(newText(point),parent)
  return
 }
 if(note.value)closeNote()
 linkedDraft.value=undefined
 urlOnly.value=false
 title.value=address.value=problem.value=''
 draftKind.value=kind
 draftParent.value=parent.nodeId
 await nextTick()
 if(draftPoint.value)reveal(draftPoint.value,editorWidth)
 nameInput.value?.focus({preventScroll:true})
}
function discard(){
 if(busy.value)return
 if(note.value){
   if(textCard.value)textCard.value.minimize()
   else void saveAndCloseCard()
   return
 }
 draftParent.value=''
 linkedDraft.value=undefined
 urlOnly.value=false
 problem.value=''
}
function showProblem(message:string,field=nameInput){
 problem.value=message
 void nextTick(()=>field.value?.focus({preventScroll:true}))
}
async function finish(){
 if(!editing.value||saving.value||textCard.value?.saving)return
 const card=linkedDraft.value,kind=draftKind.value,ext=draftType.value.ext
 if(card&&!cards.value.some(c=>c.id===card.id)){discard();return}
 let name=title.value.trim()
 if(!name){
  if(kind==='url'&&urlOnly.value)name=defaultDraftTitle('url')
  else if(card)return showProblem('请输入名称')
  else {discard();return}
 }
 if(ext&&name.toLowerCase().endsWith(ext))name=name.slice(0,-ext.length).trim()
 if(!name)return showProblem('请输入文件名')
 let draft:Draft
 if(kind==='url'){
  const url=httpUrl(address.value)
  if(!url)return showProblem('请输入完整的 http 或 https 网址',urlInput)
  draft={kind,title:name,url}
 }else draft={kind,title:name}
 const parentId=draftParent.value,issue=parentProblem(findNode(parentId))
 if(issue){discard();store.say(issue);return}
 saving.value=true
 try{
  const result=await commitCreate(parentId,draft)
  if(result.stale)return
  if(result.failed){
   if(card&&kind==='url'&&urlOnly.value&&result.error?.code==='NAME_CONFLICT'){
    urlOnly.value=false
    title.value=name
    showProblem(errorMessage(result.error),nameInput)
   }else showProblem(errorMessage(result.error),urlOnly.value?urlInput:nameInput)
   return
  }
  if(card)removeCard(card.id)
  linkedDraft.value=undefined
  draftParent.value=''
  urlOnly.value=false
  problem.value=''
  await nextTick()
  const b=result.created&&boxById.get(result.created.nodeId)
  if(b)reveal(screen(b),b.w*scale.value)
 }finally{saving.value=false}
}
function enter(e:KeyboardEvent){
 if(e.isComposing||e.keyCode===229)return
 e.preventDefault()
 if(!linkedDraft.value&&e.target===nameInput.value&&draftKind.value==='url'&&!address.value.trim()){
  urlInput.value?.focus()
 }else void finish()
}
function switchKind(){
 problem.value=''
 if(draftKind.value==='text'&&store.selected){
   const [point]=freePositions(draftPoint.value??{x:width*.65,y:height/2},1)
   showDraft(newText(point,title.value||'未命名文本'),store.selected)
   return
 }
 void nextTick(()=>nameInput.value?.focus())
}
const positioned=computed(()=>cards.value.map(card=>({card,...screen(card)})))
const expired=(s:Source)=>Date.parse(s.expiresAt)<=now.value
function updateExpiry(){
 clearTimeout(expiryTimer)
 now.value=Date.now()
 const next=cards.value.reduce((min,c)=>c.type==='draft'||expired(c.source)?min:Math.min(min,Date.parse(c.source.expiresAt)),Infinity)
 if(Number.isFinite(next))expiryTimer=window.setTimeout(updateExpiry,next-now.value+1)
}
function removeCard(id:string){
 const saved=cards.value.some(c=>c.id===id&&isTextDraft(c))
 cards.value=cards.value.filter(c=>c.id!==id)
 if(saved)flushDrafts()
 updateExpiry()
 return cards.value.length
}
function dismissCard(card:Card){
 if(busy.value||creatingCards.has(card.id))return
 if(isTextDraft(card)&&(card.text||card.title!=='未命名文本')&&!window.confirm('删除这份暂存文本吗？'))return
 removeCard(card.id)
}
function freePositions(anchor:Point,count:number){
 return placeCards(anchor,width,height,count,positioned.value,boxes.map(b=>({
   ...screen(b),w:b.w*scale.value,h:b.h*scale.value,
 }))).map(world)
}
function stageDraft(kind:Draft['kind'],client:Point){
 if(blocking.value||busy.value)return
 const rect=canvas.value!.getBoundingClientRect()
 const [point]=freePositions({x:client.x-rect.left,y:client.y-rect.top},1)
 cycle=cards.value.length
 if(kind==='text'){showDraft(newText(point));return}
 cards.value.push({...point,id:crypto.randomUUID(),type:'draft',kind})
}
function stage(sources:Source[],position?:Point){
 const rect=canvas.value!.getBoundingClientRect()
 const anchor=position?{x:position.x/devicePixelRatio-rect.left,y:position.y/devicePixelRatio-rect.top}:{x:width*.7,y:height/2}
 // Re-dropping a source refreshes its access token without duplicating it.
 const unique=new Map(sources.map(s=>[s.displayPath,s]))
 cards.value=cards.value.filter(c=>c.type==='draft'||!unique.has(c.source.displayPath))
 const points=freePositions(anchor,unique.size)
 cycle=cards.value.length
 cards.value.push(...Array.from(unique.values(),(source,i):Card=>({id:source.sourceId,type:'source',source,mode:'full',...points[i]})))
 updateExpiry()
}
function locateCard(){
 const card=cards.value[cycle++%cards.value.length]
 if(card){view.x=width*.65-card.x*scale.value;view.y=height/2-card.y*scale.value;paint()}
}
const colors=['#6866e4','#189f91','#e39141','#408ed9','#db7799']
const symbols:Record<string,string>={text:'T',docx:'W',xlsx:'X',pptx:'P',url:'↗',file:'≡',image:'◩',md:'M↓',json:'{}',csv:'CSV',pdf:'PDF'}
const ink:Record<string,string>={docx:'#3973ce',xlsx:'#16835c',pptx:'#d65d32',image:'#bc5284',url:'#167f95',
 md:'#5168aa',json:'#8760bd',csv:'#168376',pdf:'#cc5045'}
const canvasFont='600 14px "Segoe UI", "PingFang SC", "Microsoft YaHei UI", "Noto Sans CJK SC", sans-serif'
let frame=0,expandedId=''
const paint=()=>{if(!frame)frame=requestAnimationFrame(render)}
type Motion={start:number; changes:{from:Box;to:Box;box:Box}[]; dx:number; dy:number; progress:number}
let motion:Motion|undefined
function render(now:number){
 frame=0
 if(motion){
   const t=Math.min(1,Math.max(0,(now-motion.start)/240))
   const progress=1-(1-t)**3
   for(const {from,to,box} of motion.changes){
     box.x=from.x+(to.x-from.x)*progress
     box.y=from.y+(to.y-from.y)*progress
     box.w=from.w+(to.w-from.w)*progress
     box.h=from.h+(to.h-from.h)*progress
   }
   view.x+=motion.dx*(progress-motion.progress)
   view.y+=motion.dy*(progress-motion.progress)
   motion.progress=progress
   const expanded=boxById.get(expandedId)
   if(expanded)noteBox.value={...expanded}
   if(t<1)paint()
   else motion=undefined
 }
 draw()
}
function visibleBox(b:Box){
 const p=screen(b)
 return p.x+b.w*scale.value>=0&&p.x<=width&&p.y>=0&&p.y<=height
}
function viewAnchor(){
 const focus=boxById.get(store.selectedId)
 if(focus&&visibleBox(focus))return focus.node.nodeId
 let best='',distance=Infinity
 for(const b of boxes){
   if(!visibleBox(b))continue
   const p=screen(b)
   const rank=(store.selectedIds.has(b.node.nodeId)?0:width+height)+Math.abs(p.x-width/2)+Math.abs(p.y-height/2)
   if(rank<distance){best=b.node.nodeId;distance=rank}
 }
 return best
}
function positionTree(next:Box[],switching:boolean){
 const id=note.value?.node?.nodeId??''
 const cardChanged=id!==expandedId
 const anchor=id||expandedId||(editing.value?placeholderId:viewAnchor())
 const from=boxById.get(anchor),to=anchor&&next.find(b=>b.node.nodeId===anchor)
 const changed=cardChanged && from && to
 // Keep the clicked point in place. Near an edge move the whole map just
 // enough to reveal the editor, never its DOM independently of the branches.
 let dx=0,dy=0
 if(changed||id&&motion&&from&&to){
   const p=screen(from),dest=screen(to)
   dx=(id?Math.max(16,Math.min(width-noteWidth()-16,p.x)):p.x)-dest.x
   dy=(id?Math.max(62+noteHeight/2,Math.min(height-62-noteHeight/2,p.y)):p.y)-dest.y
 }else if(from&&to&&!fitting){
   dx=(from.x-to.x)*scale.value
   dy=(from.y-to.y)*scale.value
 }
 motion=undefined
 if(changed&&!matchMedia('(prefers-reduced-motion: reduce)').matches){
   const changes:Motion['changes']=[]
   for(const box of next){
     const old=boxById.get(box.node.nodeId)
     if(!old || old.x===box.x&&old.y===box.y&&old.w===box.w&&old.h===box.h)continue
     changes.push({from:old,to:{...box},box})
     Object.assign(box,{x:old.x,y:old.y,w:old.w,h:old.h})
   }
   motion={start:performance.now(),changes,dx,dy,progress:0}
 }else{
   view.x+=dx;view.y+=dy
 }
 expandedId=id
 boxes=next
 boxById=new Map(boxes.map(b=>[b.node.nodeId,b]))
 topRow=mode.value==='vertical'?boxes.filter(b=>b.rail==='top'):[]
 if(switching&&(!from||!to)&&!id&&!editing.value)frameTree(true)
 noteBox.value=boxById.get(id)
 // Keep the last known directory on screen if a reload hides its branch.
 if(note.value?.node?.kind==='directory'&&noteBox.value?.node.kind==='directory'){
   note.value.node=noteBox.value.node
 }
}
function refresh(switching=false){
 if(start){deferredRefresh=true;return}
 const ctx=canvas.value?.getContext('2d')
 if(!store.project||!ctx)return
 ctx.font=canvasFont
 const nodeId=note.value?.node?.nodeId
 positionTree(layout(store.project.root,store.children,s=>ctx.measureText(s).width,
   editing.value?{parentId:draftParent.value,kind:draftKind.value,width:(draftKind.value==='text'?368:editorWidth)/scale.value,
     height:(draftKind.value==='text'?noteHeight:draftKind.value==='url'?100:60)/scale.value}:undefined,
   nodeId?{nodeId,width:noteWidth()/scale.value,height:noteHeight/scale.value}:undefined,
   {mode:mode.value,width,height,decisions}),switching)
 draftBox.value=editing.value?boxes.find(b=>b.node.nodeId===placeholderId):undefined
 if(editing.value&&!draftBox.value&&!busy.value){
   discard()
   store.say('父节点已不可见，请重新选择父节点')
 }
 paint()
}
// Draw each shared horizontal line once, even on rows hundreds of nodes wide.
// Use live box bounds so links stay attached during card transitions.
function drawTopRow(c:CanvasRenderingContext2D,parent:Box,row:Box[],color:string,x0:number,x1:number,y0:number,y1:number){
 const first=row[0],last=row[row.length-1]
 const left=first.x+first.w/2,right=last.x+last.w/2
 const start=parent.y+parent.h/2,end=first.y-first.h/2
 if(start>y1||end<y0||right<x0||left>x1)return
 const center=parent.x+parent.w/2,half=(start+end)/2
 c.beginPath()
 c.moveTo(center,start)
 if(row.length===1)c.lineTo(left,end)
 else{
   c.lineTo(center,half)
   const r=Math.min(7,(right-left)/2,(end-start)/2)
   c.moveTo(left,end)
   c.lineTo(left,half+r)
   c.quadraticCurveTo(left,half,left+r,half)
   c.lineTo(right-r,half)
   c.quadraticCurveTo(right,half,right,half+r)
   c.lineTo(right,end)
   for(let i=1;i<row.length-1;i++){
     const b=row[i],x=b.x+b.w/2
     if(x<x0||x>x1)continue
     c.moveTo(x,half)
     c.lineTo(x,b.y-b.h/2)
   }
 }
 c.lineWidth=1.65
 c.strokeStyle=color
 c.stroke()
}
function draw(){
 const el=canvas.value;if(!el)return
 const c=el.getContext('2d')!,css=getComputedStyle(el),v=(x:string)=>css.getPropertyValue('--'+x).trim()
 const brand=v('brand'),panel=v('panel'),border=v('line'),textColor=v('ink')
 const selectedNodes=band.value?.ids??store.selectedIds
 const cutNodes=cut.value,hovered=hover.value,linkTarget=line.value?.target
 const ratio=devicePixelRatio
 c.setTransform(ratio,0,0,ratio,0,0);c.clearRect(0,0,width,height)
 const {x:tx,y:ty}=view
 c.translate(tx,ty);c.scale(scale.value,scale.value)
 const x0=-tx/scale.value,y0=-ty/scale.value,x1=x0+width/scale.value,y1=y0+height/scale.value
 if(topRow.length)drawTopRow(c,boxes[0],topRow,brand+'aa',x0,x1,y0,y1)
 for(const b of boxes){
 if(b.rail==='top')continue
 const a=boxById.get(b.node.parentId??'')
 if(!a)continue
 if(b.rail){
   const previous=b.previous&&boxById.get(b.previous)
   const x=b.x-(mode.value==='vertical'?12:16),head=b.rail==='header'
   const top=previous?previous.y:a.y+a.h/2
   const trunk=a.x+a.w/2
   if(top>y1||b.y<y0||Math.min(x,head?trunk:x)>x1||Math.max(b.x,head?trunk:b.x)<x0)continue
   c.beginPath()
   if(head){
     c.moveTo(trunk,top);c.lineTo(trunk,top+13);c.lineTo(x,top+13)
   }else c.moveTo(x,top)
   const radius=Math.min(6,Math.max(0,(b.y-top)/2))
   c.lineTo(x,b.y-radius);c.quadraticCurveTo(x,b.y,x+radius,b.y);c.lineTo(b.x,b.y)
   c.lineWidth=b.slim?1.1:1.4;c.strokeStyle=(a.color<0?brand:colors[a.color])+(b.slim?'55':mode.value==='vertical'?'aa':'85')
   c.stroke()
   continue
 }
 if(a.x+a.w>x1||b.x<x0||Math.min(a.y,b.y)>y1||Math.max(a.y,b.y)<y0)continue
 const x=a.x+a.w
 c.beginPath();c.moveTo(x,a.y);c.bezierCurveTo(x+43,a.y,b.x-45,b.y,b.x,b.y)
 c.lineWidth=1.65;c.strokeStyle=colors[b.color]+'a6';c.stroke()
 }
 function rounded(x:number,y:number,w:number,h:number,r:number,bg:string,stroke?:string){
 c.beginPath();c.roundRect(x,y,w,h,r);c.fillStyle=bg;c.fill()
 if(stroke){c.strokeStyle=stroke;c.stroke()}
 }
 for(const b of boxes){
 const {x,y,w,h,node:n}=b
 if(n.nodeId===placeholderId||n.nodeId===expandedId)continue
 if(x>x1||x+w+35<x0||y+h/2+10<y0||y-h/2-10>y1)continue
 const root=!n.parentId,selected=selectedNodes.has(n.nodeId),hot=hovered===n.nodeId
 c.globalAlpha=cutNodes.has(n.nodeId) ? .48 : 1
 const col=root?brand:colors[b.color],active=selected||hot||linkTarget===n.nodeId
 c.lineWidth=selected?1.75:hot?1.4:1
 if(b.slim){
   if(active)rounded(x,y-h/2,w,h,6,col+'18',selected?col:undefined)
   c.save();c.translate(x+7,y);c.scale(.74,.74);c.translate(-x-14,-y)
 }else{
   if(active)rounded(x-3,y-h/2-3,w+6,h+6,14,col+'20')
   c.shadowColor='#16244710';c.shadowBlur=7;c.shadowOffsetY=3
   rounded(x,y-h/2,w,h,b.rail?9:12,root?brand:panel,active?col:border)
   c.shadowColor='transparent';c.shadowBlur=0;c.shadowOffsetY=0
 }
 const vertical=mode.value==='vertical'
 if(vertical){
   c.save()
   c.translate(Math.max(0,(w-(b.nameWidth??0)-verticalLabelPadding)/2),0)
 }
 if(n.kind==='directory'){
 const back=root?'#d4d3fa':'#d19732'
 rounded(x+14,y-10,10,7,2,back)
 rounded(x+14,y-7,22,16,3,back)
 rounded(x+16,y-5,18,10,1,'#fff9e4')
 rounded(x+14,y-3,22,12,3,root?'#fff':'#ffca63')
 }else{
 const ext=n.name.slice(n.name.lastIndexOf('.')+1).toLowerCase()
 const code=['json','csv','md','pdf'].includes(ext)&&n.name.includes('.')?ext:n.kind
 const symbol=symbols[code]??'≡'
 c.save()
 c.translate(x+15,y-(vertical?10:12))
 if(vertical)c.scale(.84,.84)
 c.fillStyle=ink[code]??col
 c.beginPath();c.moveTo(3,0);c.lineTo(13,0);c.lineTo(20,7);c.lineTo(20,21)
 c.arcTo(20,24,17,24,3);c.lineTo(3,24);c.arcTo(0,24,0,21,3)
 c.lineTo(0,3);c.arcTo(0,0,3,0,3);c.fill()
 c.beginPath();c.moveTo(13,0);c.lineTo(13,7);c.lineTo(20,7);c.fillStyle='#ffffff75';c.fill()
 c.font='bold '+(symbol.length>2?8:symbol.length>1?10:13)+'px Arial, sans-serif'
 c.fillStyle='white';c.textAlign='center';c.fillText(symbol,10,19,18)
 c.restore()
 }
 if(b.slim)c.restore()
 c.font=canvasFont
 c.fillStyle=n.state==='conflict'||n.state==='inaccessible'?'#e16954':root?'#fff':textColor
 let s=n.name
 const offset=b.slim?32:46,available=w-offset-11
 if((b.nameWidth??c.measureText(s).width)>available){
   const dot=s.lastIndexOf('.')
   const ext=n.kind!=='directory'&&dot>0?s.slice(dot):''
   // Leave room for the beginning of the name even with an unusually long suffix.
   const keepExt=ext&&c.measureText('…'+ext).width<=available/2
   const suffix=keepExt?'…'+ext:'…'
   const prefix=Array.from(keepExt?s.slice(0,dot):s).slice(0,30)
   while(prefix.length&&c.measureText(prefix.join('')+suffix).width>available)prefix.pop()
   s=prefix.join('')+suffix
 }
 c.fillText(s,x+offset,y+5)
 if(vertical)c.restore()
 if(n.childCount!==0||active||cards.value.length){
 c.lineWidth=1.3;rounded(x+w-10,y-10,20,20,10,panel,col)
 c.fillStyle=col;c.font='bold 13px Arial';c.textAlign='center'
 c.fillText(n.childCount===0?'+':n.collapsed||n.childCount===null?'›':'−',x+w,y+4);c.textAlign='left'
 }
 c.globalAlpha=1
 }
}
function zoom(delta:number,x=width/2,y=height/2){
 const a=scale.value,b=Math.min(2.4,Math.max(.25,a*delta))
 view.x=x-(x-view.x)*b/a;view.y=y-(y-view.y)*b/a;scale.value=b;paint()
}
function frameTree(initial=false,shrinkOnly=false){
 let right=1,top=0,bottom=0
 for(const b of boxes){
   right=Math.max(right,b.x+b.w+12)
   top=Math.min(top,b.y-b.h/2)
   bottom=Math.max(bottom,b.y+b.h/2)
 }
 const down=boxes[1]?.rail!==undefined
 if(!initial)scale.value=Math.min(shrinkOnly?scale.value:1,Math.max(.25,Math.min((width-96)/right,(height-144)/Math.max(1,bottom-top))))
 view.x=frameX(boxes,width,right,scale.value)
 view.y=initial&&down?90:height/2-(top+bottom)*scale.value/2
 paint()
}
async function fit(){
 if(start||fitting)return
 fitting=true
 try{
   // Editors use fixed screen dimensions. Recheck the new world bounds
   // after a zoom, only when the user explicitly requests a fit.
   for(let i=0;i<5;i++){
     const before=scale.value
     frameTree(false,i>0)
     if(before===scale.value||(!editing.value&&!note.value?.node))break
     await nextTick()
   }
 }finally{fitting=false}
}
// Only explicit navigation can bring a new branch into view. A scan or a
// later page must never drag the user's camera toward the newest items.
function showBranch(id:string){
 const parent=boxById.get(id)
 const row=topRow.length&&parent===boxes[0]?topRow:undefined
 if(!parent||(!row&&!decisions.get(id)?.pitch))return
 const p=screen(parent)
 let left=p.x,right=p.x+parent.w*scale.value+12,bottom=p.y+parent.h*scale.value/2
 for(const b of row??boxes){
   if(b.node.parentId!==id)continue
   const pos=screen(b)
   left=Math.min(left,pos.x-16)
   right=Math.max(right,pos.x+(b.w+12)*scale.value)
   bottom=Math.max(bottom,pos.y+b.h*scale.value/2)
 }
 const top=p.y-parent.h*scale.value/2
 if(row&&right-left>width-48){
   // A long row cannot be revealed in full. Keep the clicked parent in view.
   left=p.x
   right=p.x+(parent.w+12)*scale.value
 }
 view.x+=Math.max(24-left,Math.min(0,width-24-right))
 view.y+=Math.max(62-top,Math.min(0,height-62-bottom))
 paint()
}
async function toggleBranch(node:NodeView){
 const result=await store.toggle(node)
 if(!result.collapsed&&store.selectedId===node.nodeId&&!start)showBranch(node.nodeId)
}
function chooseLayout(next:LayoutMode){
 if(start||busy.value)return
 cancelClick()
 mode.value=next
 decisions.clear()
 refresh(true)
 if(!editing.value&&!note.value){
   const allSelected=store.selectedIds.size===boxes.length-1
   if(!store.selectedId||store.selectedId===store.project?.root.nodeId||allSelected)frameTree(true)
   else if(boxById.get(store.selectedId)?.node.collapsed===false)showBranch(store.selectedId)
 }
}
async function focus(id:string){
 const current=note.value
 if(current?.node?.kind==='directory'&&current.node.nodeId!==id){
   if(!await prepareNavigate()){
     if(note.value===current)store.selectedId=current.node.nodeId
     return
   }
   await nextTick()
 }
 const b=boxes.find(v=>v.node.nodeId===id)
 if(b){
   if(motion)motion.dx=motion.dy=0
   const dest=motion?.changes.find(c=>c.box===b)?.to??b
   if(!dest.node.parentId&&boxes[1]?.rail){frameTree(true);return}
   view.x=width/2-(dest.x+dest.w/2)*scale.value;view.y=height/2-dest.y*scale.value;paint()
 }
}
function hit(x:number,y:number){
 const a=(x-view.x)/scale.value,b=(y-view.y)/scale.value
 return boxes.find(i=>i.node.nodeId!==placeholderId&&a>=i.x&&a<=i.x+i.w+12&&Math.abs(i.y-b)<i.h/2)
}
// Both pointer releases precede dblclick. Delay the branch action so a double
// click never moves the target or toggles the branch.
const doubleClickMs=(window as Window & {fileMindDoubleClickMs?:number}).fileMindDoubleClickMs ?? 500
let pendingClick:{id:string;timer:number}|undefined
function cancelClick(){
 window.clearTimeout(pendingClick?.timer)
 pendingClick=undefined
}
// WebViews can dispatch contextmenu on press or after release. A canvas
// right press owns that event even if the pointer ends over an editor.
let guardRightMenu=false
function pointerStarted(e:PointerEvent){
 guardRightMenu=false
 if(e.target!==canvas.value)cancelClick()
}
function guardContext(e:MouseEvent){
 if(!guardRightMenu||e.button!==2)return
 guardRightMenu=false
 e.preventDefault()
 e.stopPropagation()
}
async function activateBody(id:string,double:boolean){
 const node=boxById.get(id)?.node
 if(!node||editing.value||busy.value||note.value?.parent)return
 if(note.value&&!(await saveAndCloseCard()))return
 const box=boxById.get(id)
 if(!box)return
 store.selectedId=id
 if(double)openNote(box)
 else if(box.node.childCount!==0&&box.node.indexMode!=='entryOnly'){
   await store.guard(()=>toggleBranch(box.node))
 }
}
function doubleClick(e:MouseEvent){
 if(e.button!==0||!pendingClick)return
 const {id}=pendingClick
 cancelClick()
 void activateBody(id,true)
}
function local(e:MouseEvent){
 const rect=canvas.value!.getBoundingClientRect()
 return {x:e.clientX-rect.left,y:e.clientY-rect.top}
}
async function context(e:MouseEvent,pressed?:Box|null){
 cancelClick()
 cancel()
 if(editing.value||busy.value)return
 const {x,y}=local(e),box=pressed===undefined?hit(x,y):pressed??undefined
 if(note.value&&!(await saveAndCloseCard()))return
 const node=box&&findNode(box.node.nodeId)
 if(!box||node)emit('menu',node,e.clientX,e.clientY)
}
function down(e:PointerEvent,card?:Card,part?:'port'|'heading'){
 const rightPress=e.button===2&&e.target===canvas.value?e:undefined
 if((e.button!==0&&e.button!==1&&!rightPress)||start||busy.value)return
 cancelClick()
 const pan=!card&&!part&&(space.value||e.button===1||!!rightPress)
 if(pan)e.preventDefault()
 const p=local(e),box=card||pan?undefined:part?noteBox.value:hit(p.x,p.y)
 if(part&&!box)return
 if(editing.value&&(card||box||saving.value)){
   nameInput.value?.focus()
   return
 }
 const handle=part?part==='port':box&&Math.hypot(world(p).x-box.x-box.w,world(p).y-box.y)<=13
 const additive=e.ctrlKey||e.metaKey,range=e.shiftKey
 const marquee=!box&&!pan&&!card&&!note.value&&!editing.value&&e.pointerType!=='touch'
 if(box&&!note.value&&!additive&&!range&&(handle||!store.selectedIds.has(box.node.nodeId)))store.selectedId=box.node.nodeId
 guardRightMenu=!!rightPress
 start={...p,pointer:e.pointerId,origin:{x:card?.x??view.x,y:card?.y??view.y},box,handle,card,heading:part==='heading',
   pan,rightPress,rightTarget:rightPress?hit(p.x,p.y):undefined,additive,range,marquee}
 if(canvas.value?.hasPointerCapture(e.pointerId)===false && e.isTrusted)canvas.value.setPointerCapture(e.pointerId)
}
function cardAt({x,y}:Point){
 if(x<0||y<0||x>width||y>height)return
 const active=note.value?.draft,rect=textCard.value?.$el.getBoundingClientRect()
 if(active&&rect&&!note.value?.parent&&canvas.value){
   const bounds=canvas.value.getBoundingClientRect()
   const left=rect.left-bounds.left,top=rect.top-bounds.top
   if(x>=left-8&&x<=left+rect.width&&y>=top&&y<=top+rect.height)
     return {card:active,x:left+cardWidth/2,y:top+rect.height/2}
 }
 const list=positioned.value
 for(let i=list.length-1;i>=0;i--){
   const c=list[i]
   if(c.card.id===active?.id)continue
   if(Math.abs(c.x-x)<=cardWidth/2+9&&Math.abs(c.y-y)<=cardHeight/2+4)return c
 }
}
function moveProblem(child:NodeView,parent:NodeView){
 if(!child.parentId)return '根节点不能移动'
 if(child.nodeId===parent.nodeId)return '不能把节点连接到自身'
 if(child.parentId===parent.nodeId)return '该节点已经位于此父节点下'
 if(child.state!=='ok'||parent.state!=='ok'||parent.indexMode==='entryOnly')return '请先核对节点状态及父节点的索引方式'
 const visited=new Set<string>()
 for(let id=parent.parentId;id;id=boxById.get(id)?.node.parentId??null){
   if(id===child.nodeId||visited.has(id))return '不能把节点移到自己的后代下'
   visited.add(id)
 }
}
function connection(box:Box,handle:boolean|undefined,p:Point){
 const staged=cardAt(p)
 if(staged){
   if(!handle)return {end:p}
    const problem=parentProblem(box.node)
    return {card:staged.card,end:problem?p:{x:staged.x-cardWidth/2,y:staged.y},target:problem?undefined:staged.card.id,problem}
 }
 const other=hit(p.x,p.y)
 if(!other)return {end:p}
 // The right port assigns children. Dragging a node body moves that node.
 const child=handle?other.node:box.node,parent=handle?box.node:other.node
 const problem=moveProblem(child,parent)
 return {child,parent,problem,target:problem?undefined:other.node.nodeId,
   end:problem?p:screen({x:other.x+(handle?0:other.w),y:other.y})}
}
function move(e:PointerEvent){
 const p=local(e)
 if(!start){hover.value=hit(p.x,p.y)?.node.nodeId??'';return}
 if(start.pointer!==e.pointerId)return
 const dx=p.x-start.x,dy=p.y-start.y
 if(!dragging.value&&Math.hypot(dx,dy)<5)return
 dragging.value=true
 const {box,card,origin}=start
 if(card){
   card.x=origin.x+dx/scale.value;card.y=origin.y+dy/scale.value
 }else if(start.marquee){
   const ids=inMarquee(boxes,world(start),world(p),start.additive?[...store.selectedIds].filter(id=>id!==store.project?.root.nodeId):[])
   band.value={x:Math.min(p.x,start.x),y:Math.min(p.y,start.y),w:Math.abs(dx),h:Math.abs(dy),ids:new Set(ids)}
   paint()
 }else if(!box){
   view.x=origin.x+dx;view.y=origin.y+dy;paint()
 }else{
   const link=connection(box,start.handle,p),b=link.end
   const outgoing=start.handle||link.card
   const a=screen({x:box.x+(outgoing?box.w:0),y:box.y})
   const bend=Math.max(42,Math.abs(b.x-a.x)*.45)*(outgoing?1:-1)
   line.value={path:`M${a.x},${a.y} C${a.x+bend},${a.y} ${b.x-bend},${b.y} ${b.x},${b.y}`,target:link.target}
 }
}
function cancel(){
 const pointer=start?.pointer
 if(band.value){band.value=undefined;paint()}
 if(start?.card&&isTextDraft(start.card)&&dragging.value)flushDrafts()
 start=undefined;dragging.value=false;line.value=undefined
 if(pointer!==undefined&&canvas.value?.hasPointerCapture(pointer))canvas.value.releasePointerCapture(pointer)
 if(deferredRefresh){
   deferredRefresh=false
   // Finish hit testing against the same geometry used at pointerdown.
   void nextTick(()=>refresh())
 }
}
async function usePort(node:NodeView){
 if(busy.value)return
 if(node.indexMode==='entryOnly')return store.say('仅登记目录，请在节点详情中更改索引方式')
 if(node.nodeId===note.value?.node?.nodeId && node.childCount!==0){
   if(textCard.value)await store.guard(textCard.value.toggleBranch)
   else await store.guard(()=>store.toggle(node))
   return
 }
 if(note.value&&!(await saveAndCloseCard()))return
 const current=findNode(node.nodeId)
 if(!current)return
 store.selectedId=current.nodeId
 if(current.childCount===0)await beginCreate(current)
 else await store.guard(()=>toggleBranch(current))
}
async function up(e:PointerEvent){
 if(!start||start.pointer!==e.pointerId)return
 move(e)
 const {box,handle,card,heading,pan,rightPress,rightTarget,range,additive}=start,drag=dragging.value,p=local(e)
 const group=band.value
 cancel()
 if(rightPress&&!drag)return context(rightPress,rightTarget??null)
 if(pan)return
 if(group){store.selectMany([...group.ids].filter(id=>store.nodes.has(id)));return}
 if(note.value?.parent){
   if(!drag&&!box)closeNote()
   return
 }
 if(editing.value){
   if(!drag&&!box&&!linkedDraft.value)void finish()
   return
 }
 if(!drag&&box){
   if(heading)return
   if(handle)return usePort(box.node)
   const id=box.node.nodeId
   if(range||additive){
     if(!box.node.parentId)return
     if(note.value&&!(await saveAndCloseCard()))return
     const parent=box.node.parentId
     const siblings=store.children[parent]??[]
     const old=[...store.selectedIds].filter(id=>id!==store.project?.root.nodeId)
     const ids=extendSelection(old,id,siblings,store.anchorId,range,additive)
     const anchor=range&&siblings.some(n=>n.nodeId===store.anchorId)?store.anchorId:undefined
     store.selectMany(ids,ids.includes(id)?id:ids.at(-1),anchor)
     return
   }
   pendingClick={id,timer:window.setTimeout(()=>{
     pendingClick=undefined
     void activateBody(id,false)
   },doubleClickMs)}
   return
 }
 // Capture the drop target before a description save can reload and relayout the tree.
 const link=box&&connection(box,handle,p)
 if(note.value?.node){
   if(drag&&!box)return
   if(!await saveAndCloseCard())return
   if(box)store.selectedId=box.node.nodeId
 }
 if(card){
   if(!drag&&isTextDraft(card))showDraft(card)
   return
 }
 if(!box||!link){
   if(!drag&&note.value)closeNote()
   if(!drag&&!additive)store.selectMany([])
   return
 }
 const node=findNode(box.node.nodeId)
 if(!node)return
 if(note.value&&note.value.draft?.id!==link.card?.id)closeNote()
 if(link.card?.type==='draft'){
   void beginCreate(node,link.card.kind,link.card)
 }else if(link.card?.type==='source'){
    const issue=parentProblem(node)
    if(issue)return store.say(issue)
   const source=link.card.source
   if(Date.parse(source.expiresAt)<=Date.now())return store.say('暂存已过期，请重新拖入该文件或目录')
   emit('connect',node,source,link.card.mode)
 }else if(link.problem){
   store.say(link.problem)
 }else if(link.child&&link.parent){
   const child=findNode(link.child.nodeId),parent=findNode(link.parent.nodeId)
   if(child&&parent)emit('move',child,parent)
 }
}
function cancelDrag(e:KeyboardEvent){
 if(start&&e.key==='Escape'&&!e.isComposing){
   e.preventDefault()
   cancel()
 }
}
function escape(e:KeyboardEvent){
 if(e.defaultPrevented||e.isComposing||e.keyCode===229)return
 if(e.code==='Space'&&!e.ctrlKey&&!e.metaKey&&!e.altKey&&
    !(e.target instanceof Element&&e.target.closest('input,textarea,button,select,[contenteditable]'))&&
    !document.querySelector('.modal,.node-menu')){
   space.value=true;e.preventDefault();return
 }
 if(e.key==='Escape')cancelClick()
 if(textCard.value){textCard.value.hotkey(e);return}
 if(directoryCard.value&&(e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='s'){
   e.preventDefault()
   void directoryCard.value.save()
 }else if(e.key==='Escape'){cancel();discard()}
}
function wheel(e:WheelEvent){
 if(start)return
 const p=local(e)
 zoom(Math.exp(-e.deltaY*.0014),p.x,p.y)
}
function resize(){
 const el=canvas.value
 if(!el)return
 const w=el.clientWidth,h=el.clientHeight
 const px=Math.floor(w*devicePixelRatio),py=Math.floor(h*devicePixelRatio)
 // Assigning the same bitmap dimensions also clears an already drawn canvas.
 if(w===width&&h===height&&px===el.width&&py===el.height)return
 width=w;height=h
 viewport.width=width;viewport.height=height
 el.width=px;el.height=py;paint()
}
const observer=new ResizeObserver(resize)
watch(()=>[store.children,store.project?.root,draftParent.value,draftKind.value,note.value?.node?.nodeId,
  editing.value||note.value?.node?scale.value:null,note.value?.node?viewport.width:null],()=>refresh(),{deep:true})
watch(()=>[hover.value,store.selectedIds,store.cutIds,store.appearance,cards.value.length,line.value?.target],()=>nextTick(paint),{deep:true})
onMounted(()=>{
 resize();refresh();frameTree(true)
 // The first page is ready. Paint once in this mount instead of waiting
 // behind subsequent background scan notifications in another frame.
 cancelAnimationFrame(frame);render(performance.now())
 observer.observe(canvas.value!)
 window.addEventListener('pagehide',flushDrafts)
 window.addEventListener('pointerdown',pointerStarted,true)
 window.addEventListener('contextmenu',guardContext,true)
 window.addEventListener('keyup',spaceUp)
 window.addEventListener('keydown',cancelDrag,true)
 window.addEventListener('keydown',escape);window.addEventListener('blur',resetGesture)
})
onUnmounted(()=>{
 cancelClick();flushDrafts()
 window.removeEventListener('pagehide',flushDrafts)
 window.removeEventListener('pointerdown',pointerStarted,true)
 window.removeEventListener('contextmenu',guardContext,true)
 window.removeEventListener('keyup',spaceUp)
 observer.disconnect();cancelAnimationFrame(frame);clearTimeout(expiryTimer)
 window.removeEventListener('keydown',cancelDrag,true)
 window.removeEventListener('keydown',escape);window.removeEventListener('blur',resetGesture)
})
defineExpose({fit,focus,stage,stageDraft,removeSource:removeCard,beginCreate,editing:blocking,saving:busy,prepareClose,prepareCloseAsync,prepareNavigate,cancelClick})
</script>
<template>
<canvas ref="canvas" :style="{cursor:line||band?'crosshair':dragging?'grabbing':space?'grab':hover?'pointer':'default'}"
 @auxclick.middle.prevent
 @wheel.prevent="wheel" @contextmenu.prevent="context" @pointerdown="down($event)" @pointermove="move"
 @pointerup="up" @pointercancel="cancel" @lostpointercapture="cancel" @pointerleave="hover=''"
 @dblclick="doubleClick"/>
<div v-if="band" class="marquee" aria-hidden="true" :style="{left:band.x+'px',top:band.y+'px',width:band.w+'px',height:band.h+'px'}"/>
<DirectoryCard v-if="previewNode?.kind==='directory'" ref="directoryCard" :node="previewNode" :key="previewNode.nodeId"
 :style="notePosition" @close="saveAndCloseCard" @drag="down($event,undefined,'heading')"/>
<FileCard v-else-if="previewNode" :node="previewNode" :key="previewNode.nodeId" :style="notePosition" @close="closeNote()"/>
<TextCard v-else-if="note" ref="textCard" :key="note.draft?.id??note.node?.nodeId" :style="notePosition"
 :node="note.node" :draft="note.draft" :parent="note.parent" :local-status="localStatus"
 :snap="!!line&&!!note.draft&&line.target===note.draft.id"
 @edit="editDraft" @close="closeNote" @created="noteCreated" @recover="recoverNote" @flush="flushDrafts"
 @drag="down($event,note.draft)"/>
<div v-else-if="draftPoint" class="draft-node" :data-kind="draftKind"
 :style="{left:draftPoint.x+'px',top:draftPoint.y+'px',width:editorWidth+'px'}"
 @input="problem=''" @contextmenu.stop>
 <div class="draft-row">
  <label class="draft-type" :title="linkedDraft?draftType.name:'更改类型'">
   <component :is="draftType.icon"/>{{draftType.name}}<ChevronDown v-if="!linkedDraft"/>
   <select v-if="!linkedDraft" v-model="draftKind" aria-label="子节点类型" :disabled="saving" @change="switchKind">
    <option v-for="k in kinds" :key="k.id" :value="k.id">{{k.name}}</option>
   </select>
  </label>
   <input v-if="!urlOnly" ref="nameInput" v-model="title" class="draft-name" aria-label="子节点名称"
   :placeholder="draftKind==='directory'?'输入文件夹名称':'输入名称'" :disabled="saving" @keydown.enter="enter">
   <small v-if="!urlOnly&&draftType.ext&&!title.toLowerCase().endsWith(draftType.ext)">{{draftType.ext}}</small>
  <LoaderCircle v-if="saving" class="spin"/>
  <template v-else>
    <button v-if="linkedDraft" class="confirm-create" @click="finish">{{urlOnly?'创建':'重试创建'}}</button>
    <button :title="linkedDraft?'返回暂存 (Esc)':'取消新建 (Esc)'" :aria-label="linkedDraft?'返回暂存':'取消新建'" @click="discard"><X/></button>
  </template>
 </div>
 <input v-if="draftKind==='url'" ref="urlInput" v-model="address" type="url" aria-label="网址"
   placeholder="https://example.com" :disabled="saving" @keydown.enter="enter">
 <div v-if="problem" class="draft-error" role="alert">{{problem}}</div>
</div>
<button v-if="cardPort&&noteBox" class="card-port" :style="cardPort.style" :title="cardPort.label" :aria-label="cardPort.label"
 :disabled="busy" @pointerdown.prevent="down($event,undefined,'port')" @pointerup="up"
 @click="!$event.detail&&usePort(noteBox.node)">{{ cardPort.glyph }}</button>
<svg v-if="line" class="pending-line" aria-hidden="true"><path :d="line.path" :class="{snap:line.target}"/></svg>
<div v-for="{card,x,y} in positioned" v-show="card.id!==linkedDraft?.id&&card.id!==note?.draft?.id" :key="card.id" class="pending-card"
 :data-kind="card.type==='draft'?card.kind:undefined"
 :data-format="isTextDraft(card)?card.format??'txt':undefined"
 :class="{snap:line?.target===card.id, expired:card.type==='source' && expired(card.source)}"
 :style="{left:x+'px',top:y+'px',width:cardWidth+'px',height:cardHeight+'px'}"
 :title="card.type==='source'?card.source.displayPath:'连接后创建'" @pointerdown="down($event,card)" @wheel.prevent="wheel" @contextmenu.prevent>
 <span class="pending-icon"><component v-if="card.type==='draft'" :is="kindFor(card.kind).icon"/><Folder v-else-if="card.source.kind==='directory'"/><File v-else/></span>
  <div v-if="isTextDraft(card)"><b>{{textDraftStem(card.title,card.format)||'未命名文本'}}.{{card.format??'txt'}}</b><small>{{creatingCards.has(card.id)?'正在创建…':card.text || '单击编辑'}}</small></div>
  <div v-else-if="card.type==='draft'"><b>{{defaultDraftTitle(card.kind)}}</b><small v-if="creatingCards.has(card.id)">正在创建…</small><small v-else>{{card.kind==='url'?'待填写网址':'待创建'}}</small></div>
 <div v-else><b>{{ card.source.name }}</b>
  <small v-if="card.id===connecting">正在复制…</small>
  <small v-else-if="expired(card.source)">已过期 · 请重新拖入</small>
  <select v-else-if="card.source.kind==='directory'" v-model="card.mode" aria-label="导入索引方式" @pointerdown.stop>
   <option value="full">完整索引</option><option value="lazy">按需索引</option><option value="entryOnly">仅登记目录</option>
  </select>
  <small v-else>暂存</small>
 </div>
  <button :disabled="card.id===connecting||creatingCards.has(card.id)" title="移出暂存" aria-label="移出暂存" @pointerdown.stop @click="dismissCard(card)"><X/></button>
</div>
<button v-if="cards.length" class="pending-count float" title="定位暂存项" @click="locateCard"><LocateFixed/>暂存 {{ cards.length }}</button>
<LayoutPicker :mode="mode" @choose="chooseLayout"/>
<div class="zoom float"><button title="缩小" @click="zoom(1/1.2)"><Minus/></button><span>{{Math.round(scale*100)}}%</span><button title="放大" @click="zoom(1.2)"><Plus/></button><i/><button title="适合画布" @click="fit"><Scan/></button></div>
<button v-if="store.selected && store.more[store.selected.nodeId]" class="next float" @click="store.guard(()=>store.page(store.selected!.nodeId,true))">加载更多子节点 <ChevronRight/></button>
</template>
<style scoped>
.marquee {position:absolute;pointer-events:none;border:1px solid var(--brand);background:color-mix(in srgb,var(--brand) 13%,transparent);border-radius:3px}
.card-port {
 position:absolute; z-index:7; transform:translate(-50%,-50%); touch-action:none;
 width:21px; height:21px; padding:0; border:1.3px solid currentColor; border-radius:50%;
 background:var(--panel); font:bold 14px Arial;
}
.card-port:hover { background:var(--soft); }
.draft-node .confirm-create { width: auto; padding: 0 7px; white-space: nowrap; color: var(--brand); background: var(--soft); }
.pending-card[data-kind=text] small {display:block;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
</style>
