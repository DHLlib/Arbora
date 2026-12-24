import assert from 'node:assert/strict'
import {test} from 'node:test'
import {createPinia, setActivePinia} from 'pinia'

// Exercise the actual store against a paged session with a fixed map revision.
// Expansion is kept by the mock server, just like the native Project handle.
test('locating and folding a long branch preserves loaded pages only until close', async t => {
  const root = {nodeId:'root', parentId:null, version:5, collapsed:false, childCount:1}
  const folder = {nodeId:'folder', parentId:'root', version:3, collapsed:true, childCount:215}
  const files = Array.from({length:215}, (_, i) => ({
    nodeId:'f'+i, parentId:'folder', version:1, collapsed:true, childCount:0,
  }))
  const view = {sessionId:'s', root, revision:9, activeJobIds:[], issueCount:0}
  const changes:string[] = []
  function dispatch(cmd:string, d:any) {
    assert.equal(d.sessionId,view.sessionId)
    const node = [root,folder,...files].find(n => n.nodeId===d.nodeId)
    switch(cmd){
      case 'project_state': return view
      case 'node_get':
        return {node,revision:9,ancestors:node===root?[]:node===folder?['root']:['root','folder']}
      case 'nodes_children': {
        const list = d.nodeId==='root'?[folder]:files
        const offset = Number(d.cursor)
        const next = offset+d.limit
        return {items:list.slice(offset,next),revision:9,nextCursor:next<list.length?String(next):null}
      }
      case 'node_collapse':
        assert.ok(node)
        assert.equal(d.expectedVersion,node.version)
        node.collapsed=d.collapsed
        changes.push(node.nodeId)
        return {node,revision:9}
      case 'project_close': return {closed:true}
      default: throw Error('Unexpected command '+cmd)
    }
  }
  const mock = {
    clearTimeout,
    __TAURI_INTERNALS__:{invoke:async(cmd:string,{request}:any)=>({
      requestId:request.requestId,apiVersion:1,data:structuredClone(dispatch(cmd,request.data)),
    })},
  }
  Object.defineProperty(globalThis,'window',{value:mock,configurable:true})
  t.after(()=>Reflect.deleteProperty(globalThis,'window'))
  const {useMind}=await import('../src/store.ts')
  setActivePinia(createPinia())
  const store=useMind()
  const open=()=>store.start(structuredClone({...view, firstPage:{items:[folder],revision:9,nextCursor:null}}) as any)
  open()
  await store.locate('f214')
  assert.equal(store.selected?.nodeId,'f214')
  assert.equal(store.children.folder.length,215)
  await store.locate('f1')
  assert.equal(store.children.folder.length,215)
  store.selectedId='folder'
  await store.toggle(store.selected!)
  assert.equal(store.selected?.nodeId,'folder')
  assert.equal(store.children.folder,undefined)
  await store.toggle(store.selected!)
  assert.equal(store.children.folder.length,215)
  assert.equal(store.more.folder,'')
  assert.equal(store.project?.revision,9)
  assert.deepEqual(changes,['folder','folder','folder'])
  await store.close()
  view.sessionId='another'
  folder.collapsed=true
  open()
  await store.toggle(store.children.root[0])
  assert.equal(store.children.folder.length,100)
  assert.equal(store.more.folder,'100')
  await store.page('folder',true)
  assert.equal(store.children.folder.length,200)
})
