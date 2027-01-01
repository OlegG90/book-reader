// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest'
import { DEFAULT_APPEARANCE } from 'reader-core'
import { createAppearancePanel, createSettingsPage, type ModuleInfo, type PanelValues } from './settings-panel'

const initial: PanelValues = { ...DEFAULT_APPEARANCE, disabledModules: [], savePositions: true, offerLibrary: true, libraryToTray: false, pureBlack: false, volumeKeys: false, brightnessSwipe: true, swipePanels: true, swipePages: true, booksWifiOnly: true, historyLength: 3, uiFont: 'classic' }

const buttonIn = (host: HTMLElement) => (text: string) => {
  const found = [...host.querySelectorAll('button')].find(b => b.textContent === text)
  if (!found) throw new Error(`no button "${text}"`)
  return found
}

function appearance(extras = {}) {
  const host = document.createElement('aside')
  const onChange = vi.fn()
  const panel = createAppearancePanel(host, initial, onChange, extras)
  return { host, onChange, panel, button: buttonIn(host) }
}

function page(found: Promise<{ latest: string; newer: boolean }> = Promise.resolve({ latest: '0.7.0', newer: false })) {
  const host = document.createElement('section')
  const onChange = vi.fn()
  const actions = {
    toggleModule: vi.fn(),
    clearHistory: vi.fn(),
    toggleFileTypes: vi.fn(),
    connectCloud: vi.fn(),
    disconnectCloud: vi.fn(),
    connectWebdav: vi.fn(() => Promise.resolve()),
    changeLibrary: vi.fn(),
    organizeLibrary: vi.fn(),
    checkDevices: vi.fn(),
    forgetDevices: vi.fn(),
    openSection: vi.fn(),
    sectionShown: vi.fn(),
    close: vi.fn(),
    openRepository: vi.fn(),
    checkForUpdate: vi.fn(() => found),
    openLatestRelease: vi.fn(),
  }
  const panel = createSettingsPage(host, initial, onChange, actions)
  return { host, onChange, actions, panel, button: buttonIn(host) }
}

