import test from 'node:test'
import assert from 'node:assert/strict'
import type { NodeView } from '../contracts/v1/ipc.ts'
import { chooseBranch, frameX, layout, placeholderId, type Box, type LayoutMode, type LayoutSession } from '../src/layout.ts'

type Tree = Record<string, NodeView[]>
const modes: LayoutMode[] = ['auto', 'horizontal', 'vertical', 'compact', 'mixed']
const session = (mode: LayoutMode, width = 1280, height = 800): LayoutSession =>
  ({ mode, width, height, decisions: new Map() })
const measure = (name: string) => name.length * 7
const ids = (boxes: Box[]) => boxes.map(b => b.node.nodeId)
const top = (b: Box) => b.y - b.h / 2
const bottom = (b: Box) => b.y + b.h / 2
const center = (b: Box) => b.x + b.w / 2

function assertTopRow(parent: Box, row: Box[]) {
  assert.ok(row.length)
  assert.equal(center(parent), (center(row[0]) + center(row.at(-1)!)) / 2)
  for (const [i, child] of row.entries()) {
    assert.equal(child.rail, 'top')
    assert.equal(child.previous, undefined)
    assert.equal(child.slim, false)
    assert.equal(child.node.parentId, parent.node.nodeId)
    assert.equal(top(child), top(row[0]))
    assert.ok(top(child) > bottom(parent))
    if (i) assert.ok(child.x > row[i - 1].x + row[i - 1].w + 12)
  }
}

function assertIndented(parent: Box, rows: Box[]) {
  assert.ok(rows.length)
  assert.ok(rows[0].x > parent.x)
  for (const [i, child] of rows.entries()) {
    assert.equal(child.node.parentId, parent.node.nodeId)
    assert.equal(child.rail, i ? 'continue' : 'indent')
    assert.equal(child.previous, rows[i - 1]?.node.nodeId)
    assert.equal(child.x, rows[0].x)
    assert.ok(top(child) > bottom(i ? rows[i - 1] : parent))
  }
}

function folder(nodeId: string, parentId: string | null, childCount: number | null): NodeView {
  return {
    nodeId, parentId, name: nodeId, title: nodeId, kind: 'directory', titleMode: 'auto',
    collapsed: false, childCount, scan: childCount === null ? 'unscanned' : 'complete',
    container: null, version: 1, state: 'ok', indexMode: 'full',
  }
}

function files(parent: string, count: number): NodeView[] {
  return Array.from({ length: count }, (_, i) => ({
    ...folder(`${parent}-${count - i}.txt`, parent, 0), kind: 'text',
  }))
}

function sample(branches: number, perBranch: number) {
  const root = folder('root', null, branches)
  const tree: Tree = { root: [] }
  for (let i = branches; i > 0; i--) {
    const dir = folder('d' + i, 'root', perBranch)
    tree.root.push(dir)
    tree[dir.nodeId] = files(dir.nodeId, perBranch)
  }
  return { root, tree }
}

function assertSeparate(boxes: Box[]) {
  for (const [i, a] of boxes.entries()) {
    assert.ok([a.x, a.y, a.w, a.h].every(Number.isFinite) && a.w > 0 && a.h > 0, a.node.nodeId)
    for (let j = 0; j < i; j++) {
      const b = boxes[j]
      assert.ok(a.x + a.w <= b.x || b.x + b.w <= a.x || bottom(a) <= top(b) || bottom(b) <= top(a),
        `${a.node.nodeId} overlaps ${b.node.nodeId}`)
    }
  }
}

test('auto distinguishes unknown from empty branches and uses a known total beyond the loaded page', () => {
  const branches = [folder('large', 'root', 42), folder('pending', 'root', null)]
  const choose = (total: number | null) => chooseBranch('auto', branches, 1280, 800, 0, false, total)
  assert.equal(choose(null).flow, 'horizontal')
  assert.equal(choose(18).flow, 'vertical')
  assert.equal(branches[1].childCount, null)
  branches[1] = folder('empty', 'root', 0)
  assert.equal(choose(2).flow, 'vertical')
})

