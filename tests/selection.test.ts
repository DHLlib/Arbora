import test from 'node:test'
import assert from 'node:assert/strict'
import { extendSelection, inMarquee, topLevel } from '../src/selection.ts'
import { plannedFolder } from '../src/importFlow.ts'
import type { Plan } from '../contracts/v1/ipc.ts'

const root = { nodeId: 'root', parentId: null }
const siblings = ['a','b','c','d'].map(nodeId => ({ nodeId, parentId: 'root' }))
const boxes = [root,...siblings].map((node,i) => ({ x: 80, y: 32*i, w: 102, h: 24, node }))

test('marquee uses actual box bounds, both directions and omits root', () => {
  const a = { x: 77, y: -21 }, b = { x: 82, y: 58 }
  assert.deepEqual(inMarquee(boxes, b, a), ['a','b'])
  assert.deepEqual(inMarquee(boxes, a, b, ['d','a']), ['d','a','b'])
  assert.deepEqual(inMarquee(boxes, a, { x: 79, y: 500 }), [])
})
test('modified clicks toggle membership, extend from the original sibling, and preserve unrelated picks only on additive ranges', () => {
  assert.deepEqual(extendSelection(['a','c'],'a',siblings,'c',false,true),['c'])
  assert.deepEqual(extendSelection(['d'],'b',siblings,'d',true,false),['b','c','d'])
  assert.deepEqual(extendSelection(['a'],'d',siblings,'c',true,true),['a','c','d'])
  assert.deepEqual(extendSelection(['other'],'c',siblings,'other',true,false),['c'])
})
test('only the outer owner is processed regardless of order or depth', () => {
  const child = {nodeId:'owned',parentId:'a'}
  const leaf = {nodeId:'sub',parentId:'owned'}
  const tree = new Map([root,...siblings,child,leaf].map(n => [n.nodeId,n]))
  assert.deepEqual(topLevel([leaf, siblings[2], child, siblings[0]],tree),[siblings[2],siblings[0]])
  assert.deepEqual(topLevel([leaf, siblings[2]],tree),[leaf,siblings[2]])
  assert.throws(()=>topLevel([leaf],new Map()))
})
test('copy and move validate real target folder and paired file destinations', () => {
  const target = { parentId:'x', name:'test', folder:'work', createCompanion:false }
  const plan = { op:'copy',to:'work/a.txt',companionFrom:'docs',companionTo:'work/docs' } as Plan
  assert.equal(plannedFolder(target,plan),'work')
  assert.throws(()=>plannedFolder(target,{...plan,companionTo:'other/docs'}))
  assert.equal(plannedFolder({...target,createCompanion:true},
    {...plan,op:'move',to:'work/test.files/a.txt',companionTo:'work/test.files/docs'}),'work/test.files')
})