describe('appearance panel (Aa)', () => {
  it('reports value changes', () => {
    const { host, onChange, button } = appearance()
    button('Dark').click()
    expect(onChange).toHaveBeenCalledWith({ theme: 'dark' })

    const font = host.querySelector('select')
    if (!font) throw new Error('no font select')
    font.value = 'Calibri'
    font.dispatchEvent(new Event('change'))
    expect(onChange).toHaveBeenCalledWith({ font: 'Calibri' })

    button('A+').click()
    expect(onChange).toHaveBeenCalledWith({ fontSize: initial.fontSize + 1 })
  })

  it('marks the current theme on show', () => {
    const { panel, button } = appearance()
    panel.show({ ...initial, theme: 'sepia' })
    expect(button('Sepia').getAttribute('aria-pressed')).toBe('true')
    expect(button('Dark').getAttribute('aria-pressed')).toBe('false')
  })

  it('offers a black page with the themes that can be dark', () => {
    const { host, onChange, panel } = appearance()
    const box = host.querySelector<HTMLInputElement>('.check input')
    const row = box?.closest<HTMLElement>('.check')
    if (!box || !row) throw new Error('no "Pure black"')
    for (const [theme, hidden] of [['dark', false], ['system', false], ['light', true], ['sepia', true]] as const) {
      panel.show({ ...initial, theme })
      expect(row.hidden).toBe(hidden)
    }
    box.checked = true
    box.dispatchEvent(new Event('change'))
    expect(onChange).toHaveBeenCalledWith({ pureBlack: true })
    panel.show({ ...initial, pureBlack: true })
    expect(box.checked).toBe(true)
  })

  it("offers the book's mode and all settings when asked to", () => {
    const flow = vi.fn()
    const allSettings = vi.fn()
    const { panel, button } = appearance({ flow, allSettings })
    panel.show(initial, { flow: 'paginated', fixedLayout: false, zoom: 'fit-page' })
    expect(button('Paginated').getAttribute('aria-pressed')).toBe('true')
    button('Scrolled').click()
    expect(flow).toHaveBeenCalledWith('scrolled')
    button('All settings…').click()
    expect(allSettings).toHaveBeenCalledOnce()
    // The phone has no keyboard to press them on.
    expect(button('All settings…').nextElementSibling?.classList.contains('desktop-only')).toBe(true)
  })

  it('has no mode buttons without a book', () => {
    const { panel, button } = appearance({ flow: vi.fn() })
    panel.show(initial)
    expect(button('Paginated').disabled).toBe(true)
  })

  it('scales a fixed-layout book instead of offering font, spacing and flow', () => {
    const zoom = { fit: vi.fn(), step: vi.fn() }
    const { host, panel, button } = appearance({ flow: vi.fn(), zoom })
    const fieldOf = (label: string) => [...host.querySelectorAll('.field')].find(f => f.querySelector('.label')?.textContent === label)
    const fontRow = host.querySelector('.font-row') as HTMLElement

    panel.show(initial, { flow: 'paginated', fixedLayout: true, zoom: 'fit-page' })
    expect(fontRow.hidden).toBe(true)
    expect((fieldOf('Line spacing') as HTMLElement).hidden).toBe(true)
    expect((fieldOf('Line length') as HTMLElement).hidden).toBe(true)
    expect((fieldOf('Zoom') as HTMLElement).hidden).toBe(false)
    expect(button('Fit page').getAttribute('aria-pressed')).toBe('true')

    button('Fit width').click()
    expect(zoom.fit).toHaveBeenCalledWith('fit-width')
    button('+').click()
    expect(zoom.step).toHaveBeenCalledWith(1)
    button('−').click()
    expect(zoom.step).toHaveBeenCalledWith(-1)

    panel.show(initial, { flow: 'paginated', fixedLayout: true, zoom: 1.25 })
    expect(button('Fit page').getAttribute('aria-pressed')).toBe('false')
    expect(fieldOf('Zoom')?.querySelector('output')?.textContent).toBe('125%')

    panel.show(initial, { flow: 'paginated', fixedLayout: false, zoom: 'fit-page' })
    expect(fontRow.hidden).toBe(false)
    expect((fieldOf('Zoom') as HTMLElement).hidden).toBe(true)
  })

  it('leaves out the mode and the link by default', () => {
    const { host } = appearance()
    expect(host.textContent).not.toContain('Paginated')
    expect(host.textContent).not.toContain('All settings')
  })
})

const fakeModules: ModuleInfo[] = [
  { id: 'format:epub', kind: 'format', label: 'X-Epub', hint: 'X-Epub books.', extensions: ['epub'], needsNetwork: false, optional: true, enabled: true },
  { id: 'format:fb2', kind: 'format', label: 'X-Fb2', hint: 'X-Fb2 books.', extensions: ['fb2'], needsNetwork: false, optional: true, enabled: false },
  { id: 'capability:catalogs', kind: 'capability', label: 'X-Catalogs', hint: 'X-Browse.', extensions: [], needsNetwork: true, optional: true, enabled: true },
  { id: 'capability:file-types', kind: 'capability', label: 'X-Types', hint: 'X-Open.', extensions: [], needsNetwork: false, optional: false, enabled: true },
  { id: 'capability:dropbox', kind: 'capability', label: 'X-Dropbox', hint: 'X-Cloud.', extensions: [], needsNetwork: true, optional: true, enabled: false },
]

function moduleBox(host: HTMLElement, label: string) {
  const row = [...host.querySelectorAll('label.row')].find(l => l.textContent?.includes(label))
  const box = row?.querySelector('input')
  if (!box) throw new Error(`no module "${label}"`)
  return box as HTMLInputElement
}

function sectionStrip(host: HTMLElement) {
  const strip = host.querySelector<HTMLElement>('.sections')
  if (!strip) throw new Error('no section strip')
  return strip
}

function stubStrip(strip: HTMLElement, metrics: { scrollWidth: number; clientWidth: number; scrollLeft?: number }) {
  Object.defineProperties(strip, {
    scrollWidth: { value: metrics.scrollWidth, configurable: true },
    clientWidth: { value: metrics.clientWidth, configurable: true },
  })
  strip.scrollLeft = metrics.scrollLeft ?? 0
  strip.dispatchEvent(new Event('scroll'))
}