test('auto samples at most one page and falls back when the page or viewport is missing', () => {
  const page = files('root', 100)
  Object.defineProperty(page, 100, { get() { assert.fail('read beyond first page') } })
  const choose = (width: number, height: number) => chooseBranch('auto', page, width, height, 0, false, null)
  assert.equal(choose(1280, 800).flow, 'compact')
  assert.equal(choose(0, 800).flow, 'horizontal')
  assert.equal(choose(1280, 0).flow, 'horizontal')
  assert.equal(chooseBranch('auto', [], 1280, 800, 0, false, 42).flow, 'horizontal')
  const few = files('root', 7)
  assert.equal(chooseBranch('auto', few, 1280, 800, 0, false, null).flow, 'horizontal')
  assert.equal(chooseBranch('auto', few, 1280, 360, 0, false, null).flow, 'compact')
})

test('first decisions survive scans, paging and reopening a branch until re-evaluation', () => {
  const state = session('auto')
  const root = folder('root', null, null)
  const dir = { ...folder('dir', 'root', null), collapsed: true }
  const allFiles = files('dir', 120)
  const tree: Tree = { root: [dir], dir: allFiles.slice(0, 2) }
  const draw = () => layout(root, tree, measure, undefined, undefined, state)
  layout(root, {}, measure, { parentId: 'root', height: 60 }, undefined, state)
  assert.equal(state.decisions.size, 0)
  assert.deepEqual(ids(draw()), ['root', 'dir'])
  assert.deepEqual([...state.decisions.keys()], ['root'])
  assert.equal(state.decisions.get('root')?.flow, 'horizontal')

  root.childCount = 6
  tree.root.push(...sample(5, 0).tree.root)
  dir.collapsed = false
  dir.childCount = 120
  draw()
  assert.equal(state.decisions.get('root')?.flow, 'horizontal')
  const first = { ...state.decisions.get('dir')! }
  assert.equal(first.flow, 'compact')
  assert.ok(first.columns > 1)
  dir.collapsed = true
  draw()
  tree.dir.push(...allFiles.slice(2))
  dir.collapsed = false
  state.width = 400
  const refreshed = draw().filter(b => b.node.parentId === 'dir')
  assert.deepEqual(ids(refreshed), tree.dir.map(n => n.nodeId))
  assert.equal(new Set(refreshed.map(b => b.x)).size, first.columns)
  assert.deepEqual(state.decisions.get('dir'), first)

  state.width = 1280
  state.decisions.clear()
  draw()
  assert.equal(state.decisions.get('root')?.flow, 'vertical')
  assert.equal(state.decisions.get('dir')?.columns, 1)
})

// First frame at 100% zoom, with short names and a fixed 14px font approximation.
function visibleFiles(boxes: Box[]) {
  const down = !!boxes[1].rail
  const right = Math.max(...boxes.map(b => b.x + b.w + 12))
  const dx = frameX(boxes, 1280, right, 1)
  const dy = down ? 90 : 400 - (Math.min(...boxes.map(top)) + Math.max(...boxes.map(bottom))) / 2
  return boxes.filter(b => b.node.kind === 'text' && b.x + dx >= 0 && b.x + b.w + dx <= 1280 &&
    top(b) + dy >= 0 && bottom(b) + dy <= 800).length
}

for (const [branches, count] of [[6, 7], [18, 2], [1, 42]]) {
  test(`auto fits more complete files than horizontal at 1280 x 800 (${branches} x ${count})`, () => {
    const { root, tree } = sample(branches, count)
    const auto = session('auto')
    const boxes = layout(root, tree, measure, undefined, undefined, auto)
    const baseline = layout(root, tree, measure, undefined, undefined, session('horizontal'))
    assert.deepEqual(baseline, layout(root, tree, measure))
    assert.equal(auto.decisions.get('root')?.flow, branches === 1 ? 'horizontal' : 'vertical')
    assert.equal(auto.decisions.get('d1')?.flow, 'compact')
    assert.deepEqual(ids(boxes), ids(baseline))
    assertSeparate(boxes)
    const visible = visibleFiles(boxes), original = visibleFiles(baseline)
    assert.ok(visible > original, `auto ${visible}, horizontal ${original}`)
  })
}

