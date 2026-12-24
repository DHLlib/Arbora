import type { Draft, IndexMode, Source } from '../contracts/v1/ipc'

export type Point = { x: number; y: number }
export type StagedSource = Point & { id: string; type: 'source'; source: Source; mode: IndexMode }
export const textFormats = ['txt', 'md', 'csv', 'json'] as const
export type TextFormat = typeof textFormats[number]
export type TextDraft = Point & {id: string; type: 'draft'; kind: 'text'; title: string; text: string; format?: TextFormat}
export function isTextFormat(value: unknown): value is TextFormat {
  return textFormats.some(format => format === value)
}
export function textDraftStem(title: string, format: TextFormat = 'txt'): string {
  const name = title.trim(), suffix = '.' + format
  return name.toLowerCase().endsWith(suffix) ? name.slice(0, -suffix.length).trimEnd() : name
}
export type StagedDraft = TextDraft | (Point & { id: string; type: 'draft'; kind: Exclude<Draft['kind'],'text'> })
export type Card = StagedSource | StagedDraft
export function isTextDraft(card: Card): card is TextDraft {
  return card.type === 'draft' && card.kind === 'text'
}
const defaultDraftTitles: Record<Draft['kind'], string> = {
  directory: '新建文件夹',
  text: '未命名文本',
  docx: '新建 Word 文档',
  xlsx: '新建 Excel 表格',
  pptx: '新建 PPT 演示文稿',
  url: '新建网址',
}
export function defaultDraftTitle(kind: Draft['kind']): string {
  return defaultDraftTitles[kind]
}
export function httpUrl(value: string): string | undefined {
  const url = value.trim()
  if (!/^https?:\/\//i.test(url) || /[\u0000-\u001f\u007f]/.test(url)) return
  if (new TextEncoder().encode(url).length > 8192) return
  try {
    const parsed = new URL(url)
    if ((parsed.protocol !== 'http:' && parsed.protocol !== 'https:') || !parsed.hostname) return
    return url
  } catch {
    return
  }
}
export function restoreTextDrafts(raw: string | null): TextDraft[] {
  if (!raw) return []
  const data = JSON.parse(raw)
  if (!Array.isArray(data)) throw Error('无法读取暂存文本')
  const seen = new Set<string>()
  return data.map(d => {
    if (!d || !isTextDraft(d) || typeof d.id !== 'string' || !d.id || seen.has(d.id)
      || typeof d.title !== 'string' || typeof d.text !== 'string'
      || (d.format !== undefined && !isTextFormat(d.format))
      || !Number.isFinite(d.x) || !Number.isFinite(d.y)) throw Error('暂存文本格式异常')
    seen.add(d.id)
    const draft: TextDraft = { id: d.id, type: 'draft', kind: 'text', title: d.title, text: d.text, x: d.x, y: d.y }
    if (d.format !== undefined) draft.format = d.format
    return draft
  })
}
export const cardWidth = 216
export const cardHeight = 60

// Cards stay readable at every zoom level. Lay out a batch in viewport
// pixels, then store the centers in map coordinates for pan and zoom.
export function placeCards(
  anchor: Point, width: number, height: number, count: number,
  staged: Point[], nodes: (Point & { w: number; h: number })[],
): Point[] {
  const dx = cardWidth + 22, dy = cardHeight + 12
  const left = dx / 2 + 6, top = 70 + cardHeight / 2
  const right = Math.max(left, width - left), bottom = Math.max(top, height - top)
  const x = Math.min(right, Math.max(left, anchor.x))
  const y = Math.min(bottom, Math.max(top, anchor.y))
  const slots: Point[] = []
  for (let col = Math.ceil((left - x) / dx); x + col * dx <= right; col++) {
    for (let row = Math.ceil((top - y) / dy); y + row * dy <= bottom; row++) {
      slots.push({ x: x + col * dx, y: y + row * dy })
    }
  }
  const distance = (p: Point) => Math.hypot(p.x - x, p.y - y)
  slots.sort((a,b) => distance(a) - distance(b))
  const free: Point[] = [], fallback: Point[] = []
  const occupied = (p: Point) => staged.some(c => Math.abs(c.x-p.x)<dx-1 && Math.abs(c.y-p.y)<dy-1)
  const visible = nodes.filter(n => n.x+n.w>=0 && n.x<=width && n.y+n.h/2>=0 && n.y-n.h/2<=height)
  for (const p of slots) {
    if (occupied(p)) continue
    const coversNode = visible.some(n => p.x+dx/2>=n.x && p.x-dx/2<=n.x+n.w+10 && Math.abs(p.y-n.y)<(dy+n.h)/2)
    if (coversNode) fallback.push(p)
    else free.push(p)
    if (free.length===count) return free
  }
  const result = free.concat(fallback).slice(0,count)
  // Overflow continues below the viewport and can be reached by panning
  // or via the "暂存" locator. Never pile several files on one target.
  for (let cy = bottom+dy; result.length<count; cy+=dy) {
    const p = {x,y:cy}
    if (!occupied(p)) result.push(p)
  }
  return result
}
