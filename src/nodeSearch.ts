import { computed, ref, shallowRef } from 'vue'
import type { Commands } from '../contracts/v1/ipc'

type SearchInput = Commands['nodes_search']['input']
type SearchPage = Commands['nodes_search']['output']

export function coverageText(page: SearchPage) {
  const c = page.coverage
  if (!c) return page.partial ? '部分目录未覆盖' : ''
  const messages = [
    c.unscanned && `未覆盖（待扫描）${c.unscanned} 个目录`,
    c.excluded && `已排除 ${c.excluded} 个目录`,
    c.scanning && `扫描中 ${c.scanning} 个目录`,
    c.incomplete && `扫描未完成 ${c.incomplete} 个目录`,
  ].filter(Boolean)
  if (page.partial && !messages.length) messages.push('部分目录未覆盖')
  if (c.conflicts) messages.push(`冲突 ${c.conflicts} 项`)
  if (c.issues) messages.push(`待处理告警 ${c.issues} 条`)
  return messages.join(' · ')
}

export function useNodeSearch(fetchPage: (input: SearchInput) => Promise<SearchPage>) {
  const page = shallowRef<SearchPage>()
  const searching = ref(false)
  const error = ref('')
  const results = computed(() => page.value?.items ?? [])
  const summary = computed(() => page.value ? coverageText(page.value) : '')
  let request: Pick<SearchInput, 'query' | 'sessionId'> | undefined
  let sequence = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  let depth = 1

  function cancel() {
    clearTimeout(timer)
    timer = undefined
    sequence++
    request = undefined
    page.value = undefined
    searching.value = false
    error.value = ''
    depth = 1
  }

  function start(sessionId: string, query: string) {
    cancel()
    if (!sessionId || !query.trim()) return
    request = { sessionId, query: query.trim() }
    refresh()
  }

  function refresh() {
    if (!request || timer !== undefined) return
    sequence++
    searching.value = true
    error.value = ''
    timer = setTimeout(() => void read(), 180)
  }

  // Rebuild the visible range together. Never publish a mix of two revisions.
  async function read(append = false) {
    if (!request || (append && (searching.value || !page.value?.nextCursor || error.value))) return
    clearTimeout(timer)
    timer = undefined
    const input = request
    const id = ++sequence
    searching.value = true
    error.value = ''
    if (append) depth++

    async function readRange(previous?: SearchPage) {
      const items = previous ? [...previous.items] : []
      let cursor = previous?.nextCursor ?? null
      let revision = previous?.revision
      for (let i = previous ? depth - 1 : 0; i < depth; i++) {
        const next = await fetchPage({ ...input, cursor, limit: 100 })
        if (sequence !== id) return
        if (revision !== undefined && revision !== next.revision) throw { code: 'CURSOR_STALE' }
        revision = next.revision
        items.push(...next.items)
        cursor = next.nextCursor
        if (!cursor || i + 1 === depth) {
          depth = i + 1
          page.value = { ...next, items }
          return
        }
      }
    }

    try {
      await readRange(append ? page.value : undefined).catch(e => {
        if (sequence !== id || e?.code !== 'CURSOR_STALE') throw e
        return readRange()
      })
    } catch (e: any) {
      if (sequence === id) error.value = e?.message || '搜索结果已变化，请刷新'
    } finally {
      if (sequence === id) searching.value = false
    }
  }

  return { page, results, searching, error, summary, start, cancel, refresh, read }
}
