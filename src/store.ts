import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {defineStore} from 'pinia'
import {ref,computed} from 'vue'
import type {Command,Commands,Events,Payload,Success,NodeView,Job,Project,Change,Plan,Source,Appearance} from '../contracts/v1/ipc'
export const native=!!(window as unknown as {__TAURI_INTERNALS__:unknown}).__TAURI_INTERNALS__
export async function call<C extends Command>(c:C, data:Commands[C]['input']):Promise<Commands[C]['output']>{
 if(!native)throw new Error('请通过 FileMind 桌面应用打开本地文件夹')
 const requestId=crypto.randomUUID()
 try{
 const r=await invoke<Success<C>>(c,{request:{apiVersion:1,requestId,data}})
 if(r.requestId!==requestId || r.apiVersion!==1)throw new Error('接口版本或请求编号不一致')
 return r.data
 }catch(e:any){throw e?.error??e}
}
export async function on<K extends keyof Events>(event:K,fn:(v:Events[K])=>void){
 if(native)await listen<Payload<K>>(event,e=>{if(e.payload.apiVersion===1)fn(e.payload.data)})
}
export const useMind=defineStore('mind',()=>{
 const project=ref<Project>(),children=ref<Record<string,NodeView[]>>({}),more=ref<Record<string,string>>({})
 const focusId=ref(''),anchorId=ref(''),marked=ref<string[]>([]),cutIds=ref<string[]>([])
 function selectMany(ids:string[],focus=ids.at(-1)??'',anchor=focus){
   marked.value=ids
   focusId.value=focus
   anchorId.value=anchor
 }
 const selectedId=computed({get:()=>focusId.value,set:(id:string)=>selectMany(id?[id]:[],id)})
 const job=ref<Job>(),appearance=ref<Appearance>({theme:'system',backgroundOpacity:1,version:0})
 const toast=ref('')
 const session=computed(()=>({sessionId:project.value?.sessionId??''}))
 const target=(nodeId:string)=>({...session.value,nodeId})
 const nodes=computed(()=>new Map([...(project.value?[project.value.root]:[]),...Object.values(children.value).flat()].map(n=>[n.nodeId,n])))
 const selected=computed(()=>nodes.value.get(selectedId.value)??project.value?.root)
 const selection=computed(()=>marked.value.flatMap(id=>nodes.value.get(id)??[]))
 const selectedIds=computed(()=>new Set(selection.value.map(n=>n.nodeId)))
 let timeout=0
 function say(s:string){toast.value=s;clearTimeout(timeout);timeout=window.setTimeout(()=>toast.value='',4600)}
 function report(e:any){say(e?.message??String(e))}
 async function guard(fn:()=>Promise<unknown>){try{await fn()}catch(e){report(e)}}
 // Release hidden rows, but remember how far the user paged in this session.
 // Publish complete pages together so selection doesn't briefly fall back to root.
 const loaded=new Map<string,number>()
 async function page(nodeId:string,append=false,through?:string){
 const s=session.value.sessionId
 const list:NodeView[]=append?[...(children.value[nodeId]??[])]:[]
 let cursor:string|null=append?more.value[nodeId]||null:null
 const amount=loaded.get(nodeId)??0
 do{
   const res:Commands['nodes_children']['output']=await call('nodes_children',{...target(nodeId),cursor,limit:100})
   if(closing||s!==session.value.sessionId)return []
   list.push(...res.items)
   cursor=res.nextCursor
   if(through&&res.items.some(n=>n.nodeId===through))through=undefined
 }while(cursor&&(list.length<amount||through))
 if(list.length>100)loaded.set(nodeId,list.length)
 else loaded.delete(nodeId)
 children.value[nodeId]=list
 more.value[nodeId]=cursor??''
 return list
 }
 const indexing=ref(false)
 let loading:Promise<void>|undefined
 let pending=false,refreshTimer=0,closing=false
 function reload():Promise<void>{
 pending=true
 if(!loading)loading=(async()=>{
   try{while(pending){pending=false;await reloadOnce()}}
   finally{loading=undefined}
 })()
 return loading
 }
 async function reloadOnce(){
 if(!project.value||closing)return
 const owner=session.value.sessionId
 try{
 const state=await call('project_state',session.value)
 if(state.sessionId!==session.value.sessionId)return
 project.value=state
 const queue=[state.root],visible=new Set<string>()
 for(let i=0;i<queue.length;i++){
 const n=queue[i]
 if(state.sessionId!==session.value.sessionId)return
 if(visible.has(n.nodeId)||n.collapsed||n.childCount===0)continue
 visible.add(n.nodeId)
 const list=await page(n.nodeId)
 queue.push(...list)
 }
 if(state.sessionId!==session.value.sessionId)return
 for(const k of Object.keys(children.value))if(!visible.has(k)){delete children.value[k];delete more.value[k]}
 if(marked.value.length>1){
   const ids=[...selectedIds.value]
   if(ids.length!==marked.value.length)selectMany(ids,ids.includes(focusId.value)?focusId.value:ids.at(-1))
 }
 }catch(e:any){
   if(closing||owner!==session.value.sessionId)return
   if(e?.code==='CURSOR_STALE'){pending=true;return}
   throw e
 }
 }
 async function wait(jobId:string){
 const ref={...session.value,jobId}
 while(!closing&&ref.sessionId===session.value.sessionId){
 const j=await call('job_get',ref)
 if(ref.sessionId!==session.value.sessionId)return
 job.value=j
 if(j.state==='failed'||j.state==='needsRepair'){job.value=undefined;throw j.error}
 if(j.state==='cancelled'){job.value=undefined;throw new Error('已取消任务')}
 if(j.state==='succeeded'){
   job.value=undefined
   if(j.op==='trash'&&!bulk.value)say(j.projectBin?'已移入项目回收站，可从顶部回收站按钮查看':'已移入系统回收站')
   return j.resultNodeId
 }
 await new Promise(r=>setTimeout(r,160))
 }
 }
 function start(p:Project){
 const {firstPage,...state}=p
 project.value=state
 selectedId.value=p.root.nodeId
 if(firstPage&&!p.root.collapsed){
   children.value[p.root.nodeId]=firstPage.items
   more.value[p.root.nodeId]=firstPage.nextCursor??''
 }
 // Paint the first page without waiting for work outside the viewport.
 if(!firstPage || firstPage.items.some(n=>!n.collapsed&&n.childCount!==0))void guard(reload)
 if(p.activeJobIds.length)void followScan(p.sessionId,p.activeJobIds[0])
 }
 async function followScan(s:string,id:string){
   indexing.value=true
   try{await wait(id)}
   catch(e){if(!closing&&s===session.value.sessionId)report(e)}
   finally{
     if(s===session.value.sessionId){
       window.clearTimeout(refreshTimer);refreshTimer=0
       await guard(reload)
       if(s===session.value.sessionId)indexing.value=false
     }
   }
 }
 // The first paint can precede the scan of this branch. Retry only this
 // session's view change, keeping the original intent and the version check.
 async function setCollapsed(n:NodeView,collapsed:boolean){
 const ref=target(n.nodeId)
 const apply=(expectedVersion:number)=>call('node_collapse',{...ref,expectedVersion,collapsed})
 try{return (await apply(n.version)).node}
 catch(e:any){
   if(e?.code!=='STALE_VERSION'||closing||ref.sessionId!==session.value.sessionId)throw e
   const {node}=await call('node_get',ref)
   if(closing||ref.sessionId!==session.value.sessionId||node.nodeId!==n.nodeId||
     node.state!=='ok'||node.indexMode==='entryOnly'||node.parentId!==n.parentId||
     node.kind!==n.kind||node.container!==n.container)throw e
   if(node.collapsed===collapsed)return node
   return (await apply(node.version)).node
 }
 }
 async function toggle(n:NodeView){
 const node=await setCollapsed(n,!n.collapsed)
 await reload()
 return node
 }
 async function locate(nodeId:string){
 const {ancestors}=await call('node_get',target(nodeId))
 for(const [i,a] of ancestors.entries()){
 const {node}=await call('node_get',target(a))
 if(node.collapsed)await setCollapsed(node,false)
 const next=ancestors[i+1]??nodeId
 const list=await page(a,false,next)
 // A warning can refer to a missing item or a child of a missing folder.
 if(!list.some(x=>x.nodeId===next)){nodeId=a;break}
 }
 selectedId.value=nodeId
 await reload()
 return nodeId
 }
 async function plan(change:Change):Promise<Plan>{
 return call('change_preview',{...session.value,change})
 }
 async function commit(p:Plan,allowProjectBin=false){
 const j=await call('change_commit',{...session.value,planId:p.planId,...(p.op==='trash'?{allowProjectBin}:{})})
 const result=await wait(j.jobId)
 await reload()
 if(result)await locate(result)
 return result?nodes.value.get(result):undefined
 }
 const bulk=ref(false)
 function install(drop:(items:Source[],position?:{x:number;y:number})=>void){
 if(!native)return
 void guard(async()=>{
 appearance.value=await call('appearance_get',{})
 await on('fm:sources-dropped',v=>drop(v.sources,v.position))
 await on('fm:tree-changed',v=>{
   if(bulk.value||v.sessionId!==session.value.sessionId||v.revision<=(project.value?.revision??0))return
   if(v.origin!=='external'){void guard(reload);return}
   scheduleRefresh()
 })
 await on('fm:issues-changed',v=>{
   if(!bulk.value&&v.sessionId===session.value.sessionId&&v.revision>(project.value?.revision??0))scheduleRefresh()
 })
 })
 }
 function scheduleRefresh(){
 if(!refreshTimer)refreshTimer=window.setTimeout(()=>{refreshTimer=0;void guard(reload)},100)
 }
 async function close(){
 if(closing)return
 closing=true
 try{await call('project_close',session.value)}finally{closing=false}
 indexing.value=false
 pending=false
 toast.value=''
 window.clearTimeout(refreshTimer);refreshTimer=0;job.value=undefined
 loaded.clear()
 cutIds.value=[]
 project.value=undefined;children.value={};more.value={};selectedId.value=''
 }
 return {project,indexing,selectedId,anchorId,selection,selectedIds,selectMany,nodes,cutIds,bulk,children,more,selected,session,target,job,appearance,toast,say,report,guard,page,reload,wait,start,toggle,locate,plan,commit,install,close}
})
