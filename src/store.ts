import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {defineStore} from 'pinia'
import {ref,computed} from 'vue'
import type {Command,Commands,Events,Payload,Success,NodeView,Job,Project,Change,Plan,Source,Appearance,Issue} from '../contracts/v1/ipc'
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
 const project=ref<Project>(),selectedId=ref(''),children=ref<Record<string,NodeView[]>>({}),more=ref<Record<string,string>>({})
 const job=ref<Job>(),appearance=ref<Appearance>({theme:'system',backgroundOpacity:1,version:0})
 const toast=ref(''),issues=ref<Issue[]>([])
 const session=computed(()=>({sessionId:project.value?.sessionId??''}))
 const target=(nodeId:string)=>({...session.value,nodeId})
 const nodes=computed(()=>new Map([...(project.value?[project.value.root]:[]),...Object.values(children.value).flat()].map(n=>[n.nodeId,n])))
 const selected=computed(()=>nodes.value.get(selectedId.value)??project.value?.root)
 let timeout=0
 function say(s:string){toast.value=s;clearTimeout(timeout);timeout=window.setTimeout(()=>toast.value='',4600)}
 function report(e:any){say(e?.message??String(e))}
 async function guard(fn:()=>Promise<unknown>){try{await fn()}catch(e){report(e)}}
 async function page(nodeId:string,append=false){
 const s=session.value.sessionId
 const res=await call('nodes_children',{...target(nodeId),cursor:append?more.value[nodeId]??null:null,limit:100})
 if(s!==session.value.sessionId)return []
 const list=append?[...(children.value[nodeId]??[]),...res.items]:res.items
 children.value[nodeId]=list
 more.value[nodeId]=res.nextCursor??''
 return list
 }
 let loading=false,pending=false
 async function reload(){
 if(!project.value)return
 if(loading){pending=true;return}
 loading=true
 try{
 const state=await call('project_state',session.value)
 if(state.sessionId!==session.value.sessionId)return
 project.value=state
 const queue=[state.root],visible=new Set<string>()
 for(let i=0;i<queue.length;i++){
 const n=queue[i]
 if(visible.has(n.nodeId)||n.collapsed||n.childCount===0)continue
 visible.add(n.nodeId)
 const amount=children.value[n.nodeId]?.length??0
 let list=await page(n.nodeId)
 while(list.length<amount&&more.value[n.nodeId])list=await page(n.nodeId,true)
 queue.push(...list)
 }
 for(const k of Object.keys(children.value))if(!visible.has(k))delete children.value[k]
 if(state.issueCount)issues.value=(await call('issues_list',{...session.value,cursor:null,limit:100})).items
 else issues.value=[]
 }finally{loading=false;if(pending){pending=false;void guard(reload)}}
 }
 async function wait(jobId:string){
 const ref={...session.value,jobId}
 for(;;){
 const j=await call('job_get',ref)
 job.value=j
 if(j.state==='failed'||j.state==='needsRepair'){job.value=undefined;throw j.error}
 if(j.state==='cancelled'){job.value=undefined;throw new Error('已取消任务')}
 if(j.state==='succeeded'){job.value=undefined;return j.resultNodeId}
 await new Promise(r=>setTimeout(r,160))
 }
 }
 async function start(previewId:string,mode:'open'|'bind'){
 const p=await call('project_open',{previewId,mode})
 project.value=p;selectedId.value=p.root.nodeId;await reload()
 for(const id of p.activeJobIds)await wait(id)
 await reload()
 }
 async function toggle(n:NodeView){
 await call('node_collapse',{...target(n.nodeId),expectedVersion:n.version,collapsed:!n.collapsed})
 await reload()
 }
 async function locate(nodeId:string){
 const {ancestors}=await call('node_get',target(nodeId))
 for(const [i,a] of ancestors.entries()){
 const {node}=await call('node_get',target(a))
 if(node.collapsed)await call('node_collapse',{...target(a),expectedVersion:node.version,collapsed:false})
 let list=await page(a)
 while(!list.some(x=>x.nodeId===(ancestors[i+1]??nodeId))&&more.value[a])list=await page(a,true)
 }
 selectedId.value=nodeId
 await reload()
 }
 async function plan(change:Change):Promise<Plan>{
 return call('change_preview',{...session.value,change})
 }
 async function commit(p:Plan){
 const j=await call('change_commit',{...session.value,planId:p.planId})
 const result=await wait(j.jobId)
 await reload()
 if(result)await locate(result)
 return result?nodes.value.get(result):undefined
 }
 function install(drop:(items:Source[],position?:{x:number;y:number})=>void){
 if(!native)return
 void guard(async()=>{
 appearance.value=await call('appearance_get',{})
 await on('fm:sources-dropped',v=>drop(v.sources,v.position))
 await on('fm:tree-changed',v=>{if(v.sessionId===session.value.sessionId&&v.revision>(project.value?.revision??0))void guard(reload)})
 })
 }
 async function close(){
 await call('project_close',session.value)
 project.value=undefined;children.value={};more.value={};issues.value=[];selectedId.value=''
 }
 return {project,selectedId,children,more,selected,session,target,job,appearance,toast,issues,say,report,guard,page,reload,wait,start,toggle,locate,plan,commit,install,close}
})
