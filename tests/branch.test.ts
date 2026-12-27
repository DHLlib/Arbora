import test from 'node:test'
import assert from 'node:assert/strict'
import { createPinia } from 'pinia'
import type { NodeView } from '../contracts/v1/ipc.ts'

// Use the real store with a desktop bridge that can advance the branch
// between first paint, the first click and the version-checked retry.
const bridge = { invoke: async (_command: string, _payload: any): Promise<any> => {} }
Object.assign(globalThis, { window: { __TAURI_INTERNALS__: bridge } })
const { useMind } = await import('../src/store.ts')
const stale = { code: 'STALE_VERSION' }
const initial: NodeView = {
  nodeId: 'branch', parentId: 'root', kind: 'directory', title: '目录', name: '目录',
  titleMode: 'auto', container: null, version: 1, state: 'ok', collapsed: true,
  childCount: null, indexMode: 'full', scan: 'unscanned',
}
const scanned: NodeView = { ...initial, version: 2, childCount: 1, scan: 'complete' }

function setup(latest = scanned, failAgain = false) {
  const store = useMind(createPinia())
  const root = { ...scanned, nodeId: 'root', parentId: null, collapsed: false }
  const project = { sessionId: 'session', root, activeJobIds: [], firstPage: { items: [initial], nextCursor: null } }
  const changes: Array<[number, boolean]> = []
  let current = latest
  let reads = 0
  bridge.invoke = async (command, { request: { requestId, data } }) => {
    assert.equal(data.sessionId, 'session')
    const ok = (data: unknown) => ({ requestId, apiVersion: 1, data })
    switch (command) {
      case 'node_collapse':
        assert.equal(data.nodeId, 'branch')
        changes.push([data.expectedVersion, data.collapsed])
        if (data.expectedVersion !== current.version || failAgain) throw { error: stale }
        current = { ...current, collapsed: data.collapsed }
        return ok({ node: current })
      case 'node_get':
        reads++
        assert.equal(data.nodeId, 'branch')
        return ok({ node: current })
      case 'project_state': return ok(project)
      case 'nodes_children': return ok({ items: data.nodeId === 'root' ? [current] : [{ ...initial, nodeId: 'child', parentId: 'branch' }], nextCursor: null })
      default: throw Error(command)
    }
  }
  store.start(project as Parameters<typeof store.start>[0])
  return { store, changes, reads: () => reads }
}

test('one click still shows children when the first scan advances the version', async () => {
  const { store, changes, reads } = setup()
  await store.toggle(initial)
  assert.deepEqual(changes, [[1, false], [2, false]])
  assert.equal(store.nodes.get('child')?.parentId, 'branch')
  await store.toggle(store.nodes.get('branch')!)
  assert.deepEqual(changes.at(-1), [2, true])
  assert.equal(store.nodes.has('child'), false)
  assert.equal(reads(), 1)
})

test('a concurrent expansion is not reversed by a stale click', async () => {
  const { store, changes } = setup({ ...scanned, collapsed: false })
  await store.toggle(initial)
  assert.deepEqual(changes, [[1, false]])
  assert.ok(store.nodes.has('child'))
})

test('do not follow a stale click into a moved, missing or excluded branch', async () => {
  for (const row of [{ parentId: 'elsewhere' }, { state: 'missing' }, { indexMode: 'entryOnly' }] as const) {
    const { store, changes } = setup({ ...scanned, ...row })
    await assert.rejects(store.toggle(initial), stale)
    assert.deepEqual(changes, [[1, false]])
  }
})

test('a second version change stops the retry', async () => {
  const { store, changes, reads } = setup(scanned, true)
  await assert.rejects(store.toggle(initial), stale)
  assert.equal(reads(), 1)
  assert.deepEqual(changes, [[1, false], [2, false]])
})