for (const mode of ['vertical', 'compact'] as const) {
  test(`${mode} preserves sibling order and links each item to its own column`, () => {
    const { root, tree } = sample(18, 2)
    const state = session(mode)
    const boxes = layout(root, tree, measure, undefined, undefined, state)
    const dirs = boxes.filter(b => b.node.parentId === 'root')
    const { columns, flow } = state.decisions.get('root')!
    assert.equal(flow, mode)
    if (mode === 'vertical') {
      assert.equal(columns, dirs.length)
      assertTopRow(boxes[0], dirs)
    }
    else assert.ok(columns > 1 && columns < dirs.length)
    assert.deepEqual(ids(dirs), tree.root.map(d => d.nodeId))
    for (const [i, dir] of dirs.entries()) {
      const children = boxes.filter(b => b.node.parentId === dir.node.nodeId)
      assert.deepEqual(ids(children), tree[dir.node.nodeId].map(n => n.nodeId))
      assert.equal(dir.slim, mode === 'compact')
      assert.ok(children.every(b => b.color === dir.color))
      if (mode === 'vertical') {
        assertIndented(dir, children)
        continue
      }
      assert.ok(children.every(b => b.slim))
      assert.equal(children[0].rail, 'indent')
      assert.ok(top(children[0]) > bottom(dir) && top(children[1]) > bottom(children[0]))
      if (i < columns) {
        assert.equal(dir.rail, 'header')
        assert.ok(top(dir) > bottom(boxes[0]))
        if (i) assert.ok(dir.x > dirs[i - 1].x)
      } else {
        const prev = dirs[i - columns]
        assert.equal(dir.rail, 'continue')
        assert.equal(dir.previous, prev.node.nodeId)
        assert.equal(dir.x, prev.x)
        assert.ok(dir.y > prev.y)
      }
    }
    assertSeparate(boxes)
  })
}

test('vertical puts every loaded child of the root in its own column, even on a narrow canvas and after paging', () => {
  const { root, tree } = sample(104, 0)
  const all = tree.root
  const state = session('vertical', 360, 640)
  for (const count of [1, 4, 7, 100, 104, 5]) {
    tree.root = all.slice(0, count)
    const boxes = layout(root, tree, measure, undefined, undefined, state)
    const dirs = boxes.slice(1)
    assert.equal(state.decisions.get('root')?.columns, count)
    assert.deepEqual(ids(dirs), tree.root.map(n => n.nodeId))
    assert.ok(dirs.every((d, i) => d.y === dirs[0].y && !d.previous && (!i || d.x > dirs[i - 1].x)))
    assertSeparate(boxes)
    assert.deepEqual(boxes, layout(root, tree, measure, undefined, undefined, session('vertical', 2400)))
  }
})

test('vertical fits six short columns of third-level files across 1280px without wrapping', () => {
  const { root, tree } = sample(6, 7)
  const state = session('vertical')
  const boxes = layout(root, tree, measure, undefined, undefined, state)
  const dirs = boxes.filter(b => b.node.parentId === 'root')
  assert.equal(visibleFiles(boxes), 42)
  assert.equal(new Set(dirs.map(b => b.x)).size, 6)
  assert.equal(new Set(dirs.map(b => b.y)).size, 1)
  for (const b of boxes) {
    assert.ok(measure(b.node.name) <= b.w - (b.slim ? 43 : 57))
    assert.ok(b.x + b.w + 12 <= state.width - 24)
  }
  assertSeparate(boxes)
})

test('vertical grows just the column with the wide name and keeps the next connector clear', () => {
  const { root, tree } = sample(4, 0)
  const state = session('vertical')
  const draw = () => layout(root, tree, measure, undefined, undefined, state)
  const initial = draw()
  const [, first, second, third, fourth] = initial
  assert.ok(second.x - first.x < 160)
  second.node.name = 'Project reference documentation'
  const [, short, wide, next, last] = draw()
  assert.ok(wide.w > second.w && wide.w >= measure(wide.node.name) + 57)
  assert.equal(short.x, first.x)
  assert.equal(wide.x, second.x)
  assert.equal(last.x - next.x, fourth.x - third.x)
  assert.ok(next.x - 16 > wide.x + wide.w + 12)

  tree.d3 = files('d3', 1)
  tree.d3[0].name = 'a'.repeat(60) + '.txt'
  const boxes = draw()
  const file = boxes.find(b => b.node.parentId === 'd3')!
  const neighbor = boxes.find(b => b.node.nodeId === 'd2')!
  assert.ok(neighbor.x - 16 > file.x + file.w + 12)
  assertSeparate(boxes)
  second.node.collapsed = true
  assert.equal(draw().find(b => b.node.nodeId === 'd2')!.x, next.x)
})

