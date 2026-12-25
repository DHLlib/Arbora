import assert from 'node:assert/strict'
import {test} from 'node:test'
import policy from '../contracts/v1/open-types.json' with {type: 'json'}
import {canOpenFile, fileType} from '../src/fileAssociations.ts'

test('common formats have a card type and open regardless of case', () => {
  for (const [name, type] of [
    ['照片.HEIC', 'image'], ['扫描件.tIfF', 'image'], ['图片.JPG', 'image'],
    ['录屏.Mp4', 'video'], ['电影.mkv', 'video'], ['录音.M4A', 'audio'], ['音乐.flac', 'audio'],
    ['备份.tar.GZ', 'archive'], ['资料.7Z', 'archive'], ['资料.Zip', 'archive'],
    ['会议记录.v2.PdF', 'pdf'], ['合同.doc', 'document'], ['资料.odt', 'document'],
    ['表格.CSV', 'spreadsheet'], ['工作簿.XLSX', 'spreadsheet'], ['演示.ppt', 'presentation'],
    ['说明.md', 'text'], ['读物.epub', 'ebook'],
  ]) {
    assert.equal(fileType(name), type, name)
    assert.equal(canOpenFile(name), true, name)
  }
})

test('unknown files, executable content and disguised names are reveal-only', () => {
  for (const name of [
    '', 'README', '.pdf', '..zip', ' .PDF', '文件.未知', 'x.xyz', 'x.constructor',
    '链接.URL', '链接.webloc', 'x.SVG', 'x.html', 'x.xlsm', 'x.docm', 'x.ps1', 'x.js', 'x.sh', 'x.mts',
    '程序.EXE', '图片.jpg.LnK', '通知.pdf.cmd', '报告.ps1.PDF', '视频.bAt .v2.MOV',
    '附件.vbs.zip', '附件.EXE.PdF', '伪装\u202efdp.pdf', '图\u200b.png', 'a\nb.pdf',
    'program.exe:stream.pdf', '文件.pdf ', '文件.pdf.', '文件.pdf\n', 'a/b.pdf', 'a\\b.pdf',
  ]) {
    assert.equal(canOpenFile(name), false, name)
    assert.equal(fileType(name), undefined, name)
  }
})

test('shared extensions are unambiguous and unsafe suffixes are rejected in either position', () => {
  const seen = new Set<string>()
  for (const [type, extensions] of Object.entries(policy.allow)) {
    for (const ext of extensions) {
      assert.match(ext, /^[a-z0-9]+$/)
      assert.equal(seen.has(ext), false, ext)
      seen.add(ext)
      assert.equal(fileType('a.' + ext.toUpperCase()), type, ext)
    }
  }
  for (const ext of policy.blockedInner) {
    assert.match(ext, /^[a-z0-9]+$/)
    assert.equal(canOpenFile('a.pdf.' + ext.toUpperCase()), false, ext)
    assert.equal(canOpenFile('a.' + ext.toUpperCase() + '.pdf'), false, ext)
  }
})
