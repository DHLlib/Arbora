// node.exe --experimental-strip-types scripts/benchmark-layout.mjs [--vue] [--reference path/to/layout.ts]
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { cpus, release } from 'node:os'
import { performance } from 'node:perf_hooks'
import { pathToFileURL } from 'node:url'
import { parseArgs } from 'node:util'
import { chooseBranch, layout } from '../src/layout.ts'

const { values } = parseArgs({ options: { reference: { type: 'string' }, vue: { type: 'boolean' } } })
const reference = values.reference && pathToFileURL(values.reference)
const oldLayout = reference && (await import(reference.href)).layout
const vue = values.vue && await import('vue')
const fingerprint = url => createHash('sha256').update(readFileSync(url)).digest('hex').slice(0, 12)
const width = 1280, height = 800 - 62 // style.scss .workspace
const warmup = 500, samples = 2000

// Same 14 px model in every mode. Node has no Canvas measureText.
function measure(name) {
  let px = 0
  for (let i = 0; i < name.length; i++) px += name.charCodeAt(i) < 128 ? 7 : 14
  return px
}

function fixture(dirs, files) {
  function node(nodeId, parentId, name, kind, childCount) {
    return { nodeId, parentId, name, title: name, titleMode: 'auto', kind, container: null,
      version: 1, state: 'ok', collapsed: childCount === null || kind === 'text',
      childCount, indexMode: 'full', scan: childCount === null ? 'unscanned' : 'complete' }
  }
  const root = node('root', null, '项目资料', 'directory', dirs || files)
  const children = { root: [] }
  let count = 0
  function addFiles(parent) {
    children[parent] = Array.from({ length: files }, () => {
      const id = String(++count).padStart(3, '0')
      return node('f' + id, parent, '文件' + id + '.txt', 'text', 0)
    })
  }
  if (!dirs) addFiles('root')
  for (let i = 1; i <= dirs; i++) {
    const id = 'd' + i
    children.root.push(node(id, 'root', '目录' + String(i).padStart(2, '0'), 'directory', files))
    if (files !== null) addFiles(id)
  }
  const tree = { root, children, count }
  return vue ? vue.reactive(tree) : tree
}

// MapCanvas.frameTree(true) with root selected, scale 1. No fit or panning.
// Count whole file boxes, not clipped labels or directory headers. Also report
// a conservative common strip clear of the floating controls at both edges.
function density(boxes) {
  const right = Math.max(...boxes.map(b => b.x + b.w + 12))
  const top = Math.min(0, ...boxes.map(b => b.y - b.h / 2))
  const bottom = Math.max(0, ...boxes.map(b => b.y + b.h / 2))
  const down = !!boxes[1].rail, root = boxes[0]
  const dx = down && root.x > 0 ? Math.max(24, width / 2 - root.x - root.w / 2) : Math.max(32, (width - right) / 2)
  const dy = down ? 90 : (height - top - bottom) / 2
  const files = boxes.filter(b => b.node.kind !== 'directory')
  const visible = margin => files.filter(b => b.x + dx >= 0 && b.x + dx + b.w <= width &&
    b.y + dy - b.h / 2 >= margin && b.y + dy + b.h / 2 <= height - margin).length
  return [visible(0), visible(62)]
}

function checkGeometry(boxes, tree) {
  const order = [tree.root, ...tree.children.root.flatMap(n => [n, ...(tree.children[n.nodeId] ?? [])])]
  assert.deepEqual(boxes.map(b => b.node.nodeId), order.map(n => n.nodeId))
  for (const [i, a] of boxes.entries()) {
    assert.ok(measure(a.node.name) <= a.w - (a.slim ? 43 : 57), 'truncated: ' + a.node.name)
    for (let j = 0; j < i; j++) {
      const b = boxes[j]
      assert.ok(a.x + a.w <= b.x || b.x + b.w <= a.x || Math.abs(a.y - b.y) >= (a.h + b.h) / 2,
        'overlap: ' + a.node.nodeId + ' / ' + b.node.nodeId)
    }
  }
}