function stripArrows(host: HTMLElement) {
  const [prev, next] = [...host.querySelectorAll<HTMLButtonElement>('.sections-arrow')]
  if (!prev || !next) throw new Error('no strip arrows')
  return { prev, next }
}

describe('section strip arrows', () => {
  it('stays hidden when every section fits', () => {
    const { host } = page()
    stubStrip(sectionStrip(host), { scrollWidth: 300, clientWidth: 300 })
    const { prev, next } = stripArrows(host)
    expect(prev.hidden).toBe(true)
    expect(next.hidden).toBe(true)
  })

  it('shows an arrow on each edge that hides more sections', () => {
    const { host } = page()
    const strip = sectionStrip(host)
    stubStrip(strip, { scrollWidth: 600, clientWidth: 300, scrollLeft: 0 })
    let arrows = stripArrows(host)
    expect(arrows.prev.hidden).toBe(true)
    expect(arrows.next.hidden).toBe(false)
    stubStrip(strip, { scrollWidth: 600, clientWidth: 300, scrollLeft: 150 })
    arrows = stripArrows(host)
    expect(arrows.prev.hidden).toBe(false)
    expect(arrows.next.hidden).toBe(false)
    stubStrip(strip, { scrollWidth: 600, clientWidth: 300, scrollLeft: 300 })
    arrows = stripArrows(host)
    expect(arrows.prev.hidden).toBe(false)
    expect(arrows.next.hidden).toBe(true)
  })

  it('scrolls the strip when an arrow is pressed', () => {
    const { host } = page()
    const strip = sectionStrip(host)
    stubStrip(strip, { scrollWidth: 600, clientWidth: 300, scrollLeft: 0 })
    const scrollBy = vi.fn()
    strip.scrollBy = scrollBy
    const { prev, next } = stripArrows(host)
    next.click()
    expect(scrollBy).toHaveBeenCalledWith(expect.objectContaining({ left: 240 }))
    stubStrip(strip, { scrollWidth: 600, clientWidth: 300, scrollLeft: 300 })
    prev.click()
    expect(scrollBy).toHaveBeenCalledWith(expect.objectContaining({ left: -240 }))
  })

  it('rechecks when a tab hides', () => {
    const { host, panel } = page()
    const strip = sectionStrip(host)
    stubStrip(strip, { scrollWidth: 600, clientWidth: 300, scrollLeft: 0 })
    expect(stripArrows(host).next.hidden).toBe(false)
    stubStrip(strip, { scrollWidth: 300, clientWidth: 300, scrollLeft: 0 })
    panel.setSectionVisible('catalogs', false)
    expect(stripArrows(host).next.hidden).toBe(true)
  })
})

describe('modules section', () => {
  it('renders the backend modules grouped by kind', () => {
    const { host, panel } = page()
    panel.showSection('system')
    panel.setModules(fakeModules)
    // Group titles are the page's chrome; module names come from the backend.
    expect(host.textContent).toContain('Formats')
    expect(host.textContent).toContain('Capabilities')
    expect(host.textContent).toContain('X-Epub')
    expect(host.textContent).toContain('X-Fb2 books.')
    expect(moduleBox(host, 'X-Epub').checked).toBe(true)
    expect(moduleBox(host, 'X-Fb2').checked).toBe(false)
    expect(moduleBox(host, 'X-Dropbox').checked).toBe(false)
  })

  it('toggles a module off and back on', () => {
    const { host, actions, panel } = page()
    panel.setModules(fakeModules)
    const box = moduleBox(host, 'X-Epub')
    box.checked = false
    box.dispatchEvent(new Event('change'))
    expect(actions.toggleModule).toHaveBeenCalledWith('format:epub', true)
    box.checked = true
    box.dispatchEvent(new Event('change'))
    expect(actions.toggleModule).toHaveBeenCalledWith('format:epub', false)
  })

  it('locks a built-in module', () => {
    const { host, panel } = page()
    panel.setModules(fakeModules)
    expect(moduleBox(host, 'X-Types').disabled).toBe(true)
    expect(host.textContent).toContain('Built in')
  })

  it('follows disabledModules on show', () => {
    const { host, panel } = page()
    panel.setModules(fakeModules.map(m => ({ ...m, enabled: true })))
    panel.show({ ...initial, disabledModules: ['format:epub'] })
    expect(moduleBox(host, 'X-Epub').checked).toBe(false)
    expect(moduleBox(host, 'X-Fb2').checked).toBe(true)
  })

  it('is the last part of System', () => {
    const { host } = page()
    expect(host.querySelector('#settings-system')?.lastElementChild?.querySelector('h3')?.textContent).toBe('Modules')
  })

  it('is folded at first, and stays unfolded when a module is switched', () => {
    const { host, panel } = page()
    const modules = host.querySelector<HTMLDetailsElement>('details.modules')!
    panel.setModules(fakeModules)
    expect(modules.open).toBe(false)
    modules.open = true
    panel.setModules(fakeModules)
    expect(modules.open).toBe(true)
  })
})

