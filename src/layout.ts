import type { NodeView } from '../contracts/v1/ipc'

export type LayoutMode = 'auto' | 'horizontal' | 'vertical' | 'compact' | 'mixed'
type Flow = 'horizontal' | 'vertical' | 'compact'
interface Arrangement { flow: Flow; columns: number; pitch: number }
export interface LayoutSession {
  mode: LayoutMode
  width: number
  height: number
  decisions: Map<string, Arrangement>
}
export interface Box {
  node: NodeView; x:number; y:number; w:number; h:number; color:number
  // Column links start at the parent's header or continue the preceding sibling's rail.
  rail?: 'header' | 'indent' | 'continue'
  previous?: string
  slim?: boolean
  nameWidth?: number
}
export const placeholderId = 'draft-child'
const horizontal: Arrangement = {flow:'horizontal', columns:1, pitch:0}
const directoryPitch=292

// Only inspect children already available to the renderer. Unknown child counts
// tell us nothing about depth. Do not fetch or measure names to make a choice.
export function chooseBranch(mode:LayoutMode, list:readonly NodeView[], width:number,
  height:number, depth:number, insideColumn:boolean, knownCount:number|null):Arrangement {
  if(mode==='horizontal'||!list.length)return horizontal
  if(mode==='vertical'){
    // Every visible directory heads a column, including inside another column.
    // The total child count can include files and pages we haven't loaded yet.
    let directories=0
    for(const node of list)if(node.kind==='directory')directories++
    return {flow:'vertical',columns:Math.max(1,directories),pitch:directories>1?directoryPitch:0}
  }
  if(width<=0||height<=0)return horizontal
  const sample=Math.min(100,list.length)
  let folders=0, longest=0, largest=0, small=0
  for(let i=0;i<sample;i++){
    const n=list[i]
    if(n.kind==='directory'||n.container)folders++
    longest=Math.max(longest,n.name.length)
    if(n.childCount!=null){
      largest=Math.max(largest,n.childCount)
      if(n.childCount<=3)small++
    }
  }
  const size=Math.max(list.length,knownCount??0)
  const broad=folders*2>=sample, crowded=size*66>height-140
  const multi=width>=550 && size>=2
  let flow:Flow
  if(mode==='compact')flow=mode
  else if(mode==='mixed'){
    flow=depth===0&&multi?'vertical':broad&&size<=5?'horizontal':'compact'
  }else if(insideColumn){
    // Below a folder header use an indented list. A deep narrow path can
    // continue to the right without fragmenting a column of ordinary files.
    flow=depth>1&&size<=2&&broad&&width>=280?'horizontal':broad?'vertical':'compact'
  }else if(broad && multi && (size>=6||crowded||largest>=10&&small>0)){
    flow='vertical'
  }else if(crowded||size>=12)flow='compact'
  else return horizontal
  if(flow==='horizontal')return horizontal
  const goal=flow==='vertical'||broad?Math.max(directoryPitch,Math.min(360,140+longest*10))
      :Math.max(224,Math.min(336,104+longest*11))
  const capacity=Math.max(1,Math.floor(width/goal))
  const columns=insideColumn||size===1?1:Math.min(size,capacity,broad&&size<=6?3:6)
  return {flow,columns,pitch:columns===1?0:Math.min(380,Math.floor(width/columns))}
}