test('vertical places interleaved files and directories by depth, including files with children', () => {
  const { root, tree } = sample(2, 0)
  tree.root[0] = { ...tree.root[0], kind: 'text', name: '发布计划.md', container: '发布计划' }
  const dirs = ['a', 'b', 'c', 'd'].map(id => folder(id, 'd2', 0))
  const [a, b, c, d] = dirs
  const [first, second] = files('d2', 2)
  tree.d2 = [first, a, second, b, c, d]
  tree.root[0].childCount = tree.d2.length
  first.container = '评审'
  first.childCount = 2
  tree[first.nodeId] = [files(first.nodeId, 1)[0], folder('screens', first.nodeId, 0)]
  tree.a = files('a', 8)
  a.childCount = tree.a.length
  const state = session('vertical', 360)
  const boxes = layout(root, tree, measure, undefined, undefined, state)
  const siblings = boxes.filter(b => b.node.parentId === 'd2')
  assert.deepEqual(ids(siblings), tree.d2.map(n => n.nodeId))
  assert.equal(state.decisions.get('d2')?.columns, 1)
  assertTopRow(boxes[0], boxes.filter(b => b.node.parentId === 'root'))
  assertIndented(boxes[1], siblings)
  const [note, screens] = boxes.filter(b => b.node.parentId === first.nodeId)
  assert.equal(note.rail, 'indent')
  assert.equal(screens.previous, note.node.nodeId)
  assert.equal(note.x, screens.x)
  assert.equal(note.h, screens.h)
  assert.ok(top(screens) > bottom(note))
  assert.equal(new Set(boxes.filter(b => b.node.parentId === 'a').map(b => b.x)).size, 1)
  assertSeparate(boxes)

  // Changing the icons or the companion directory must not move any branch.
  const geometry = (items: Box[]) => items.map(({ node, ...box }) => ({ id: node.nodeId, ...box }))
  for (const row of Object.values(tree)) {
    for (const node of row) {
      node.kind = node.kind === 'directory' ? 'text' : 'directory'
      node.container = node.kind === 'text' && node.childCount ? 'notes' : null
    }
  }
  assert.deepEqual(geometry(layout(root, tree, measure, undefined, undefined, state)), geometry(boxes))
})

test('vertical centres the only child of the root and indents its child even with an open card', () => {
  const { root, tree } = sample(1, 1)
  tree.root[0].name = 'A very long second level name'
  for (const nodeId of ['root', 'd1', tree.d1[0].nodeId]) {
    const expanded = { nodeId, width: 368, height: 248 }
    const boxes = layout(root, tree, measure, undefined, expanded, session('vertical'))
    assertTopRow(boxes[0], [boxes[1]])
    assertIndented(boxes[1], [boxes[2]])
    assertSeparate(boxes)
  }
})

test('vertical keeps the root visible on a long row and both ends visible when the tree fits', () => {
  const { root, tree } = sample(16, 0)
  tree.d1 = files('d1', 1)
  tree.d1[0].name = 'long-name-'.repeat(8)
  tree.root[1].childCount = tree.d1.length
  const boxes = layout(root, tree, measure, undefined, undefined, session('vertical'))
  const right = Math.max(...boxes.map(b => b.x + b.w + 12))
  for (const scale of [0.5, 1, 1.5]) {
    const dx = frameX(boxes, 360, right, scale)
    assert.equal(center(boxes[0]) * scale + dx, 180)
    const width = right * scale + 64
    const fitted = frameX(boxes, width, right, scale)
    assert.ok(fitted >= 24 && fitted + right * scale <= width - 24)
  }
})

