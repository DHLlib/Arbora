import type { NodeView } from '../contracts/v1/ipc'

type Point = { x: number; y: number }
type Area = Point & { w: number; h: number; node: Pick<NodeView, 'nodeId' | 'parentId'> }
type TreeItem = Pick<NodeView, 'nodeId' | 'parentId'>

// Box.y is the vertical centre. Coordinates are in canvas world space.
export function inMarquee(boxes: Area[], a: Point, b: Point, base: Iterable<string> = []) {
  const left = Math.min(a.x, b.x), right = Math.max(a.x, b.x)
  const top = Math.min(a.y, b.y), bottom = Math.max(a.y, b.y)
  const ids = new Set(base)
  for (const box of boxes) {
    if (box.node.parentId && box.x < right && box.x + box.w > left &&
        box.y - box.h / 2 < bottom && box.y + box.h / 2 > top) ids.add(box.node.nodeId)
  }
  return [...ids]
}

export function extendSelection(current: string[], hit: string, siblings: TreeItem[],
  anchor: string, range: boolean, additive: boolean) {
  if (range) {
    const a = siblings.findIndex(n => n.nodeId === anchor)
    const b = siblings.findIndex(n => n.nodeId === hit)
    if (a >= 0 && b >= 0) {
      const interval = siblings.slice(Math.min(a, b), Math.max(a, b) + 1)
      return [...new Set([...(additive ? current : []), ...interval.map(n => n.nodeId)])]
    }
  }
  if (!additive) return [hit]
  return current.includes(hit) ? current.filter(id => id !== hit) : [...current, hit]
}

// Use the logical parent chain, including files that own companion directories.
export function topLevel<T extends TreeItem>(selected: T[], nodes: ReadonlyMap<string, T>): T[] {
  const ids = new Set(selected.map(node => node.nodeId))
  const resolved = new Map<string, boolean>()
  return selected.filter(node => {
    if (!node.parentId) return false
    let id: string | null = node.parentId
    const path = new Set<string>()
    let included = true
    while (id) {
      if (ids.has(id)) { included = false; break }
      if (resolved.has(id)) { included = resolved.get(id)!; break }
      const parent: T | undefined = nodes.get(id)
      if (path.has(id) || !parent) throw Error('目录结构已变化，请刷新后重新选择')
      path.add(id)
      id = parent.parentId
    }
    for (const key of path) resolved.set(key, included)
    return included
  })
}