interface Branch {
  box:Box
  children:Branch[]
  plan:Arrangement
  width:number
  height:number
  head:number
}
interface Pending {
  node:NodeView
  parent?:Branch
  depth:number
  color:number
  available:number
  insideColumn:boolean
}
export function layout(root:NodeView, children:Record<string,NodeView[]>, measure:(s:string)=>number,
  draft?: {parentId:string; kind?:NodeView['kind']; height:number; width?:number}, expanded?: {nodeId:string; width:number; height:number},
  session?:LayoutSession) {
  const vertical=session?.mode==='vertical'
  const order:Branch[]=[], seen=new Set<string>()
  const stack:Pending[]=[{node:root,depth:0,color:-1,available:(session?.width??0)-64,insideColumn:false}]
  while(stack.length){
    const {node:n,parent,depth,color,available,insideColumn}=stack.pop()!
    if(seen.has(n.nodeId))continue
    seen.add(n.nodeId)
    const incoming=parent?.plan.flow??'horizontal'
    const slim=incoming==='compact'||incoming==='vertical'&&n.kind!=='directory'&&!n.container
    const editor=expanded?.nodeId===n.nodeId?expanded:n.nodeId===placeholderId?draft:undefined
    const headerWidth=incoming==='vertical'&&parent&&n.kind==='directory'?parent.plan.pitch-48:0
    const nameWidth=editor?.width?undefined:measure(n.name)
    const w=editor?.width??Math.max(headerWidth,Math.min(292,Math.max(128,Math.ceil(nameWidth??0)+(slim?60:74))))
    const h=editor?.height??(!parent?52:incoming==='horizontal'?44:slim?26:34)
    const box:Box={node:n,x:0,y:0,w,h,color,slim,nameWidth}
    if(parent&&incoming!=='horizontal')box.rail=parent.plan.pitch?'header':'indent'
    const branch:Branch={box,children:[],plan:horizontal,width:w,height:0,head:0}
    parent?.children.push(branch)
    order.push(branch)
    const loaded=n.collapsed?[]:children[n.nodeId]??[]
    let list=loaded
    if(draft?.parentId===n.nodeId){
      list=list.slice()
      list.splice(list.length>6?Math.ceil(list.length/2):list.length,0,
        {...n,nodeId:placeholderId,parentId:n.nodeId,kind:draft.kind??n.kind,container:null,collapsed:true,name:'',title:''})
    }
    // Manual columns follow additions, removals and drafts. Keep the other
    // modes' first decision stable, independent of temporary editors.
    const inputs=vertical?list:loaded
    if(session&&inputs.length){
      let plan=vertical?undefined:session.decisions.get(n.nodeId)
      if(!plan){
        plan=chooseBranch(session.mode,inputs,available,session.height,depth,insideColumn,n.childCount)
        session.decisions.set(n.nodeId,plan)
      }
      branch.plan=plan
    }
    const {flow,columns,pitch}=branch.plan
    const budget=flow==='horizontal'?available-w-78:columns>1?pitch-36:available-32
    for(let i=list.length-1;i>=0;i--)stack.push({
      node:list[i],parent:branch,depth:depth+1,color:color<0?i%5:color,
      available:Math.max(1,budget),insideColumn:insideColumn||columns>1,
    })
  }

  // Size each subtree once. Record offsets relative to its top left, then
  // resolve world coordinates iteratively, including very deep paths.
  for(let i=order.length-1;i>=0;i--){
    const b=order[i], {box,children:items,plan}=b
    const padding=box.slim?3:box.rail?6:22
    if(!items.length){
      b.height=box.h+padding
      b.head=b.height/2
    }else if(plan.flow==='horizontal'){
      let total=0
      for(const child of items){
        total+=child.height
        b.width=Math.max(b.width,box.w+78+child.width)
      }
      b.height=Math.max(box.h+padding,total)
      b.head=b.height/2
      let y=(b.height-total)/2
      for(const child of items){
        child.box.x+=box.w+78
        child.box.y+=y
        y+=child.height
      }
    }else{
      const lanes=Math.min(items.length,plan.columns)
      // Reserve the header row even when files occur between directories.
      // Only the placement order changes, never traversal or selection order.
      const cells=vertical&&lanes>1&&lanes<items.length
        ?items.filter(c=>c.box.node.kind==='directory').concat(items.filter(c=>c.box.node.kind!=='directory'))
        :items
      const sizes=new Array<number>(lanes).fill(plan.pitch)
      const totals=new Array<number>(lanes).fill(0)
      const grid=plan.pitch>0
      const inset=grid?24:32
      for(let j=0;j<cells.length;j++){
        const k=j%lanes
        sizes[k]=Math.max(sizes[k],cells[j].width+inset+(grid?24:0))
      }
      const starts=[0]
      for(let k=1;k<lanes;k++)starts.push(starts[k-1]+sizes[k-1])
      b.width=Math.max(box.w,starts[lanes-1]+sizes[lanes-1])
      // Keep expanded headers level with their collapsed siblings.
      b.head=box.h/2+(vertical&&box.rail==='header'?padding/2:2)
      if(grid&&!box.node.parentId)box.x=(b.width-box.w)/2
      const y=box.h+(grid?34:8)
      for(let j=0;j<cells.length;j++){
        const k=j%lanes,child=cells[j]
        if(j>=lanes){
          child.box.rail='continue'
          child.box.previous=cells[j-lanes].box.node.nodeId
        }
        child.box.x+=starts[k]+inset
        child.box.y+=y+totals[k]
        totals[k]+=child.height
        b.height=Math.max(b.height,y+totals[k]+(box.node.parentId?13:0))
      }
    }
    box.y+=b.head
  }
  const origin=order[0].head
  const result:Box[]=[]
  for(const b of order){
    const {box,children:items}=b
    const top=box.y-b.head
    const left=box===order[0].box?0:box.x
    for(const child of items){
      child.box.x+=left
      child.box.y+=top
    }
    box.y-=origin
    result.push(box)
  }
  return result
}