test('vertical counts the project root as level one and stacks all .git children at level three', () => {
  const root = folder('project', null, 3)
  const tree = {
    project: [folder('.git', 'project', 4), folder('src', 'project', 0), files('project', 1)[0]],
    '.git': ['logs', 'objects', 'refs'].map(id => folder(id, '.git', 0)).concat(files('.git', 1)),
  }
  const state = session('vertical', 1920)
  const boxes = layout(root, tree, measure, undefined, undefined, state)
  const row = boxes.filter(b => b.node.parentId === 'project')
  const contents = boxes.filter(b => b.node.parentId === '.git')
  assertTopRow(boxes[0], row)
  assertIndented(row[0], contents)
  assert.equal(state.decisions.get('project')?.columns, 3)
  assert.equal(state.decisions.get('.git')?.columns, 1)
  assert.ok(contents.every(b => b.x + b.w + 12 < row[1].x))
  assertSeparate(boxes)
})

test('vertical indents every level after the second without adding more columns', () => {
  const { root, tree } = sample(2, 0)
  tree.root[0].childCount = 2
  tree.d2 = [folder('a', 'd2', 1), folder('b', 'd2', 0)]
  tree.a = [folder('c', 'a', 2)]
  tree.c = [folder('e', 'c', 0), folder('f', 'c', 0)]
  const state = session('vertical', 360)
  const draw = () => layout(root, tree, measure, undefined, undefined, state)
  const before = draw()
  const added = Array.from({ length: 20 }, (_, i) => folder('g' + i, 'a', 0))
  tree.a.push(files('a', 1)[0], ...added)
  tree.d2[0].childCount = tree.a.length
  const boxes = draw()
  const get = (id: string) => boxes.find(b => b.node.nodeId === id)!
  assertTopRow(boxes[0], [get('d2'), get('d1')])
  assert.equal(get('d1').x, before.find(b => b.node.nodeId === 'd1')!.x)
  for (const id of ['d2', 'a', 'c']) {
    const rows = boxes.filter(b => b.node.parentId === id)
    assert.equal(state.decisions.get(id)?.columns, 1)
    assert.deepEqual(ids(rows), tree[id].map(n => n.nodeId))
    assertIndented(get(id), rows)
  }
  assert.ok(top(get(tree.a[1].nodeId)) > bottom(get('f')))
  assert.ok(top(get('b')) > bottom(get(added.at(-1)!.nodeId)))
  assertSeparate(boxes)
  const draft = layout(root, tree, measure, { parentId: 'a', kind: 'directory', height: 60, width: 318 }, undefined, state)
  assert.equal(draft.find(b => b.node.nodeId === placeholderId)!.x, get('c').x)
  assertSeparate(draft)
})

test('all draft types add a column at the same depth in vertical mode', () => {
  const { root, tree } = sample(4, 0)
  const state = session('vertical')
  const draw = (kind?: NodeView['kind']) => layout(root, tree, measure,
    kind && { parentId: 'root', kind, width: 318, height: 60 }, undefined, state)
  const original = draw()
  for (const kind of ['directory', 'text'] as const) {
    const boxes = draw(kind)
    assert.equal(new Set(boxes.slice(1).map(b => b.x)).size, 5)
    assertTopRow(boxes[0], boxes.slice(1))
    assertSeparate(boxes)
  }
  assert.deepEqual(draw(), original)
})

test('compact wraps files in their original order and fits fewer columns for long names', () => {
  const root = folder('root', null, 42)
  const rows = files('root', 42)
  const expected = rows.map(n => n.nodeId)
  function checkGrid(items: NodeView[]) {
    const state = session('compact')
    const boxes = layout(root, { root: items }, measure, undefined, undefined, state)
    const cells = boxes.slice(1)
    assertSeparate(boxes)
    assert.deepEqual(ids(cells), expected)
    assert.deepEqual(ids([...cells].sort((a, b) => a.y - b.y || a.x - b.x)), expected)
    const columns = new Set(cells.map(b => b.x)).size
    assert.ok(columns > 1)
    assert.equal(columns, state.decisions.get('root')?.columns)
    assert.ok(cells.every(b => b.slim && b.x + b.w <= state.width))
    return columns
  }
  const short = checkGrid(rows)
  const long = checkGrid(rows.map(n => ({ ...n, name: '项目资料'.repeat(12) + n.name })))
  assert.ok(long < short)
})

