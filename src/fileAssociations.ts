import policy from '../contracts/v1/open-types.json' with { type: 'json' }

export type FileType = keyof typeof policy.allow
const byExtension = new Map<string, FileType>()
for (const type of Object.keys(policy.allow) as FileType[]) {
  for (const ext of policy.allow[type]) byExtension.set(ext, type)
}
const blockedInner = new Set(policy.blockedInner)

// Match the native basename check. Only ASCII letters fold in extensions.
function fold(value: string) {
  return value.replace(/[A-Z]/g, c => c.toLowerCase())
}

/** For generic file nodes only. Pass NodeView.name, including the extension. */
export function fileType(name: string): FileType | undefined {
  if (/[:/\\\p{Cc}\u061c\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/u.test(name)) return
  const dot = name.lastIndexOf('.')
  if (dot < 1) return
  const stem = name.slice(0, dot)
  if (!/[^.\s]/u.test(stem)) return
  const type = byExtension.get(fold(name.slice(dot + 1)))
  if (!type || stem.split('.').slice(1).some(part => blockedInner.has(fold(part.trim())))) return
  return type
}

export function canOpenFile(name: string): boolean {
  return fileType(name) !== undefined
}
