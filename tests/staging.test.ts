import {test} from 'node:test'
import assert from 'node:assert/strict'
import {placeCards,cardHeight,cardWidth,defaultDraftTitle,httpUrl,restoreTextDrafts,textDraftStem,textFormats} from '../src/staging.ts'

test('staged defaults and http urls support direct creation without naming first',()=>{
  assert.equal(defaultDraftTitle('directory'),'新建文件夹')
  assert.ok(defaultDraftTitle('docx').length>0)
  assert.notEqual(defaultDraftTitle('docx'),defaultDraftTitle('xlsx'))
  assert.notEqual(defaultDraftTitle('xlsx'),defaultDraftTitle('pptx'))
  assert.equal(httpUrl(' https://example.com/a '),'https://example.com/a')
  assert.equal(httpUrl('http://localhost:8080/x'),'http://localhost:8080/x')
  for(const bad of ['', 'ftp://example.com', 'http:example.com', 'https://', 'https://example.com/a\nb', 'https://example.com/'+ '中'.repeat(2800)]) {
    assert.equal(httpUrl(bad),undefined)
  }
})

test('local drafts restore only text and valid coordinates, never source grants',()=>{
  const draft={id:'one',type:'draft',kind:'text',title:'数学',text:'题目\n解答',x:-38,y:7}
  assert.deepEqual(restoreTextDrafts(JSON.stringify([draft])),[draft])
  assert.deepEqual(restoreTextDrafts(null),[])
  assert.throws(()=>restoreTextDrafts(JSON.stringify([draft,draft])))
  assert.throws(()=>restoreTextDrafts(JSON.stringify([{...draft,x:null}])))
  assert.throws(()=>restoreTextDrafts(JSON.stringify([{...draft,type:'source'}])))
})

test('text drafts restore format and raw body, rejecting invalid format values',()=>{
  assert.deepEqual(textFormats,['txt','md','csv','json'])
  const drafts=textFormats.map(format=>({
    id:format,type:'draft',kind:'text',format,title:'版本.1',text:'未完成 {,\r\n第二行\n',x:0,y:3,
  }))
  assert.deepEqual(restoreTextDrafts(JSON.stringify(drafts)),drafts)
  for(const format of [null,0,false,{},['csv'],'','JSON','.md','md ','exe','../txt']){
    assert.throws(()=>restoreTextDrafts(JSON.stringify([{...drafts[0],format}])),/暂存文本格式异常/)
  }
})

test('text file names accept a matching suffix once and keep other dots',()=>{
  assert.equal(textDraftStem('  我的文件.TxT  '),'我的文件')
  for(const format of textFormats){
    assert.equal(textDraftStem('  v1.2.'+format.toUpperCase()+'  ',format),'v1.2')
    assert.equal(textDraftStem('.'+format,format),'')
    assert.equal(textDraftStem('归档.v1',format),'归档.v1')
    assert.equal(textDraftStem('归档.'+format+'.'+format,format),'归档.'+format)
  }
})

test('preserves a free drop point and avoids nodes and earlier drops',()=>{
  const point={x:370,y:280}
  assert.deepEqual(placeCards(point,900,600,1,[],[]),[point])
  const node={x:300,y:280,w:140,h:44}
  const [card]=placeCards(point,900,600,1,[],[node])
  assert.ok(Math.abs(card.y-node.y)>cardHeight/2+node.h/2)
  const [next]=placeCards(card,900,600,1,[card],[])
  assert.ok(Math.abs(next.y-card.y)>cardHeight || Math.abs(next.x-card.x)>cardWidth)
})
test('keeps the first item visible at a window edge and all 100 separately reachable',()=>{
  const cards=placeCards({x:1100,y:-50},610,560,100,[],[])
  assert.equal(cards.length,100)
  assert.ok(cards[0].x+cardWidth/2<=610 && cards[0].y>=cardHeight/2)
  for (let i=0;i<cards.length;i++) for(const other of cards.slice(i+1)) {
    assert.ok(Math.abs(cards[i].x-other.x)>=cardWidth || Math.abs(cards[i].y-other.y)>=cardHeight)
  }
})
