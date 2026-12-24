import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { NodeView, Plan, SearchResult, Source } from '../contracts/v1/ipc.ts'
import { coverageText, useNodeSearch } from '../src/nodeSearch.ts'
import { importChange, importFailure, importTarget, plannedFolder, uniqueSources } from '../src/importFlow.ts'

function page(revision: number, start: number, length: number, nextCursor: string | null = null) {
  return {
    revision, partial: false, nextCursor,
    items: Array.from({ length }, (_, i) => ({
      nodeId: String(start + i), relativePath: `folder-${revision}/${start + i}.txt`,
    } as SearchResult)),
  }
}

test('search keeps the first page, ignores duplicate loads, and restores depth after refresh', async () => {
  const cursors: (string | null)[] = []
  let revision = 1
  const search = useNodeSearch(async input => {
    assert.equal(input.query, 'file')
    assert.equal(input.limit, 100)
    cursors.push(input.cursor)
    return input.cursor ? page(revision, 100, 15) : page(revision, 0, 100, 'opaque-' + revision)
  })
  search.start('session', ' file ')
  await search.read()
  const first = search.results.value[0]
  const loading = search.read(true)
  assert.equal(search.results.value.length, 100)
  await Promise.all([loading, search.read(true)])
  assert.equal(search.results.value.length, 115)
  assert.equal(search.results.value[0], first)
  await search.read(true)
  revision++
  search.refresh()
  await search.read()
  assert.deepEqual(cursors, [null, 'opaque-1', null, 'opaque-2'])
  assert.equal(search.results.value.length, 115)
  assert.ok(search.results.value.every(row => row.relativePath.startsWith('folder-2/')))
  assert.equal(search.page.value?.nextCursor, null)
})

test('stale cursor or mismatched revision restarts at page one without mixing snapshots', async () => {
  for (const stale of [true, false]) {
    let calls = 0
    const search = useNodeSearch(async ({cursor}) => {
      if (++calls === 1) return page(1, 0, 100, 'old')
      if (cursor === 'old' && stale) throw {code:'CURSOR_STALE'}
      return !cursor ? page(2, 1, 100, 'new') : page(2, 101, 3)
    })
    search.start('s', 'txt')
    await search.read()
    await search.read(true)
    assert.equal(calls, 4)
    assert.deepEqual(search.results.value, page(2, 1, 103).items)
  }
})

test('cursor retry is bounded and an explicit refresh can shrink the range', async () => {
  let calls = 0
  let stale = true
  const search = useNodeSearch(async () => {
    calls++
    if (!stale) return page(3, 0, 7)
    if (calls === 1) return page(1, 0, 100, 'more')
    throw {code:'CURSOR_STALE', message:'changed'}
  })
  search.start('s', 'txt')
  await search.read()
  await search.read(true)
  assert.equal(calls, 3)
  assert.equal(search.error.value, 'changed')
  stale = false
  await search.read()
  assert.equal(search.error.value, '')
  assert.equal(search.results.value.length, 7)
})

test('changing query or cancelling discards old responses, errors and pending refreshes', async () => {
  const search = useNodeSearch(async ({query}) => {
    if (query === 'old') throw Error('old failure')
    return page(1, 0, 2)
  })
  search.start('s', 'old')
  const old = search.read()
  search.start('s', 'new')
  await old
  assert.equal(search.error.value, '')
  assert.equal(search.searching.value, true)
  const pending = search.read()
  search.cancel()
  await pending
  search.refresh()
  assert.equal(search.searching.value, false)
  assert.equal(search.page.value, undefined)
  assert.deepEqual(search.results.value, [])
})

test('coverage, conflicts and active alerts are independent of pagination', () => {
  const result = page(1, 0, 0)
  const coverage = { unscanned:0, scanning:0, incomplete:0, excluded:0, conflicts:5, issues:6 }
  assert.equal(coverageText({...result, coverage}), '冲突 5 项 · 待处理告警 6 条')
  assert.match(coverageText({...result, partial:true}), /未覆盖/)
  const summary = coverageText({...result, partial:true, coverage:{
    ...coverage, unscanned:1, scanning:2, incomplete:3, excluded:4,
  }})
  assert.match(summary, /待扫描）1/)
  assert.match(summary, /扫描中 2/)
  assert.match(summary, /扫描未完成 3/)
  assert.match(summary, /已排除 4/)
})

const root = {nodeId:'root', name:'project', kind:'directory', state:'ok', parentId:null} as NodeView
const file = {...root, nodeId:'file', kind:'text', name:'parent.txt', parentId:'root'} as NodeView
const source: Source = {
  sourceId:'token', name:'docs', displayPath:'D:/docs', kind:'directory',
  expiresAt:new Date(Date.now() + 600000).toISOString(),
}

test('import uses actual companion names and rejects missing, abnormal or excluded targets', () => {
  const sub = {...root, nodeId:'child', name:'sub', parentId:'file'}
  const children = {root:[{...file, container:'notes'}], file:[sub]}
  const target = importTarget('child', root, children)
  assert.equal(target.folder, 'notes/sub')
  assert.equal(plannedFolder(target, {op:'import', to:'notes/sub/docs'} as Plan), 'notes/sub')
  assert.throws(() => plannedFolder(target, {op:'import', to:'other/sub/docs'} as Plan), /位置/)
  assert.throws(() => importTarget('missing', root, children), /不可见/)
  assert.throws(() => importTarget('file', root, {root:[{...file, state:'conflict'}]}), /异常/)
  assert.throws(() => importTarget('file', root, {root:[{...file, indexMode:'entryOnly'}]}), /仅登记/)
  const fresh = importTarget('file', root, {root:[file]})
  const folder = 'parent.txt (2).files'
  assert.equal(plannedFolder(fresh, {op:'import', companionTo:folder, to:folder+'/docs'} as Plan), folder)
  assert.throws(() => plannedFolder(fresh, {op:'import', to:'docs'} as Plan))
})

test('both entry points can replan a conflict with the same source, target and index mode', () => {
  const target = importTarget('root', root, {})
  const change = importChange(target, source, 'lazy', 'fail')
  assert.deepEqual(importChange(target, source, 'lazy', 'keepBoth'), {...change, conflict:'keepBoth'})
  assert.throws(() => importChange(target, {...source, expiresAt:'2000-01-01'}, 'full', 'fail'), /已过期/)
  assert.deepEqual(uniqueSources([source, {...source, sourceId:'dup'}, {...source, displayPath:'alias'}]), [source])
  for (const submitted of [true, false]) {
    assert.equal(importFailure({code:'NAME_CONFLICT'}, submitted).kind, 'conflict')
    assert.equal(importFailure({code:'SOURCE_EXPIRED'}, submitted).kind, 'expired')
  }
  assert.equal(importFailure({code:'STALE_PLAN'}, true).kind, 'retry')
  assert.equal(importFailure({code:'REPAIR_REQUIRED'}, true).kind, 'uncertain')
  assert.equal(importFailure(Error('lost acknowledgement'), true).kind, 'uncertain')
})
