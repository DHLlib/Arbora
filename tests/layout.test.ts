import {test} from 'node:test'
import assert from 'node:assert/strict'
import {layout} from '../src/layout.ts'
const n=(id:string,parentId:string|null=null,collapsed=false)=>({nodeId:id,parentId,title:id,collapsed} as any)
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
test('deep chain and a cyclic back edge terminate',()=>{
 const tree:Record<string,any[]>={}
 for(let i=0;i<12000;i++)tree[i]=[n(String(i+1),String(i))]
 tree[12000]=[n('0','12000')]
 assert.equal(layout(n('0'),tree,()=>100).length,12001)
})