describe('settings page', () => {
  it('has the appearance and the reading switches', () => {
    const { host, onChange, button } = page()
    button('Light').click()
    expect(onChange).toHaveBeenCalledWith({ theme: 'light' })
    const remember = [...host.querySelectorAll('label')].find(l => l.textContent?.includes('Remember reading position'))
    const box = remember?.querySelector('input')
    if (!box) throw new Error('no "Remember reading position"')
    box.checked = false
    box.dispatchEvent(new Event('change'))
    expect(onChange).toHaveBeenCalledWith({ savePositions: false })
  })

  it('toggles books-only-on-Wi-Fi', () => {
    const { host, onChange } = page()
    const remember = [...host.querySelectorAll('label')].find(l => l.textContent?.includes('Sync books only on Wi-Fi'))
    const box = remember?.querySelector('input')
    if (!box) throw new Error('no "Sync books only on Wi-Fi"')
    box.checked = false
    box.dispatchEvent(new Event('change'))
    expect(onChange).toHaveBeenCalledWith({ booksWifiOnly: false })
  })

  it('forwards the action buttons', () => {
    const { actions, button, panel } = page()
    button('Clear history').click()
    expect(actions.clearHistory).toHaveBeenCalledOnce()
    button('Register').click()
    expect(actions.toggleFileTypes).toHaveBeenCalledOnce()
    button('Connect').click()
    expect(actions.connectCloud).toHaveBeenCalledWith('dropbox')
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: null }])
    button('Disconnect').click()
    expect(actions.disconnectCloud).toHaveBeenCalledWith('dropbox')
    button('Change…').click()
    expect(actions.changeLibrary).toHaveBeenCalledOnce()
    button('Organize…').click()
    expect(actions.organizeLibrary).toHaveBeenCalledOnce()
    button('← Back').click()
    expect(actions.close).toHaveBeenCalledOnce()
  })

  it('shows quiet devices in Sync and offers to forget them', () => {
    const { host, actions, button, panel } = page()
    const devicesRow = () => [...host.querySelectorAll('.row')].find(r => r.querySelector('.row-label')?.textContent === 'Old devices') as HTMLElement
    expect(devicesRow().hidden).toBe(true)
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: null }])
    expect(devicesRow().hidden).toBe(false)
    panel.showSection('sync')
    expect(actions.checkDevices).toHaveBeenCalledOnce()
    expect(button('Forget…').disabled).toBe(true)
    const phone = { id: 'phone', name: 'Book Reader on Android', last: 1 }
    panel.setQuietDevices([phone])
    expect(devicesRow().textContent).toContain('One device has written nothing')
    button('Forget…').click()
    expect(actions.forgetDevices).toHaveBeenCalledWith([phone])
    panel.setQuietDevices([])
    expect(button('Forget…').disabled).toBe(true)
  })

  it('groups the System rows into Library, History and Modules', () => {
    const { host, panel } = page()
    panel.showSection('system')
    const section = host.querySelector('#settings-system')
    if (!section) throw new Error('no system section')
    const groups = [...section.querySelectorAll('.group')]
    expect(groups.map(g => g.querySelector('h3')?.textContent)).toEqual(['Library', 'History', 'Modules'])
    const rowsOf = (title: string) => {
      const found = groups.find(g => g.querySelector('h3')?.textContent === title)
      if (!found) throw new Error(`no group "${title}"`)
      return [...found.querySelectorAll('.row-label')].map(l => l.textContent)
    }
    expect(rowsOf('Library')).toEqual(['Library folder', 'Offer to add books opened from elsewhere', 'Close the library to the tray'])
    expect(rowsOf('History')).toEqual(['Continue reading', 'History'])
  })

  it('orders the tabs Reading, Catalog servers, Sync, System, Shortcuts, About', () => {
    const { host } = page()
    expect([...host.querySelectorAll('[role="tab"]')].map(t => t.textContent)).toEqual(['Reading', 'Catalog servers', 'Sync', 'System', 'Shortcuts', 'About'])
  })

  it('has its own Sync tab: the clouds, KOSync, the Wi-Fi rule and old devices', () => {
    const { host, panel } = page()
    panel.setOnPhone(true)
    const section = host.querySelector('#settings-sync')
    if (!section) throw new Error('no sync section')
    expect([...section.querySelectorAll('.row-label')].map(l => l.textContent)).toEqual(['Dropbox', 'OneDrive', 'Google Drive', 'WebDAV', 'Sync folder', 'KOSync', 'Sync books only on Wi-Fi', 'Old devices'])
  })

  /** The Sync tab's status line, without its Modules… button. */
  const syncStatus = (host: HTMLElement) => host.querySelector('.sync-status span')?.textContent
  const syncTab = (host: HTMLElement) => [...host.querySelectorAll<HTMLElement>('[role="tab"]')].find(t => t.textContent === 'Sync')

  it('says what syncs and through what', () => {
    const { host, panel } = page()
    expect(syncStatus(host)).toBe('Nothing syncs yet: connect a cloud, or mark a catalog "sync".')
    expect(rowByLabel(host, 'KOSync').hint).toBe('No catalog is marked "sync" in Catalog servers.')
    panel.setSyncSources(['Calibre'])
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: null }, { id: 'google', connected: true, lastError: null }])
    expect(syncStatus(host)).toBe('Syncs through Dropbox, Google Drive and Calibre.')
    expect(rowByLabel(host, 'KOSync').hint).toBe('Reading positions sync through Calibre, marked "sync" in Catalog servers.')
    expect(host.querySelector<HTMLElement>('.sync-status button')?.hidden).toBe(true)
  })

  it('sends Catalog servers… and Modules… through the navigation, Modules… to its place in System', () => {
    const { host, panel, actions, button } = page()
    button('Catalog servers…').click()
    expect(actions.openSection).toHaveBeenCalledWith('catalogs')
    panel.show({ ...initial, disabledModules: ['capability:progress-sync'] })
    const scrolled = vi.fn()
    host.querySelector('.modules')!.scrollIntoView = scrolled
    button('Modules…').click()
    expect(actions.openSection).toHaveBeenLastCalledWith('system')
    expect(scrolled).toHaveBeenCalled()
    expect(host.querySelector<HTMLDetailsElement>('details.modules')!.open).toBe(true)
  })

  it('with every cloud turned off, points to Modules', () => {
    const { host, panel } = page()
    panel.show({ ...initial, disabledModules: ['capability:dropbox', 'capability:onedrive', 'capability:googledrive'] })
    expect(syncStatus(host)).toBe('Nothing syncs yet: mark a catalog "sync", or turn a cloud on.')
    expect(host.querySelector<HTMLElement>('.sync-status button')?.hidden).toBe(false)
    panel.setSyncSources(['Calibre'])
    expect(syncStatus(host)).toBe('Syncs through Calibre.')
    expect(host.querySelector<HTMLElement>('.sync-status button')?.hidden).toBe(true)
  })

  it('with progress sync off, keeps the list of catalogs syncing and hides KOSync and the Wi-Fi rule', () => {
    const { host, panel } = page()
    panel.setOnPhone(true)
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: null }])
    panel.show({ ...initial, disabledModules: ['capability:progress-sync'] })
    expect(syncStatus(host)).toBe('Progress sync is turned off: reading positions, corrections and books stay on this device; the list of catalogs still syncs.')
    expect(host.querySelector<HTMLElement>('.sync-status button')?.hidden).toBe(false)
    expect(rowByLabel(host, 'Dropbox').hint).toBe('The list of catalogs syncs through it.')
    expect(rowByLabel(host, 'OneDrive').row.hidden).toBe(false)
    expect(rowByLabel(host, 'KOSync').row.hidden).toBe(true)
    expect(rowByLabel(host, 'Sync books only on Wi-Fi').row.hidden).toBe(true)
  })

  it('with catalogs off, hides KOSync and leaves the list of catalogs out', () => {
    const { host, panel } = page()
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: null }])
    panel.show({ ...initial, disabledModules: ['capability:catalogs'] })
    expect(rowByLabel(host, 'Dropbox').hint).toBe('Reading positions, corrections and books sync through it.')
    expect(rowByLabel(host, 'KOSync').row.hidden).toBe(true)
    expect(syncStatus(host)).toBe('Syncs through Dropbox.')
  })

  it('with progress sync and catalogs off, keeps only the logins to forget', () => {
    const { host, panel } = page()
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: null }])
    panel.show({ ...initial, disabledModules: ['capability:progress-sync', 'capability:catalogs'] })
    expect(syncStatus(host)).toBe('Nothing syncs: progress sync and catalogs are turned off.')
    expect(rowByLabel(host, 'Dropbox').hint).toBe('Nothing syncs through it while progress sync and catalogs are turned off.')
    expect(rowByLabel(host, 'Dropbox').button.textContent).toBe('Disconnect')
    expect(rowByLabel(host, 'OneDrive').row.hidden).toBe(true)
    expect(syncTab(host)?.hidden).toBe(false)
  })

  it('hides the Sync tab with nothing left to show, moving to System if it was open', () => {
    const { host, panel, actions } = page()
    panel.showSection('sync')
    panel.show({ ...initial, disabledModules: ['capability:progress-sync', 'capability:catalogs'] })
    expect(syncTab(host)?.hidden).toBe(true)
    expect(actions.sectionShown).toHaveBeenCalledWith('sync', false)
    expect(actions.openSection).toHaveBeenCalledWith('system')
    panel.show(initial)
    expect(syncTab(host)?.hidden).toBe(false)
    expect(actions.sectionShown).toHaveBeenLastCalledWith('sync', true)
  })

  /** A row in the settings by its label, such as a cloud's in Settings › Sync. */
  const rowByLabel = (host: HTMLElement, label: string) => {
    const found = [...host.querySelectorAll<HTMLElement>('.row')].find(r => r.querySelector('.row-label')?.textContent === label)
    if (!found) throw new Error(`no row "${label}"`)
    return { row: found, button: found.querySelector('button') as HTMLButtonElement, hint: found.querySelector('.hint')?.textContent }
  }

  it('connects any cloud, beside the ones already connected', () => {
    const { host, panel, actions } = page()
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: null }])
    const google = rowByLabel(host, 'Google Drive')
    expect(google.button.disabled).toBe(false)
    google.button.click()
    expect(actions.connectCloud).toHaveBeenCalledWith('google')
  })

  it('locks a cloud whose module is off, but still lets it disconnect', () => {
    const { host, panel } = page()
    panel.show({ ...initial, disabledModules: ['capability:googledrive'] })
    expect(rowByLabel(host, 'Google Drive').button.disabled).toBe(true)
    expect(rowByLabel(host, 'Google Drive').hint).toBe('Turn on Google Drive in Modules to connect.')
    panel.setClouds([{ id: 'google', connected: true, lastError: null }])
    expect(rowByLabel(host, 'Google Drive').button.textContent).toBe('Disconnect')
    expect(rowByLabel(host, 'Google Drive').button.disabled).toBe(false)
  })

  it('shows WebDAV and the sync folder only when the backend reports them', () => {
    const { host, panel } = page()
    expect(rowByLabel(host, 'WebDAV').row.hidden).toBe(true)
    expect(rowByLabel(host, 'Sync folder').row.hidden).toBe(true)
    panel.setClouds([
      { id: 'webdav', connected: true, lastError: null, detail: 'http://nas:5000/Sync (me)', space: [1024 ** 3, 4 * 1024 ** 4] },
      { id: 'folder', connected: false, lastError: null },
    ])
    expect(rowByLabel(host, 'WebDAV').hint).toBe('http://nas:5000/Sync (me). Reading positions, corrections, books and the list of catalogs sync through it. 1 GB of 4 TB used.')
    expect(rowByLabel(host, 'Sync folder').button.textContent).toBe('Choose…')
  })

  it('picks a sync folder through the connect action', () => {
    const { host, panel, actions } = page()
    panel.setClouds([{ id: 'folder', connected: false, lastError: null }])
    rowByLabel(host, 'Sync folder').button.click()
    expect(actions.connectCloud).toHaveBeenCalledWith('folder')
    expect(rowByLabel(host, 'Sync folder').hint).toBe('Choosing a folder…')
  })

  it('sets WebDAV up through its form, and shows why it failed', async () => {
    const { host, panel, actions } = page()
    panel.setClouds([{ id: 'webdav', connected: false, lastError: null }])
    const form = host.querySelector<HTMLFormElement>('.webdav-form')
    if (!form) throw new Error('no WebDAV form')
    expect(form.hidden).toBe(true)
    rowByLabel(host, 'WebDAV').button.click()
    expect(form.hidden).toBe(false)
    const [address, user, password] = [...form.querySelectorAll('input')]
    address.value = ' http://nas:5000/Sync '
    user.value = 'me'
    password.value = 'secret'
    vi.mocked(actions.connectWebdav).mockRejectedValueOnce('WebDAV list failed: 401')
    form.dispatchEvent(new Event('submit'))
    expect(actions.connectWebdav).toHaveBeenCalledWith({ address: 'http://nas:5000/Sync', user: 'me', password: 'secret' })
    await new Promise(resolve => setTimeout(resolve))
    expect(form.querySelector('.error')?.textContent).toBe('WebDAV list failed: 401')
    expect(form.hidden).toBe(false)
    form.dispatchEvent(new Event('submit'))
    await new Promise(resolve => setTimeout(resolve))
    expect(form.hidden).toBe(true)
    // The password is not kept in the page.
    expect(password.value).toBe('')
  })

  it('shows the library folder', () => {
    const { host, panel } = page()
    expect(host.textContent).toContain('Not chosen yet')
    panel.setLibraryFolder(String.raw`D:\Books`)
    expect(host.textContent).toContain(String.raw`D:\Books`)
  })

  it('shows each cloud\'s connection and last failure', () => {
    const { host, panel } = page()
    expect(rowByLabel(host, 'Dropbox').hint).toBe('Not connected')
    panel.setClouds([
      { id: 'dropbox', connected: true, lastError: 'Dropbox upload failed (401)' },
      { id: 'google', connected: true, lastError: null, space: [3.2 * 1024 ** 3, 15 * 1024 ** 3] },
    ])
    expect(rowByLabel(host, 'Dropbox').hint).toBe('Dropbox upload failed (401)')
    expect(rowByLabel(host, 'Google Drive').hint).toBe('Reading positions, corrections, books and the list of catalogs sync through it. 3.2 GB of 15 GB used.')
    expect(rowByLabel(host, 'OneDrive').hint).toBe('Not connected')
    expect(rowByLabel(host, 'OneDrive').button.disabled).toBe(false)
  })

  it('hides a cloud turned off in Modules unless it still has a login to forget', () => {
    const { host, panel } = page()
    panel.show({ ...initial, disabledModules: ['capability:dropbox'] })
    expect(rowByLabel(host, 'Dropbox').row.hidden).toBe(true)
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: 'Dropbox upload failed (401)' }])
    expect(rowByLabel(host, 'Dropbox').row.hidden).toBe(false)
    expect(rowByLabel(host, 'Dropbox').hint).toBe('Turned off in Modules; disconnect to forget the login.')
  })

  it('waits for the browser after Connect, until the state comes back', () => {
    const { host, panel, actions } = page()
    rowByLabel(host, 'Dropbox').button.click()
    expect(actions.connectCloud).toHaveBeenCalledWith('dropbox')
    expect(rowByLabel(host, 'Dropbox').hint).toBe('Waiting for the browser…')
    expect(rowByLabel(host, 'Dropbox').button.disabled).toBe(true)
    panel.setClouds([{ id: 'dropbox', connected: true, lastError: null }])
    expect(rowByLabel(host, 'Dropbox').button.textContent).toBe('Disconnect')
  })

  it('shows the file-type registration state', () => {
    const { host, panel, button } = page()
    panel.setFileTypesRegistered(true)
    expect(host.textContent).toContain('Registered for .epub, .fb2, .fbz and .pdf')
    expect(button('Unregister')).toBeDefined()
    panel.setFileTypesRegistered(false)
    expect(host.textContent).toContain('Not registered')
    expect(button('Register')).toBeDefined()
  })

  it('hides the capability rows', () => {
    const { button, panel } = page()
    panel.setOrganizeVisible(false)
    expect(button('Organize…').hidden).toBe(true)
    panel.setOrganizeVisible(true)
    expect(button('Organize…').hidden).toBe(false)
    panel.setFileTypesVisible(false)
    expect(button('Register').closest<HTMLElement>('.row')?.hidden).toBe(true)
    panel.setFileTypesVisible(true)
    expect(button('Register').closest<HTMLElement>('.row')?.hidden).toBe(false)
    panel.setUpdatesVisible(false)
    expect(button('Check for updates').closest<HTMLElement>('.row')?.hidden).toBe(true)
    panel.setUpdatesVisible(true)
    expect(button('Check for updates').closest<HTMLElement>('.row')?.hidden).toBe(false)
  })

  it('hides a section tab', () => {
    const { button, panel } = page()
    panel.setSectionVisible('catalogs', false)
    expect(button('Catalog servers').hidden).toBe(true)
    panel.setSectionVisible('catalogs', true)
    expect(button('Catalog servers').hidden).toBe(false)
  })

  it('shows one section at a time, as tabs', () => {
    const { host, panel, button } = page()
    const shown = () => [...host.querySelectorAll<HTMLElement>('.section')].filter(s => !s.hidden).map(s => s.id)
    expect(shown()).toEqual(['settings-reading'])
    panel.showSection('catalogs')
    expect(shown()).toEqual(['settings-catalogs'])
    expect(button('Catalog servers').getAttribute('aria-selected')).toBe('true')
    button('System').click()
    expect(shown()).toEqual(['settings-system'])
    expect(button('Catalog servers').getAttribute('aria-selected')).toBe('false')
  })

  it('sets how many books Continue reading shows', () => {
    const { host, onChange, panel } = page()
    const select = host.querySelector<HTMLSelectElement>('select[aria-label="Books in Continue reading"]')
    if (!select) throw new Error('no history length')
    expect(select.value).toBe('3')
    select.value = '5'
    select.dispatchEvent(new Event('change'))
    expect(onChange).toHaveBeenCalledWith({ historyLength: 5 })
    panel.show({ ...initial, historyLength: 1 })
    expect(select.value).toBe('1')
  })

  it('opens the repository from About', () => {
    const { actions, button } = page()
    button('Open on GitHub').click()
    expect(actions.openRepository).toHaveBeenCalled()
  })

  it('says when this is the latest version', async () => {
    const { host, button } = page()
    button('Check for updates').click()
    await vi.waitFor(() => expect(host.textContent).toContain('This is the latest version.'))
    expect(button('Open the release').hidden).toBe(true)
  })

  it('offers the release page for a newer version', async () => {
    const { host, actions, button } = page(Promise.resolve({ latest: '0.8.0', newer: true }))
    button('Check for updates').click()
    await vi.waitFor(() => expect(host.textContent).toContain('Version 0.8.0 is out.'))
    button('Open the release').click()
    expect(actions.openLatestRelease).toHaveBeenCalled()
  })

  it('shows why the check failed', async () => {
    const { host, button } = page(Promise.reject('Cannot reach GitHub: check the connection'))
    button('Check for updates').click()
    await vi.waitFor(() => expect(host.textContent).toContain('Cannot reach GitHub'))
    expect(button('Check for updates').disabled).toBe(false)
  })
})
