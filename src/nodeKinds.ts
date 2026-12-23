import { FileSpreadsheet, FileText, Folder, Link2, Presentation } from 'lucide-vue-next'
import type { Draft } from '../contracts/v1/ipc'

export const kinds = [
  { id: 'directory', name: '文件夹', ext: '', icon: Folder },
  { id: 'text', name: '文本', ext: '.txt', icon: FileText },
  { id: 'docx', name: 'Word', ext: '.docx', icon: FileText },
  { id: 'xlsx', name: 'Excel', ext: '.xlsx', icon: FileSpreadsheet },
  { id: 'pptx', name: 'PPT', ext: '.pptx', icon: Presentation },
  { id: 'url', name: '网址', ext: '.url', icon: Link2 },
] as const satisfies ReadonlyArray<{id: Draft['kind']; name: string; ext: string; icon: typeof Folder}>
