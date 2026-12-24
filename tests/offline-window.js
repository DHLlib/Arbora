// Compiled into Rust tests only. Time from opening through the last
// successful scan and the canvas draw. The OS folder picker is stubbed.
;(async () => {
  const runs = []
  const query = selector => document.querySelector(selector)
  const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))
  async function until(fn, stage) {
    for (let tries = 0; tries < 350; tries++) {
      if (fn()) return
      await sleep(20)
    }
    throw Error(stage + ' ' + document.body.innerText.slice(-240))
  }
  async function untilAsync(fn, stage) {
    for (let tries = 0; tries < 250; tries++) {
      if (await fn()) return
      await sleep(25)
    }
    throw Error(stage + ' ' + document.body.innerText.slice(-240))
  }
  const result = { origin: location.origin, runs }
  try {
    if (location.hostname !== 'tauri.localhost') throw Error(location.href)
    let draws = 0
    const draw = CanvasRenderingContext2D.prototype.fillText
    CanvasRenderingContext2D.prototype.fillText = function(...args) {
      draws++
      return draw.apply(this, args)
    }
    for (let i = 0; i < 6; i++) {
      await until(() => query('.open-root'), 'home')
      const start = performance.now()
      draws = 0
      if (i % 2 === 0) query('.open-root').click()
      else {
        await until(() => query('.recent-project'), 'recently opened project')
        query('.recent-project').click()
      }
      await until(() => query('canvas') && !query('.modal') && draws > 1, 'canvas')
      const label = query('.project-path').textContent.trim()
      if (label !== 'case-' + [0,100,1000][Math.floor(i/2)]) throw Error('wrong project ' + label)
      const first = performance.now() - start
      if (query('.top-actions .lucide-x') || !query('.home-link')) throw Error('ambiguous close')
      // Wait for the real job, including short jobs which finish between polls.
      await until(() => query('.workspace[aria-busy=false]') && !query('.job-card'), 'completion')
      if (query('.toast')) throw Error(query('.toast').textContent)
      runs.push({label, first, ms:performance.now()-start})
      query('.home-link').click()
      await until(() => query('.open-root'), 'close')
    }
    // Exercise a real drop event payload, client/physical coordinate conversion,
    // canvas hit testing, direct imports, business rules and disk changes.
    const labels = new Map(), ports = new Map(), visibleLabels = new Set(), visiblePorts = new Map()
    let port,lastLabel
    const clearRect = CanvasRenderingContext2D.prototype.clearRect
    CanvasRenderingContext2D.prototype.clearRect = function(...args) {
      if (this.canvas === query('canvas')) { visibleLabels.clear(); visiblePorts.clear() }
      return clearRect.apply(this, args)
    }
    CanvasRenderingContext2D.prototype.fillText = function(text,x,y,...args) {
      const pos = this.getTransform().transformPoint({x,y:y-5})
      const rect = this.canvas.getBoundingClientRect()
      const point = { clientX:rect.left+pos.x/devicePixelRatio, clientY:rect.top+pos.y/devicePixelRatio }
      // Canvas labels and the port glyph have different text baselines.
      // Re-read the root port after every layout or viewport change.
      if (text === '−' && lastLabel==='canvas-test') port = point
      if (['−','›','+'].includes(text) && lastLabel) {
        ports.set(lastLabel,point)
        visiblePorts.set(lastLabel,point)
      }
      lastLabel=text
      labels.set(text,point)
      visibleLabels.add(String(text))
      return draw.call(this,text,x,y,...args)
    }
    query('.open-root').click()
    await until(() => labels.has('parent') && port && query('.workspace[aria-busy=false]'), 'canvas ready')
    const invoke = window.__TAURI_INTERNALS__.invoke
    const canvas = query('canvas')
    const pointer = (type,point,el=query('canvas')) => el.dispatchEvent(new PointerEvent(type,{...point,bubbles:true,pointerId:4}))
    const center = el => {
      const b = el.getBoundingClientRect()
      return {clientX:b.left+b.width/2,clientY:b.top+b.height/2}
    }
    const doubleClick = name => {
      const point = labels.get(name)
      for (let i = 0; i < 2; i++) {
        pointer('pointerdown',point)
        pointer('pointerup',point)
      }
      query('canvas').dispatchEvent(new MouseEvent('dblclick',{...point,button:0,bubbles:true}))
    }
    doubleClick('canvas-test')
    await until(() => visibleLabels.has('canvas-test') && !visibleLabels.has('parent'), 'double click collapses node body')
    doubleClick('canvas-test')
    await until(() => visibleLabels.has('canvas-test') && visibleLabels.has('parent'), 'double click expands node body')
    result.doubleClickToggle=true
    await invoke('test_drop')
    await until(() => document.querySelectorAll('.pending-card').length===2, 'two staged sources')
    if (query('.modal') || !(await invoke('test_untouched'))) throw Error('drop changed project')
    const [file,folder] = document.querySelectorAll('.pending-card')
    const dest = center(file)
    dest.clientY+=30
    pointer('pointerdown',center(file),file)
    pointer('pointermove',dest)
    pointer('pointerup',dest)
    await until(() => Math.abs(center(file).clientY-dest.clientY)<1, 'move card')
    const link = async card => {
      pointer('pointerdown',port)
      pointer('pointermove',center(card))
      await until(() => card.classList.contains('snap') && query('.pending-line'), 'snap')
      pointer('pointerup',center(card))
    }
    if (!folder.querySelector('select')) throw Error('missing folder index options')
    const dialogs = new MutationObserver(records => {
      if(records.some(r=>Array.from(r.addedNodes).some(n=>n.classList?.contains('modal-backdrop'))))result.unwantedModal=true
    })
    dialogs.observe(document.body,{subtree:true,childList:true})
    await link(file)
    await until(() => !file.isConnected && labels.has('待整理'), 'copy without confirmation')
    await sleep(100)
    await link(folder)
    await until(() => !folder.isConnected && labels.has('待整理目录'), 'folder copy without confirmation')
    dialogs.disconnect()
    if (result.unwantedModal) throw Error('link opened confirmation')
    await sleep(100)
    if(query('aside') || canvas.clientWidth < innerWidth - 2) throw Error('canvas is not full width')
    const openMenu = async name => {
      await sleep(80)
      canvas.dispatchEvent(new MouseEvent('contextmenu',{...labels.get(name),button:2,bubbles:true}))
      await until(() => query('.node-menu[aria-label="节点操作"]') && query('.node-menu b')?.textContent===name, 'node menu for '+name)
    }
    const startNode = async (parent,kind) => {
      await openMenu(parent)
      query('.node-menu [data-kind='+kind+']').click()
      if(kind==='text'){
        await until(() => query('.text-card[data-mode=create] .note-title') && document.activeElement===query('.note-title'), 'focused text draft')
        const b=query('.text-card').getBoundingClientRect()
        if(query('.modal') || b.left<0 || b.right>innerWidth || b.bottom>innerHeight) throw Error('text draft clipped')
        return
      }
      await until(() => query('.draft-name') && document.activeElement===query('.draft-name'), 'focused draft')
      if(query('.modal') || query('.draft-node').dataset.kind!==kind) throw Error('unexpected dialog or type')
      const rect=query('.draft-node').getBoundingClientRect()
      if(rect.right>innerWidth || rect.left<0 || rect.bottom>innerHeight) throw Error('draft clipped')
    }
    const type = (selector,value) => {
      const field=query(selector)
      field.value=value
      field.dispatchEvent(new Event('input',{bubbles:true}))
    }
    const press = (key,isComposing=false) => document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key,isComposing,bubbles:true}))
    const blank = () => {
      const point={clientX:30,clientY:canvas.getBoundingClientRect().top+100}
      pointer('pointerdown',point)
      pointer('pointerup',point)
    }
    await startNode('parent','xlsx')
    type('.draft-name','右键新建.xlsx')
    press('Enter',true)
    await sleep(50)
    if(!query('.draft-name') || query('.job-card')) throw Error('IME committed a file')
    blank()
    blank()
    await until(() => !query('.modal') && !query('.draft-node') && labels.has('右键新建'), 'inline Excel under file')
    await startNode('canvas-test','text')
    type('.note-title','连线移动')
    query('.confirm-create').click()
    await until(() => !query('.text-card') && labels.has('连线移动') && ports.has('parent'), 'node for connection move')
    await sleep(150)
    pointer('pointerdown',ports.get('parent'))
    pointer('pointermove',labels.get('连线移动'))
    await until(() => query('.pending-line path.snap'), 'move target')
    pointer('pointerup',labels.get('连线移动'))
    await until(() => query('.modal .modal-primary:not(.danger)') && query('.plan-paths').textContent.includes('连线移动'), 'verify connection move')
    query('.modal-primary').click()
    await until(() => !query('.modal') && !query('.job-card') && labels.has('连线移动'), 'connection move committed')
    await sleep(150)
    await startNode('parent','xlsx')
    type('.draft-name','右键新建')
    blank()
    await until(() => query('.draft-error') && query('.draft-name').value==='右键新建', 'duplicate stays editable')
    type('.draft-name','取消创建')
    press('Escape')
    await until(() => !query('.draft-node'), 'escape')
    query('.map-heading button').click()
    await until(() => query('.draft-name'), 'toolbar inline creation')
    blank()
    await until(() => !query('.draft-node'), 'empty cancels')
    await startNode('canvas-test','text')
    type('.note-title','直接输入.txt')
    press('Enter')
    await until(() => document.activeElement===query('.text-card textarea'),'enter moves to body')
    type('.text-card textarea','第一行\n第二行')
    query('.confirm-create').click()
    await until(() => !query('.text-card') && labels.has('直接输入'), 'creates text with body')
    const clickText = async name => {
      await sleep(310)
      const oldY=labels.get('待整理').clientY-labels.get(name).clientY
      pointer('pointerdown',labels.get(name))
      pointer('pointerup',labels.get(name))
      await until(() => query('.text-card[data-mode=file] textarea')?.disabled===false,'single click opens '+name)
      if(query('.modal'))throw Error('text opened a modal')
      await until(()=>query('.text-card').getBoundingClientRect().height>=247.9,'node expanded')
      const box=query('.text-card').getBoundingClientRect()
      const newY=labels.get('待整理').clientY-(box.top+box.height/2)
      if(visibleLabels.has(name)||Math.abs(newY)<Math.abs(oldY)+85)throw Error('text overlay did not reflow siblings')
      result.expandedText=true
    }
    await clickText('直接输入')
    if(query('.text-card textarea').value!=='第一行\n第二行')throw Error('initial content lost')
    type('.note-title','已重命名')
    type('.text-card textarea','保存后正文')
    await sleep(20)
    query('.text-card textarea').dispatchEvent(new KeyboardEvent('keydown',{key:'s',ctrlKey:true,bubbles:true}))
    await until(() => query('.note-title')?.value==='已重命名' && query('.note-save')?.disabled===true && query('.text-card textarea')?.disabled===false && query('.note-status')?.textContent.includes('已保存'),'Ctrl S renames and saves')
    type('.text-card textarea','新建正文')
    // Let Vue enter the saving state before the click, so this exercises the
    // asynchronous save-and-collapse path rather than suppressing the click.
    await sleep(40)
    blank()
    await until(() => !query('.text-card') && labels.has('已重命名'),'click away saves')
    await clickText('已重命名')
    if(query('.text-card textarea').value!=='新建正文')throw Error('blur lost edits')
    for(let i=0;i<2;i++){
      blank()
      await until(() => !query('.text-card') && labels.has('已重命名'),'close before reopening')
      await clickText('已重命名')
      if(query('.text-card textarea').value!=='新建正文')throw Error('reopen lost edits')
    }
    type('.text-card textarea','暂存副本')
    await invoke('test_external_text_edit')
    blank()
    await until(() => query('.note-error') && query('.text-card textarea')?.value==='暂存副本','external edit protected')
    query('.text-card textarea').focus()
    press('Escape')
    await until(() => !query('.text-card') && query('.pending-card[data-kind=text] small')?.textContent==='暂存副本','escape protects edits')
    result.inlineText=true
    await sleep(320)
    await startNode('canvas-test','url')
    type('.draft-name','资料地址')
    type('.draft-node [type=url]','https://example.com/')
    blank()
    await until(() => !query('.draft-node') && labels.has('资料地址'), 'inline link')
    await sleep(150)
    const rect=canvas.getBoundingClientRect()
    canvas.dispatchEvent(new MouseEvent('contextmenu',{clientX:rect.right-80,clientY:rect.bottom-80,button:2,bubbles:true}))
    await until(() => query('.node-menu[aria-label="暂存新建项"]'), 'blank canvas menu')
    query('.node-menu [data-kind=text]').click()
    await until(() => query('.text-card[data-mode=draft] textarea'), 'unlinked text editor')
    type('.note-title','空白新建')
    type('.text-card textarea','连线前写好的正文')
    await until(() => query('.note-status')?.textContent.includes('已暂存'),'saved locally')
    if(await invoke('test_draft_exists'))throw Error('draft wrote a file too early')
    // Collapse the unlinked draft into its compact canvas card. Linking that
    // card must commit directly without briefly opening the editor again.
    query('.text-card button[aria-label="收起文本卡片"]').click()
    await until(() => !query('.text-card') && query('.pending-card[data-kind=text]'), 'collapse unlinked text')
    let editorAppeared=false
    const draftWatch=new MutationObserver(() => { if(query('.text-card')) editorAppeared=true })
    draftWatch.observe(document.body,{subtree:true,childList:true})
    const compactDraft=Array.from(document.querySelectorAll('.pending-card[data-kind=text]')).find(el => el.innerText.includes('空白新建'))
    if(!compactDraft) throw Error('lost compact unlinked text')
    await link(compactDraft)
    await until(() => labels.has('空白新建'), 'link writes draft without confirmation')
    await sleep(40)
    draftWatch.disconnect()
    if(editorAppeared || query('.text-card')) throw Error('linked compact draft reopened the editor')
    if(query('.modal') || !await invoke('test_draft_exists'))throw Error('link should create the file directly')
    result.unlinkedText=true
    await openMenu('资料地址')
    query('.menu-trash').click()
    await until(() => query('.modal-primary.danger'), 'review deletion')
    if (!query('.plan-paths').textContent.includes('资料地址.url')) throw Error('unexpected recycle target')
    query('.modal-primary.danger').click()
    await until(() => !query('.modal') && !query('.job-card'), 'recycle')
    if(query('.issue-button em')) throw Error('unexpected issue before ignore test')
    await invoke('test_park_missing')
    await until(() => query('.issue-button em')?.textContent.trim()==='1', 'missing issue count')
    query('.issue-button').click()
    await until(() => document.querySelectorAll('.modal .issue-row').length===1, 'pending issue row')
    if(!query('.issue-row .issue-ignore')) throw Error('missing ignore action')
    query('.issue-row .issue-ignore').click()
    await until(() => !query('.issue-row') && !query('.issue-button em') && query('.issue-button .lucide-check'), 'ignored alert clears badge')
    if(document.querySelectorAll('.modal').length!==1) throw Error('ignore opened another modal')
    query('.modal-close').click()
    await until(() => !query('.modal') && query('.issue-button .lucide-check') && !query('.issue-button em'), 'badge stays clear after close')
    result.issueIgnored=true
    result.canvas='ok'

    // External changes in an indexed directory must reconcile through the real
    // watcher and UI state, without clicking manual refresh or search results.
    const externalState = () => invoke('test_external_state')
    const nodeRow = (s,name) => s.nodes?.find(n => n.name === name)
    const sameSearchTitles = expected => {
      const actual = Array.from(document.querySelectorAll('.search-results button b')).map(b => b.textContent)
      return actual.length === expected.length && expected.every(t => actual.includes(t))
    }
    const setSearch = value => {
      const input = query('.search-box input')
      input.value=value
      input.dispatchEvent(new Event('input',{bubbles:true}))
    }
    query('.home-link').click()
    await until(() => query('.open-root'), 'close canvas project before external sync')
    await until(() => query('.recent-project b')?.textContent==='canvas-test','recent drafts')
    query('.recent-project').click()
    await until(() => query('.pending-card[data-kind=text] small')?.textContent==='暂存副本','draft survives reopen')
    if(document.querySelectorAll('.pending-card').length!==1)throw Error('created draft retained')
    query('.home-link').click()
    await until(() => query('.open-root'), 'close restored project')
    query('.open-root').click()
    await until(() => query('.project-path')?.textContent.trim()==='watch-case' && query('canvas'), 'open watch-case')
    await untilAsync(async () => {
      const s = await externalState(), dir = nodeRow(s,'已索引目录')
      return s.open && s.activeJobs===0 && dir?.indexMode==='full' && dir?.scan==='complete' &&
        query('.workspace[aria-busy=false]') && !query('.job-card')
    }, 'watch-case indexed')
    await until(() => visibleLabels.has('watch-case') && visiblePorts.has('已索引目录'), 'indexed directory port')
    pointer('pointerdown',visiblePorts.get('已索引目录'))
    pointer('pointerup',visiblePorts.get('已索引目录'))
    await until(() => ['外部在线删','外部离线删','外部保留'].every(t => visibleLabels.has(t)), 'baseline external files on canvas')

    setSearch('外部')
    await until(() => query('.search-box input')?.value==='外部' && !query('.search-box .spin') &&
      sameSearchTitles(['外部在线删','外部离线删','外部保留']), 'baseline external search')

    await invoke('test_external_fs',{action:'remove-live'})
    await untilAsync(async () => {
      const s = await externalState(), row = nodeRow(s,'外部在线删.txt')
      return s.open && s.activeJobs===0 && row?.state==='missing' && row?.missingIssues>0 &&
        visibleLabels.has('外部保留') && visibleLabels.has('外部离线删') && !visibleLabels.has('外部在线删') &&
        query('.search-box input')?.value==='外部' && !query('.search-box .spin') &&
        sameSearchTitles(['外部离线删','外部保留'])
    }, 'external delete auto updates canvas and kept search')
    result.externalDelete=true

    await invoke('test_external_fs',{action:'create-live'})
    await untilAsync(async () => {
      const s = await externalState(), row = nodeRow(s,'外部新建.txt')
      return s.open && s.activeJobs===0 && row?.state==='ok' &&
        visibleLabels.has('外部新建') && visibleLabels.has('外部保留') &&
        !visibleLabels.has('外部在线删') && query('.search-box input')?.value==='外部' &&
        !query('.search-box .spin') && sameSearchTitles(['外部离线删','外部保留','外部新建'])
    }, 'external create auto updates canvas and kept search')
    result.externalCreate=true

    if (nodeRow(await externalState(),'外部离线删.txt')?.state!=='ok') throw Error('offline delete target not ok before close')
    query('.home-link').click()
    await until(() => query('.open-root'), 'close watch-case before offline deletion')
    await untilAsync(async () => !(await externalState()).open, 'watch-case closed before deletion')
    await invoke('test_external_fs',{action:'remove-closed'})
    await until(() => Array.from(document.querySelectorAll('.recent-project')).some(b => b.querySelector('b')?.textContent==='watch-case'), 'recent watch-case')
    Array.from(document.querySelectorAll('.recent-project')).find(b => b.querySelector('b')?.textContent==='watch-case').click()
    await until(() => query('.project-path')?.textContent.trim()==='watch-case' && query('canvas'), 'reopen watch-case')
    await untilAsync(async () => {
      const s = await externalState()
      return s.open && s.activeJobs===0 && query('.workspace[aria-busy=false]') && !query('.job-card') &&
        nodeRow(s,'外部离线删.txt')?.state==='missing' && nodeRow(s,'外部离线删.txt')?.missingIssues>0 &&
        nodeRow(s,'外部在线删.txt')?.state==='missing' && nodeRow(s,'外部新建.txt')?.state==='ok'
    }, 'reopen reconciles closed-session deletion')
    await until(() => visibleLabels.has('watch-case') && visiblePorts.has('已索引目录'), 'reopened directory port')
    doubleClick('已索引目录')
    await until(() => visibleLabels.has('外部保留') && visibleLabels.has('外部新建'), 'reopened surviving children')
    if (query('.search-box input').value!=='外部') setSearch('外部')
    await untilAsync(async () => {
      const s = await externalState()
      return s.activeJobs===0 && query('.search-box input')?.value==='外部' && !query('.search-box .spin') &&
        sameSearchTitles(['外部保留','外部新建']) && visibleLabels.has('外部保留') && visibleLabels.has('外部新建') &&
        !visibleLabels.has('外部离线删') && !visibleLabels.has('外部在线删')
    }, 'reopened canvas and search hide deleted files')
    result.closedDeleteReopen=true

    await untilAsync(async () => {
      const s = await externalState()
      return s.issueCount>=2 && nodeRow(s,'外部在线删.txt')?.missingIssues>0 &&
        nodeRow(s,'外部离线删.txt')?.missingIssues>0 &&
        query('.issue-button em')?.textContent.trim()===String(s.issueCount)
    }, 'missing history drives active alerts')
    const badgeCount = Number(query('.issue-button em').textContent.trim())
    query('.issue-button').click()
    await until(() => document.querySelectorAll('.modal .issue-row').length===badgeCount, 'retained missing alerts listed')
    query('.modal-close').click()
    await until(() => !query('.modal'), 'close retained alerts modal')
    result.missingHistoryAlerts=true
    query('.home-link').click()
    await until(() => query('.open-root'), 'final close watch-case')
  } catch (e) {result.error = String(e?.stack || e)}
  await window.__TAURI_INTERNALS__.invoke('test_result', result)
})()
