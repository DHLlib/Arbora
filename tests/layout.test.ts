import {test} from 'node:test'
import assert from 'node:assert/strict'
import {layout,placeholderId} from '../src/layout.ts'
const n=(id:string,parentId:string|null=null,collapsed=false)=>({nodeId:id,parentId,name:id,title:id,collapsed} as any)
test('layout measures the directory name and full filenames independently of legacy titles',()=>{
 const root={...n('root'),name:'Project',title:'Old root',titleMode:'custom'}
 const file={...n('file','root'),name:'report.final.TXT',title:'Alias',titleMode:'custom'}
 const auto={...n('auto','root'),name:'notes.txt',title:'notes',titleMode:'auto'}
 const measured:string[]=[]
 const boxes=layout(root,{root:[file,auto]},name=>{measured.push(name);return name.length*10})
 assert.deepEqual(measured,['Project','report.final.TXT','notes.txt'])
 assert.deepEqual(boxes.map(b=>b.w),[144,234,164])
})
test('a draft placeholder does not inherit the parent name for measurement',()=>{
 const root=n('long-parent-name')
 const [,draft]=layout(root,{},name=>name.length*10,{parentId:root.nodeId,height:60})
 assert.equal(draft.node.name,'')
 assert.equal(draft.w,128)
})
test('draft occupies a child slot without changing collapse state or indexed children',()=>{
 const root=n('a'),parent=n('b','a',true),sibling=n('c','a')
 const tree={a:[parent,sibling],b:[n('hidden','b')]}
 const boxes=layout(root,tree,()=>80,{parentId:'b',height:100})
 const child=boxes.find(b=>b.node.nodeId===placeholderId)!
 assert.equal(child.node.parentId,'b')
 assert.equal(child.h,100)
 assert.ok(child.x>boxes[1].x+boxes[1].w)
 assert.ok(boxes.at(-1)!.y-child.y>72)
 assert.equal(parent.collapsed,true)
 assert.equal(tree.b.length,1)
 assert.equal(layout(root,tree,()=>80).length,3)
})
test('independent branches do not overlap; collapse prunes descendants',()=>{
 const root=n('a'),b=n('b','a'),c=n('c','a')
 const tree={a:[b,c],b:[n('d','b'),n('e','b')]}
 const boxes=layout(root,tree,()=>90)
 assert.equal(boxes.length,5)
 assert.ok(boxes[4].y>boxes[3].y+44)
 assert.equal(boxes[1].y,(boxes[2].y+boxes[3].y)/2)
 b.collapsed=true
 assert.equal(layout(root,tree,()=>90).length,3)
})
test('an open text node reserves space for its entire branch at any zoom',()=>{
 const root=n('root'),note=n('note','root')
 const tree={root:[n('above','root'),note,n('below','root')],note:[n('child','note')]}
 const original=layout(root,tree,()=>70)
 for(const zoom of [.25,1,2.4]){
   const [parent,above,open,child,below]=layout(root,tree,()=>70,undefined,
     {nodeId:'note',width:368/zoom,height:248/zoom})
   assert.equal(open.x,original[2].x)
   assert.ok(Math.abs(open.y-parent.y)<1e-8)
   assert.ok(Math.abs(open.h*zoom-248)<1e-8)
   assert.ok(Math.abs(open.w*zoom-368)<1e-8)
   assert.ok(above.y<original[1].y && below.y>original[4].y)
   assert.ok(above.y+above.h/2 < open.y-open.h/2)
   assert.ok(below.y-below.h/2 > open.y+open.h/2)
   assert.equal(child.x,open.x+open.w+78)
 }
 assert.deepEqual(layout(root,tree,()=>70),original)
})
test('deep chain and a cyclic back edge terminate',()=>{
 const tree:Record<string,any[]>={}
 for(let i=0;i<12000;i++)tree[i]=[n(String(i+1),String(i))]
 tree[12000]=[n('0','12000')]
 assert.equal(layout(n('0'),tree,()=>100).length,12001)
})
