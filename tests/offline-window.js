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
    await until(() => query('.brand-mark')?.naturalWidth > 0, 'Arbora icon')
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
      if(i===0){
        const input=query('.search-box input')
        input.value='资料'
        input.dispatchEvent(new Event('input',{bubbles:true}))
        await until(()=>query('.search-more') && document.querySelectorAll('.search-list button').length===100,'first search page')
        query('.search-more').click()
        await until(()=>document.querySelectorAll('.search-list button').length===200,'next search page')
        const names=[...document.querySelectorAll('.search-list button b')].map(el=>el.textContent)
        if(new Set(names).size!==200)throw Error('overlapping search pages')
        query('.search-cancel').click()
        await until(()=>!query('.search-results'),'cancel search')
        result.searchPages=true
      }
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
    await until(() => labels.has('parent.txt') && port && query('.workspace[aria-busy=false]'), 'canvas ready')
    const invoke = window.__TAURI_INTERNALS__.invoke
    const statusRequests = () => invoke('test_status_requests')
    const refreshKey = el => {
      const event = new KeyboardEvent('keydown',{key:'F5',bubbles:true,cancelable:true})
      el.dispatchEvent(event)
      if (!event.defaultPrevented) throw Error('F5 allowed WebView reload')
    }
    const canvas = query('canvas')
    const pointer = (type,point,el=query('canvas')) => el.dispatchEvent(new PointerEvent(type,{...point,bubbles:true,pointerId:4}))
    const singleClick = name => {
      const point = labels.get(name)
      if(!point) throw Error('missing node point for '+name)
      pointer('pointerdown',point)
      pointer('pointerup',point)
    }
    const center = el => {
      const b = el.getBoundingClientRect()
      return {clientX:b.left+b.width/2,clientY:b.top+b.height/2}
    }
    const doubleClick = name => {
      const point = labels.get(name)
      singleClick(name)
      singleClick(name)
      query('canvas').dispatchEvent(new MouseEvent('dblclick',{...point,button:0,bubbles:true}))
    }
    // A watcher can draw the new node before its draft slot disappears.
    // Wait for the post-layout paint and hit the visible label, never a
    // coordinate cached while the draft was still occupying the next row.
    const waitForNodeLayout = async name => {
      const nextFrame = () => new Promise(resolve => requestAnimationFrame(resolve))
      await nextFrame()
      await untilAsync(async () => {
        const before = visibleLabels.has(name) && labels.get(name)
        await nextFrame()
        const after = visibleLabels.has(name) && labels.get(name)
        return before && after && before.clientX === after.clientX && before.clientY === after.clientY
      }, 'stable visible node '+name)
    }
    const switchLayout = async mode => {
      query('.layout-toggle').click()
      await until(()=>query('.layout-options'), 'open layout picker')
      const button=query('.layout-options [data-layout="'+mode+'"]')
      const name=button.querySelector('span').firstChild.textContent
      button.click()
      await until(()=>!query('.layout-options') && query('.layout-toggle').textContent.includes(name),'switch to '+mode)
      await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))
    }
    const clickDelay = window.fileMindDoubleClickMs + 60
    if(!Number.isFinite(clickDelay)) throw Error('missing system double click interval')
    doubleClick('canvas-test')
    await sleep(clickDelay)
    await until(() => query('.directory-card[data-root=true]') && visibleLabels.has('parent.txt') &&
      !query('.text-card') && !query('.file-card') && !query('.modal'), 'double click opens root inline')
    if(await invoke('test_open_count')!==0)throw Error('directory double click opened a system program')
    query('.directory-close').click()
    await until(()=>!query('.directory-card') && visibleLabels.has('canvas-test'),'close root inline')
    // The closing animation can temporarily move the child out of view.
    // Require the root's collapsed glyph before sending a second click.
    await waitForNodeLayout('parent.txt')
    singleClick('canvas-test')
    await until(() => visibleLabels.has('canvas-test') && visibleLabels.has('›') && !visibleLabels.has('parent.txt'), 'single click collapses root directory')
    singleClick('canvas-test')
    await until(() => visibleLabels.has('canvas-test') && visibleLabels.has('parent.txt'), 'single click expands root directory')
    result.directoryBody=true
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
    await until(() => !file.isConnected && labels.has('待整理.txt'), 'copy without confirmation')
    await sleep(100)
    await link(folder)
    await until(() => !folder.isConnected && labels.has('待整理目录'), 'folder copy without confirmation')
    dialogs.disconnect()
    if (result.unwantedModal) throw Error('link opened confirmation')
    await sleep(100)
    if(query('aside') || canvas.clientWidth < innerWidth - 2) throw Error('canvas is not full width')
    const openMenu = async name => {
      // The directory card can still be collapsing after its DOM disappears.
      // Use the painted node position once it stops moving.
      await waitForNodeLayout(name)
      query('canvas').dispatchEvent(new MouseEvent('contextmenu',{...labels.get(name),button:2,bubbles:true}))
      await until(() => query('.node-menu[aria-label="节点操作"]') && query('.node-menu b')?.textContent===name, 'node menu for '+name)
    }
    if(query('.project-path span')?.textContent!=='canvas-test'||labels.has('旧根标题')||labels.has('旧文件标题'))
      throw Error('legacy title used as a file or root name')
    await openMenu('parent.txt')
    query('.node-details').click()
    await until(() => query('.detail-name')?.textContent==='parent.txt' &&
      query('.legacy-title-value')?.textContent==='旧文件标题','legacy title available separately')
    if(query('#node-title')||query('.legacy-title input')||query('.legacy-title-value').isContentEditable)
      throw Error('legacy title is editable')
    const confirm=window.confirm
    let warned=false
    try {
      window.confirm=()=>{warned=true;return false}
      query('.clear-legacy-title').click()
    } finally {window.confirm=confirm}
    if(!warned||!query('.legacy-title-value'))throw Error('legacy title cleared without confirmation')
    query('.modal-close').click()
    await until(() => !query('.modal'),'close legacy details')
    result.realNames=true
    doubleClick('canvas-test')
    await until(()=>query('.description-input')?.readOnly===false,'editable directory description')
    const description=query('.description-input')
    description.value='项目用途'
    description.dispatchEvent(new Event('input',{bubbles:true}))
    await until(()=>query('.description-save:not(:disabled)'),'description changed')
    const editingRequests = await statusRequests()
    refreshKey(description)
    if ((await statusRequests()).refresh!==editingRequests.refresh || description.value!=='项目用途')
      throw Error('refresh interrupted a description edit')
    let upgraded=false
    try {
      window.confirm=message=>{upgraded=message.includes('升级');return upgraded}
      query('.description-save').click()
      await until(()=>query('.description-save')?.textContent.trim()==='已保存','description saved')
    } finally {window.confirm=confirm}
    if(!upgraded) throw Error('missing upgrade consent')
    query('.directory-close').click()
    await until(()=>!query('.directory-card') && visibleLabels.has('parent.txt'),'close saved root')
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
    await startNode('parent.txt','xlsx')
    type('.draft-name','右键新建.xlsx')
    press('Enter',true)
    await sleep(50)
    if(!query('.draft-name') || query('.job-card')) throw Error('IME committed a file')
    blank()
    blank()
    await until(() => !query('.modal') && !query('.draft-node') && labels.has('右键新建.xlsx'), 'inline Excel under file')
    await waitForNodeLayout('parent.txt')
    singleClick('parent.txt')
    await until(() => !visibleLabels.has('右键新建.xlsx') && visibleLabels.has('parent.txt'), 'single click collapses file branch')
    singleClick('parent.txt')
    await until(() => visibleLabels.has('右键新建.xlsx'), 'single click expands file branch')
    doubleClick('parent.txt')
    await until(() => query('.text-card[data-mode=file] textarea')?.disabled===false && visibleLabels.has('右键新建.xlsx'),
      'double click text with children opens without collapsing branch')
    if(await invoke('test_open_count')!==0)throw Error('text double click opened a system program')
    await until(() => query('.text-card')?.getBoundingClientRect().height>=247.9, 'parent card expanded')
    type('.text-card textarea','父节点正文')
    query('.layout-toggle').click()
    await until(()=>query('.layout-options [aria-checked=true]')===document.activeElement,'layout menu focus')
    const menuKey=new KeyboardEvent('keydown',{key:'Enter',ctrlKey:true,bubbles:true,cancelable:true})
    document.activeElement.dispatchEvent(menuKey)
    if(menuKey.defaultPrevented)throw Error('layout menu shortcut reached the text editor')
    document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}))
    await until(()=>!query('.layout-options')&&query('.text-card'),'escape dismissed layout menu only')
    await switchLayout('vertical')
    if(query('.text-card textarea')?.value!=='父节点正文')throw Error('layout lost dirty draft')
    await switchLayout('auto')
    query('.card-port').click()
    await until(() => !visibleLabels.has('右键新建.xlsx') && query('.card-port:not(:disabled)'), 'collapse inside file card')
    query('.card-port').click()
    await until(() => visibleLabels.has('右键新建.xlsx') && query('.card-port:not(:disabled)'), 'expand inside file card')
    if(query('.text-card textarea')?.value!=='父节点正文') throw Error('branch toggle lost pending text')
    query('.note-save').click()
    await until(() => query('.note-status')?.textContent.includes('已保存'), 'saved after branch changes')
    press('Escape')
    await until(() => !query('.text-card') && visibleLabels.has('parent.txt') && visibleLabels.has('右键新建.xlsx'),
      'escape closes parent text without changing branch')
    await startNode('canvas-test','text')
    type('.note-title','连线移动')
    query('.confirm-create').click()
    await until(() => !query('.text-card') && labels.has('连线移动.txt') && ports.has('parent.txt'), 'node for connection move')
    await sleep(150)
    pointer('pointerdown',ports.get('parent.txt'))
    pointer('pointermove',labels.get('连线移动.txt'))
    await until(() => query('.pending-line path.snap'), 'move target')
    pointer('pointerup',labels.get('连线移动.txt'))
    await until(() => query('.modal .modal-primary:not(.danger)') && query('.plan-paths').textContent.includes('连线移动'), 'verify connection move')
    query('.modal-primary').click()
    await until(() => !query('.modal') && !query('.job-card') && labels.has('连线移动.txt'), 'connection move committed')
    await sleep(150)
    await startNode('parent.txt','xlsx')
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
    await until(() => !query('.text-card') && labels.has('直接输入.txt'), 'creates text with body')
    singleClick('直接输入.txt')
    await sleep(clickDelay)
    if(query('.text-card') || query('.file-card') || query('.modal'))throw Error('single click opened a text editor')
    if(await invoke('test_open_count')!==0)throw Error('text single click opened a system program')
    result.textSingleClick=true
    const clickText = async name => {
      await sleep(310)
      const oldY=labels.get('待整理.txt').clientY-labels.get(name).clientY
      doubleClick(name)
      await until(() => query('.text-card[data-mode=file] textarea')?.disabled===false,'double click opens '+name)
      if(query('.modal'))throw Error('text opened a modal')
      if(await invoke('test_open_count')!==0)throw Error('text double click opened a system program')
      const systemOpen=query('.text-card button[title="用系统程序打开"]')
      if(!systemOpen || systemOpen.disabled || !systemOpen.querySelector('svg'))throw Error('text system open action unavailable')
      await until(()=>query('.text-card').getBoundingClientRect().height>=247.9,'node expanded')
      const box=query('.text-card').getBoundingClientRect()
      const newY=labels.get('待整理.txt').clientY-(box.top+box.height/2)
      if(visibleLabels.has(name)||Math.abs(newY)<Math.abs(oldY)+85)throw Error('text overlay did not reflow siblings')
      result.expandedText=true
    }
    await clickText('直接输入.txt')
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
    await until(() => !query('.text-card') && labels.has('已重命名.txt'),'click away saves')
    await clickText('已重命名.txt')
    if(query('.text-card textarea').value!=='新建正文')throw Error('blur lost edits')
    for(let i=0;i<2;i++){
      blank()
      await until(() => !query('.text-card') && labels.has('已重命名.txt'),'close before reopening')
      await clickText('已重命名.txt')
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
    await until(() => !query('.draft-node'), 'inline link committed')
    await waitForNodeLayout('资料地址.url')
    doubleClick('资料地址.url')
    await until(() => query('.file-card[data-kind=url]'), 'double click opens url card')
    if(await invoke('test_open_count')!==0)throw Error('url double click opened a system program')
    const urlOpen=query('.file-card[data-kind=url] button[title="用系统程序打开"]')
    if(!urlOpen || urlOpen.disabled || !urlOpen.querySelector('svg'))throw Error('url system open action unavailable')
    urlOpen.click()
    await untilAsync(async () => await invoke('test_open_count')===1, 'url system open action')
    urlOpen.focus()
    press('Escape')
    await until(() => !query('.file-card') && visibleLabels.has('资料地址.url'), 'escape closes url card')
    result.urlCard=true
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
    await until(() => labels.has('空白新建.txt') && !compactDraft.isConnected, 'link writes draft without confirmation')
    await sleep(40)
    draftWatch.disconnect()
    if(editorAppeared || query('.text-card')) throw Error('linked compact draft reopened the editor')
    if(query('.modal') || !await invoke('test_draft_exists'))throw Error('link should create the file directly')
    result.unlinkedText=true
    await openMenu('资料地址.url')
    query('.menu-trash').click()
    await until(() => query('.modal-primary.danger'), 'review deletion')
    if (!query('.plan-paths').textContent.includes('资料地址.url')) throw Error('unexpected recycle target')
    query('.modal-primary.danger').click()
    await until(() => !query('.modal') && !query('.job-card'), 'recycle')
    const checkSilentMissing = async expected => {
      const before = await statusRequests()
      query('.issue-button').click()
      await until(() => query('.missing-summary')?.textContent.includes(expected.length+' 项'),
        'missing entries summarized without alerts')
      if(query('.issue-button .attention, .issue-row, .issue-ignore, .modal, .missing-list') ||
        document.querySelectorAll('.missing-summary').length!==1 || (await statusRequests()).list!==before.list)
        throw Error('unexpected alert or eager record lookup')
      query('.missing-summary').click()
      await until(() => expected.every(path => query('.missing-list')?.textContent.includes(path)),
        'missing paths on demand')
      if((await statusRequests()).list!==before.list+1 || document.querySelectorAll('.missing-list > div').length!==expected.length)
        throw Error('duplicate missing records')
      query('.missing-summary').dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))
      await until(() => !query('.status-panel') && !query('.issue-button .attention'), 'no action required')
    }
    if(query('.issue-button .attention')) throw Error('unexpected issue before external move')
    await invoke('test_park_missing')
    await checkSilentMissing(['.\\外部移走.txt'])
    result.silentMissing=true
    result.canvas='ok'

    // External changes in an indexed directory must reconcile through the real
    // watcher and UI state, without clicking manual refresh or search results.
    const externalState = () => invoke('test_external_state')
    const nodeRow = (s,name) => s.nodes?.find(n => n.name === name)
    const sameSearchNames = expected => {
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
    await until(()=>visibleLabels.has('canvas-test') && query('.workspace[aria-busy=false]'),'restore root')
    doubleClick('canvas-test')
    await until(()=>query('.description-input')?.value==='项目用途','read back description')
    query('.directory-close').click()
    await until(()=>!query('.directory-card') && visibleLabels.has('canvas-test'),'close reopened root')
    result.directoryDescription=true
    query('button[title="选择文件导入"]').click()
    await until(()=>query('.import-copy:not(:disabled)'),'confirm selected import')
    query('.import-copy').click()
    await until(()=>query('.import-keep-both:not(:disabled)'),'same-name import options')
    query('.import-keep-both').click()
    await until(()=>!query('.modal') && labels.has('待整理 (2).txt'),'keep both from original selection')
    result.importConflict=true
    await until(()=>visibleLabels.has('canvas-test') && !query('.job-card'),'import view refreshed')
    await sleep(260)
    await startNode('canvas-test','text')
    const format=query('.note-format')
    format.value='md'
    format.dispatchEvent(new Event('change',{bubbles:true}))
    await sleep(40)
    type('.note-title','说明.md')
    type('.text-card textarea','# 文件说明')
    query('.confirm-create').click()
    await until(()=>!query('.text-card'),'create markdown')
    await waitForNodeLayout('说明.md')
    doubleClick('说明.md')
    await until(()=>query('.text-card[data-mode=file] textarea')?.value==='# 文件说明' &&
      query('.note-title')?.value==='说明', 'edit markdown inline')
    type('.text-card textarea','# 更新后的文件说明')
    await until(()=>query('.note-save:not(:disabled)'), 'markdown changed')
    query('.note-save').click()
    await until(()=>query('.note-status')?.textContent.includes('已保存') &&
      query('.text-card textarea')?.disabled===false, 'save markdown')
    query('.text-card textarea').focus()
    press('Escape')
    await until(()=>!query('.text-card'),'close markdown')
    result.markdown=true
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
    await invoke('test_finish_branch_scan')
    singleClick('已索引目录')
    await until(() => ['外部在线删.txt','外部离线删.txt','外部保留.txt'].every(t => visibleLabels.has(t)),
      'first body click expands a directory scanned since first paint')
    singleClick('已索引目录')
    await until(() => !visibleLabels.has('外部保留.txt') && visiblePorts.has('已索引目录'), 'collapse after first click')
    await invoke('test_finish_branch_scan')
    pointer('pointerdown',visiblePorts.get('已索引目录'))
    pointer('pointerup',visiblePorts.get('已索引目录'))
    await until(() => ['外部在线删.txt','外部离线删.txt','外部保留.txt'].every(t => visibleLabels.has(t)), 'baseline external files on canvas')
    if (query('.toast')?.textContent.includes('该节点已更新')) throw Error('stale branch required manual refresh')
    singleClick('已索引目录')
    await until(() => ['外部在线删.txt','外部离线删.txt','外部保留.txt'].every(t => !visibleLabels.has(t)),
      'single click collapses ordinary directory')
    singleClick('已索引目录')
    await until(() => ['外部在线删.txt','外部离线删.txt','外部保留.txt'].every(t => visibleLabels.has(t)),
      'single click expands ordinary directory')
    result.ordinaryDirectoryBody=true

    setSearch('外部')
    await until(() => query('.search-box input')?.value==='外部' && !query('.search-box .spin') &&
      sameSearchNames(['外部在线删.txt','外部离线删.txt','外部保留.txt']), 'baseline external search')

    await invoke('test_external_fs',{action:'remove-live'})
    await untilAsync(async () => {
      const s = await externalState(), row = nodeRow(s,'外部在线删.txt')
      return s.open && s.activeJobs===0 && row?.state==='missing' && row?.missingIssues>0 &&
        visibleLabels.has('外部保留.txt') && visibleLabels.has('外部离线删.txt') && !visibleLabels.has('外部在线删.txt') &&
        query('.search-box input')?.value==='外部' && !query('.search-box .spin') &&
        sameSearchNames(['外部离线删.txt','外部保留.txt'])
    }, 'external delete auto updates canvas and kept search')
    result.externalDelete=true

    await invoke('test_external_fs',{action:'create-live'})
    await untilAsync(async () => {
      const s = await externalState(), row = nodeRow(s,'外部新建.txt')
      return s.open && s.activeJobs===0 && row?.state==='ok' &&
        visibleLabels.has('外部新建.txt') && visibleLabels.has('外部保留.txt') &&
        !visibleLabels.has('外部在线删.txt') && query('.search-box input')?.value==='外部' &&
        !query('.search-box .spin') && sameSearchNames(['外部离线删.txt','外部保留.txt','外部新建.txt'])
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
    singleClick('已索引目录')
    await until(() => visibleLabels.has('外部保留.txt') && visibleLabels.has('外部新建.txt'), 'reopened surviving children')
    if (query('.search-box input').value!=='外部') setSearch('外部')
    await untilAsync(async () => {
      const s = await externalState()
      return s.activeJobs===0 && query('.search-box input')?.value==='外部' && !query('.search-box .spin') &&
        sameSearchNames(['外部保留.txt','外部新建.txt']) && visibleLabels.has('外部保留.txt') && visibleLabels.has('外部新建.txt') &&
        !visibleLabels.has('外部离线删.txt') && !visibleLabels.has('外部在线删.txt')
    }, 'reopened canvas and search hide deleted files')
    result.closedDeleteReopen=true

    await untilAsync(async () => {
      const s = await externalState()
      return s.issueCount===0 && nodeRow(s,'外部在线删.txt')?.missingIssues===1 &&
        nodeRow(s,'外部离线删.txt')?.missingIssues===1 && !query('.issue-button .attention')
    }, 'online and offline deletions remain silent')
    const prior = await statusRequests()
    await until(() => query('.sync-button:not(:disabled)'), 'refresh available')
    refreshKey(query('canvas'))
    refreshKey(query('canvas'))
    await untilAsync(async () => (await statusRequests()).refresh===prior.refresh+1 &&
      query('.sync-button:not(:disabled)'), 'one refresh from F5')
    query('.sync-button').click()
    await untilAsync(async () => (await statusRequests()).refresh===prior.refresh+2 &&
      query('.sync-button:not(:disabled)'), 'one-click refresh')
    if (query('.modal') || query('.status-panel') || (await statusRequests()).list!==prior.list)
      throw Error('refresh required interaction or loaded detail rows')
    await checkSilentMissing(['已索引目录\\外部在线删.txt','已索引目录\\外部离线删.txt'])
    if (query('.search-box input').value!=='外部') throw Error('status panel cleared search')
    result.missingSummary=true
    // Exercise the actual IPC dispatcher. A late retry must reproduce the
    // original response even when a later save changed the file on disk.
    const {sessionId,rootId}=await externalState()
    const callNative=async (cmd,data,requestId=crypto.randomUUID())=>
      (await invoke(cmd,{request:{apiVersion:1,requestId,data:{sessionId,...data}}})).data
    const plan=await callNative('change_preview',{change:{
      op:'create',parentId:rootId,conflict:'fail',draft:{kind:'text',title:'重试验证',text:'初始内容'}
    }})
    const commit={planId:plan.planId}
    const accepted=await callNative('change_commit',commit)
    let completed
    await untilAsync(async()=>{
      completed=await callNative('job_get',accepted)
      if(completed.error)throw Error(completed.error.message)
      return completed.state==='succeeded'
    },'first plan completed')
    const repeated=await callNative('change_commit',commit)
    if(repeated.jobId!==accepted.jobId || (await callNative('job_get',repeated)).state!=='succeeded')
      throw Error('repeated plan lost its completed job')
    const nodeId=completed.resultNodeId
    const {node}=await callNative('node_get',{nodeId})
    const doc=await callNative('content_read',{nodeId})
    const write={nodeId,expectedVersion:node.version,contentVersion:doc.contentVersion,content:{kind:'text',text:'首次保存'}}
    const requestId=crypto.randomUUID()
    const firstWrite=await callNative('content_write',write,requestId)
    await callNative('content_write',{nodeId,expectedVersion:firstWrite.node.version,
      contentVersion:firstWrite.contentVersion,content:{kind:'text',text:'第二次保存'}})
    const replay=await callNative('content_write',write,requestId)
    if(replay.content.text!=='首次保存' || replay.contentVersion!==firstWrite.contentVersion ||
       replay.revision!==firstWrite.revision || replay.node.version!==firstWrite.node.version)
      throw Error('stale retry did not return original receipt')
    try {
      await callNative('content_write',{...write,content:{kind:'text',text:'不能写入'}},requestId)
      throw Error('request ID reuse accepted different content')
    } catch(error) {
      if(error?.error?.code!=='REQUEST_REUSED')throw error
    }
    if((await callNative('content_read',{nodeId})).content.text!=='第二次保存')throw Error('retried stale write changed file')
    result.retrySafety=true
    query('.home-link').click()
    await until(() => query('.open-root'), 'final close watch-case')
    query('.open-root').click()
    const sampleNames=['分组甲.txt','分组乙.txt','副本位置','移动位置']
    await until(() => sampleNames.every(name=>visibleLabels.has(name)) &&
      query('.workspace[aria-busy=false]'), 'batch fixture')
    const hotkey = (key, ctrlKey=false) =>
      query('canvas').dispatchEvent(new KeyboardEvent('keydown',{key,ctrlKey,bubbles:true,cancelable:true}))
    const modified = (name, flags) => {
      const point = {...labels.get(name),...flags}
      pointer('pointerdown',point)
      pointer('pointerup',point)
    }
    const dragBetween=(a,b)=>{
      pointer('pointerdown',a)
      pointer('pointermove',b)
      pointer('pointerup',b)
    }
    const sizeIs = count=>query('.selection-strip b')?.textContent==='已选 '+count+' 项'
    if(!query('.layout-toggle').textContent.includes('智能布局'))throw Error('layout leaked between projects')
    const refreshBefore=await statusRequests()
    for(const mode of ['vertical','compact','mixed','horizontal','auto']){
      await switchLayout(mode)
      if(!sampleNames.every(n=>visibleLabels.has(n)))throw Error('layout hid a sibling in '+mode)
      if(mode==='vertical'){
        const row=sampleNames.map(n=>labels.get(n))
        if(new Set(row.map(p=>p.clientX)).size!==row.length||new Set(row.map(p=>p.clientY)).size!==1)
          throw Error('vertical layout did not place all files and folders side by side')
      }
    }
    if((await statusRequests()).refresh!==refreshBefore.refresh)throw Error('layout triggered a scan')
    const sorted=[...sampleNames].sort((a,b)=>labels.get(a).clientY-labels.get(b).clientY)
    const topPoint=labels.get(sorted[0]),bottomPoint=labels.get(sorted.at(-1))
    dragBetween({clientX:topPoint.clientX-72,clientY:topPoint.clientY-30},
      {clientX:bottomPoint.clientX+40,clientY:bottomPoint.clientY+30})
    await until(()=>sizeIs(4),'box selection')
    await switchLayout('compact')
    if(!sizeIs(4))throw Error('switch cleared selection')
    await switchLayout('auto')
    if(!sizeIs(4))throw Error('automatic layout cleared selection')
    result.smartLayout=true
    modified('分组甲.txt',{ctrlKey:true})
    await until(()=>sizeIs(3),'toggle an item')
    hotkey('Escape')
    modified(sorted[0],{ctrlKey:true})
    modified(sorted.at(-1),{shiftKey:true})
    await until(()=>sizeIs(4),'shift sibling range')
    hotkey('Escape')
    const selectPair=async()=>{
      modified('分组甲.txt',{ctrlKey:true})
      modified('分组乙.txt',{ctrlKey:true})
      await until(()=>sizeIs(2),'select two siblings')
    }
    await selectPair()
    // A secondary click can generate contextmenu before or after pointerup,
    // depending on the WebView. Dragging must never alter the group.
    const rightEvent=(type,pos)=>pointer(type,{...pos,button:type==='pointermove'?-1:2,
      buttons:type==='pointerup'?0:2,pointerType:'mouse'})
    const nativeMenu=pos=>query('canvas').dispatchEvent(new MouseEvent('contextmenu',
      {...pos,button:2,bubbles:true,cancelable:true}))
    const offset=(point,x,y)=>({clientX:point.clientX+x,clientY:point.clientY+y})
    const surface=query('canvas').getBoundingClientRect()
    const panOrigin={clientX:surface.right-95,clientY:surface.top+118}
    const marker='分组甲.txt'
    await waitForNodeLayout(marker)
    const panMap=async (from,dx,dy,early)=>{
      const before=labels.get(marker),end=offset(from,dx,dy)
      rightEvent('pointerdown',from)
      if(early)nativeMenu(from)
      rightEvent('pointermove',end)
      rightEvent('pointerup',end)
      if(!early)nativeMenu(end)
      await until(()=>Math.abs(labels.get(marker).clientX-before.clientX-dx)<1 &&
        Math.abs(labels.get(marker).clientY-before.clientY-dy)<1,'right drag viewport')
      if(query('.node-menu,.modal,.pending-line,.marquee')||!sizeIs(2))throw Error('pan changed group or opened menu')
    }
    await panMap(panOrigin,36,19,false)
    await panMap(labels.get('移动位置'),-36,-19,true)
    const here=labels.get(marker)
    rightEvent('pointerdown',here)
    rightEvent('pointermove',offset(here,15,0))
    rightEvent('pointermove',here)
    rightEvent('pointerup',here)
    nativeMenu(here)
    await Promise.resolve()
    if(query('.node-menu')||!sizeIs(2))throw Error('return drag became a click')
    rightEvent('pointerdown',here)
    hotkey('Escape')
    rightEvent('pointerup',here)
    nativeMenu(here)
    await Promise.resolve()
    if(query('.node-menu')||!sizeIs(2))throw Error('cancelled right click opened menu')
    rightEvent('pointerdown',here)
    rightEvent('pointerup',offset(here,2,1))
    nativeMenu(here)
    await until(()=>query('.node-menu .menu-cut')&&sizeIs(2),'right click on selected node after pan')
    hotkey('Escape')
    await until(()=>!query('.node-menu'),'dismiss group menu')
    rightEvent('pointerdown',here)
    nativeMenu(here)
    await new Promise(r=>requestAnimationFrame(r))
    if(query('.node-menu'))throw Error('menu opened before right release')
    rightEvent('pointerup',here)
    await until(()=>query('.node-menu .menu-cut')&&sizeIs(2),'early menu deferred until release')
    hotkey('Escape')
    await until(()=>!query('.node-menu'),'dismiss deferred menu')
    result.rightPan=true
    hotkey('Delete')
    await until(()=>query('.transfer-review .transfer-submit.danger'), 'full batch trash review')
    hotkey('Escape')
    await until(()=>!query('.modal'),'cancel batch deletion')
    dragBetween(labels.get('分组乙.txt'),labels.get('移动位置'))
    await until(()=>query('.transfer-title')?.textContent.includes('移动 2 项'),'drag group review')
    hotkey('Escape')
    await until(()=>!query('.modal'),'cancel group move')
    const pasteAt=async (name,op)=>{
      const action=op==='移动'?'剪切':'复制'
      await until(()=>query('.workspace:not([inert])')&&query('.toast')?.textContent.includes('已'+action+' 2 项'), 'clipboard '+action)
      singleClick(name)
      hotkey('v',true)
      await until(()=>query('.transfer-title')?.textContent.includes(op+' 2 项'), 'paste to '+name)
      query('.transfer-submit').click()
      await until(()=>!query('.modal')&&!query('.job-card')&&query('.toast')?.textContent.includes('已'+op+' 2 项'),op+' both')
    }
    hotkey('c',true)
    await pasteAt('副本位置','复制')
    await waitForNodeLayout('副本位置')
    singleClick('副本位置')
    await until(()=>!visibleLabels.has('分组甲 (2).txt')&&visibleLabels.has('分组乙.txt'),'fold copies')
    await waitForNodeLayout('分组乙.txt')
    hotkey('Escape')
    await selectPair()
    hotkey('x',true)
    await pasteAt('移动位置','移动')
    result.selectionTransfers=true
    query('.home-link').click()
    await until(()=>query('.open-root'),'close batch case')
  } catch (e) {result.error = String(e?.stack || e)}
  await window.__TAURI_INTERNALS__.invoke('test_result', result)
})()