test('mixed combines headers, rightward branches and compact files under a companion owner', () => {
  const { root, tree } = sample(2, 2)
  const owner = { ...files('d2', 1)[0], container: 'notes', childCount: 12 }
  tree.d2 = [owner, tree.d2[0]]
  tree[owner.nodeId] = files(owner.nodeId, 12)
  const state = session('mixed')
  const boxes = layout(root, tree, measure, undefined, undefined, state)
  const [, dir, note] = boxes
  assert.equal(dir.rail, 'header')
  assert.equal(note.node.nodeId, owner.nodeId)
  assert.ok(note.x > dir.x + dir.w)
  assert.equal(note.rail, undefined)
  const leaves = boxes.filter(b => b.node.parentId === owner.nodeId)
  assert.deepEqual(ids(leaves), tree[owner.nodeId].map(n => n.nodeId))
  assert.ok(leaves.every(b => b.slim && b.x === leaves[0].x && top(b) > bottom(note)))
  assert.equal(state.decisions.get('d1')?.flow, 'compact')
  assertSeparate(boxes)
})

for (const mode of modes) {
  test(`${mode} reserves full draft and card bounds without reordering long, uneven branches`, () => {
    const { root, tree } = sample(6, 1)
    tree.root[0].childCount = 15
    tree.d6 = files('d6', 15)
    tree.d6[0].name = '长文件名'.repeat(30) + '.txt'
    const state = session(mode)
    const expected = ['root', ...tree.root.flatMap(d => [d.nodeId, ...tree[d.nodeId].map(n => n.nodeId)])]
    const original = layout(root, tree, measure, undefined, undefined, state)
    for (const zoom of [.25, 1, 2.4]) {
      const size = { width: 368 / zoom, height: 248 / zoom }
      const boxes = layout(root, tree, measure, { parentId: 'd6', ...size }, { nodeId: 'd5', ...size }, state)
      assert.deepEqual(ids(boxes).filter(id => id !== placeholderId), expected)
      const draft = boxes.find(b => b.node.nodeId === placeholderId)!
      assert.equal(draft.node.parentId, 'd6')
      assert.equal(draft.node.name, '')
      for (const b of [draft, boxes.find(b => b.node.nodeId === 'd5')!]) {
        assert.equal(b.w, size.width)
        assert.equal(b.h, size.height)
      }
      assertSeparate(boxes)
    }
    assert.deepEqual(layout(root, tree, measure, undefined, undefined, state), original)
  })
}

test('a narrow window keeps a crowded file list in order, with one column per file in vertical mode', () => {
  const root = folder('root', null, 42)
  const tree = { root: files('root', 42) }
  for (const mode of modes) {
    const state = session(mode, 360, 640)
    const boxes = layout(root, tree, measure, undefined, undefined, state)
    const rows = boxes.slice(1)
    assert.equal(state.decisions.get('root')?.columns, mode === 'vertical' ? 42 : 1)
    assert.deepEqual(ids(rows), tree.root.map(n => n.nodeId))
    if (mode === 'vertical') {
      assertTopRow(boxes[0], rows)
      assertSeparate(boxes)
      continue
    }
    assert.ok(rows.every((b, i) => b.x === rows[0].x && (!i || top(b) > bottom(rows[i - 1]))))
    if (mode === 'horizontal') assert.ok(rows[0].x > boxes[0].x + boxes[0].w)
    else assert.equal(rows[0].rail, 'indent')
    assertSeparate(boxes)
  }
})

test('deep horizontal and indented paths resolve iteratively even with a back edge', () => {
  const depth = 12000
  const root = folder('0', null, 1)
  const tree: Tree = {}
  for (let i = 0; i < depth; i++) tree[i] = [folder(String(i + 1), String(i), 1)]
  tree[depth] = [root]
  for (const mode of ['auto', 'vertical'] as const) {
    const boxes = layout(root, tree, measure, undefined, undefined, session(mode))
    assert.equal(boxes.length, depth + 1)
    for (let i = 1; i <= depth; i++) {
      const parent = boxes[i - 1], child = boxes[i]
      assert.equal(child.node.nodeId, String(i))
      assert.ok(Number.isFinite(child.x) && Number.isFinite(child.y))
      if (mode === 'auto') assert.ok(child.x > parent.x + parent.w)
      else assert.ok(top(child) > bottom(parent))
    }
  }
})