// Replay just the non-empty branches of these two-level fixtures. Mirror
// layout's width propagation, then check every plan against the actual run.
function decisionProbe(tree, session, boxes) {
  const { mode, decisions } = session
  const { flow, columns, pitch } = decisions.get('root')
  const available = width - 64
  const budget = flow === 'horizontal' ? available - boxes[0].w - 78 : columns > 1 ? pitch - 36 : available - 32
  const inputs = [{ node: tree.root, list: tree.children.root, space: available, depth: 0, inside: false }]
  for (const node of tree.children.root) {
    const list = tree.children[node.nodeId]
    if (list?.length) inputs.push({ node, list, space: Math.max(1, budget), depth: 1, inside: columns > 1 })
  }
  const plans = new Map()
  function decide() {
    for (const { node, list, space, depth, inside } of inputs) {
      if (!plans.get(node.nodeId)) {
        plans.set(node.nodeId, chooseBranch(mode, list, space, height, depth, inside, node.childCount))
      }
    }
  }
  decide()
  assert.deepEqual(plans, decisions)
  return { plans, decide }
}

function percentiles(times) {
  if (!times.length) return ['-', '-']
  times.sort((a, b) => a - b)
  return [0.5, 0.95].map(p => (times[Math.ceil(times.length * p) - 1] * 1000).toFixed(2))
}

function benchmark(label, tree) {
  const { root, children, count } = tree
  const session = { width, height, mode: 'auto', decisions: new Map() }
  const arrange = () => layout(root, children, measure, undefined, undefined, session)
  const baseline = () => oldLayout(root, children, measure)
  const steps = ['auto', 'auto-cached', 'horizontal', 'horizontal-cached', 'auto-return', 'vertical', 'compact', 'mixed']
  const rows = []
  const first = new Map()
  for (const name of reference ? ['old', ...steps] : steps) {
    const [mode, phase] = name.split('-')
    const old = mode === 'old', cached = phase === 'cached'
    if (!old && !cached) {
      session.mode = mode
      session.decisions.clear()
    }
    const boxes = old ? baseline() : arrange()
    checkGeometry(boxes, tree)
    if (phase) assert.deepEqual(boxes, first.get(mode))
    else first.set(mode, boxes)
    const probe = old || cached ? null : decisionProbe(tree, session, boxes)
    rows.push({ name, mode, probe, visible: density(boxes), decisionTimes: [], layoutTimes: [] })
  }

  const expected = first.get('auto').length
  function run(row, record) {
    if (row.probe) {
      session.mode = row.mode
      session.decisions.clear()
    }
    const fn = row.name === 'old' ? baseline : arrange
    const start = performance.now()
    const boxes = fn()
    const elapsed = performance.now() - start
    if (record) row.layoutTimes.push(elapsed)
    assert.equal(boxes.length, expected)
  }
  const current = rows.slice(reference ? 1 : 0)
  const probes = current.filter(row => row.probe)
  for (let i = -warmup; i < samples; i++) {
    // Alternate old/new and new/old on exactly the same data. Keep switches
    // in user order and only reuse the previous plans on the cached pass.
    if (reference && i % 2 === 0) run(rows[0], i >= 0)
    run(current[0], i >= 0)
    if (reference && i % 2 !== 0) run(rows[0], i >= 0)
    for (let j = 1; j < current.length; j++) run(current[j], i >= 0)
    // Rotate the first probe so one mode doesn't always follow the full layouts.
    for (let j = 0; j < probes.length; j++) {
      const row = probes[(i + warmup + j) % probes.length]
      const { plans, decide } = row.probe
      plans.clear()
      const start = performance.now()
      decide()
      const elapsed = performance.now() - start
      if (i >= 0) row.decisionTimes.push(elapsed)
    }
  }
  for (const row of rows) {
    console.log([label, row.name, count, ...row.visible, row.probe?.plans.size ?? 0,
      ...percentiles(row.decisionTimes), ...percentiles(row.layoutTimes)].join('\t'))
  }
}

console.log('#', process.version, process.platform, release(), process.arch, cpus()[0].model,
  vue ? 'Vue ' + vue.version : 'plain', 'layout', fingerprint(new URL('../src/layout.ts', import.meta.url)),
  'reference', reference ? fingerprint(reference) : 'none')
console.log('# 1280x800 window, 1280x738 canvas, 100%, 14px model (ASCII 7px), safe inset 62px top/bottom')
console.log('# warmup', warmup, 'samples', samples, 'per row; microseconds; decision includes plan map; layout includes decision')
console.log('case\tmode\tfiles\twhole\tsafe\tplans\tdecP50\tdecP95\tlayP50\tlayP95')
for (const [label, dirs, files] of [
  ['6x7', 6, 7], ['18x2', 18, 2], ['1x42', 1, 42], ['100f', 0, 100], ['100d', 100, null],
]) benchmark(label, fixture(dirs, files))
