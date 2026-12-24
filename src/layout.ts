import type { NodeView } from '../contracts/v1/ipc'
export interface Box {node: NodeView; x:number; y:number; w:number; h:number; color:number}
export const placeholderId = 'draft-child'
export function layout(root:NodeView, children:Record<string,NodeView[]>, measure:(s:string)=>number,
  draft?: {parentId:string; height:number}, expanded?: {nodeId:string; width:number; height:number}) {
 // A draft participates in layout only. Never expand or mutate the stored tree
 // until the user has supplied a valid name and creation has succeeded.
 const listFor = (n:NodeView) => {
  const list = n.collapsed ? [] : children[n.nodeId]??[]
  if (draft?.parentId !== n.nodeId) return list
  const items = list.slice()
  const slot = items.length > 6 ? Math.ceil(items.length/2) : items.length
  items.splice(slot,0,{...n,nodeId:placeholderId,parentId:n.nodeId,collapsed:true,name:'',title:''})
  return items
 }
 const order:Box[] = [], heights=new Map<string,number>(), seen=new Set<string>()
 const stack=[{node:root,x:0,y:0,color:-1}]
 while(stack.length) {
  const item=stack.pop()!, n=item.node
  if(seen.has(n.nodeId)) continue
  seen.add(n.nodeId)
  const editor=expanded?.nodeId===n.nodeId ? expanded : undefined
  const w=editor?.width ?? Math.min(292,Math.max(128,Math.ceil(measure(n.name))+74))
  const h=editor?.height ?? (n.nodeId===placeholderId&&draft?draft.height:n.parentId?44:52)
  order.push({...item,w,h})
  const list=listFor(n)
  for(let i=list.length-1;i>=0;i--) stack.push({node:list[i],x:item.x+w+78,y:0,color:item.color<0?i%5:item.color})
 }
 const total=(n:NodeView)=>listFor(n).reduce((s,c)=>s+(heights.get(c.nodeId)??0),0)
 for(let i=order.length-1;i>=0;i--) {
  const b=order[i]; heights.set(b.node.nodeId,Math.max(b.h+22,total(b.node)))
 }
 const offsets=new Map<string,number>()
 for(const b of order){
  const n=b.node
  if(n.parentId){
    const h=heights.get(n.nodeId)!,top=offsets.get(n.parentId)??0
    b.y=top+h/2;offsets.set(n.parentId,top+h)
  }
  offsets.set(n.nodeId,b.y-total(n)/2)
 }
 return order
}
