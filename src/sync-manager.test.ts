// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { BookView } from 'reader-core'
import { createSyncManager, timeAgo, type SyncDeps } from './sync-manager'

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))

describe('timeAgo', () => {
  it('says just now, minutes, hours and days', () => {
    const now = Date.now()
    expect(timeAgo(now)).toBe('just now')
    expect(timeAgo(now - 30 * 60_000)).toBe('30 min ago')
    expect(timeAgo(now - 3 * 3_600_000)).toBe('3 h ago')
    expect(timeAgo(now - 24 * 3_600_000)).toBe('yesterday')
    expect(timeAgo(now - 5 * 24 * 3_600_000)).toBe('5 days ago')
  })
})

describe('createSyncManager', () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="sync-bar" hidden><span id="sync-text"></span></div>'
    // No backend under jsdom: every bridge call fails, like Tauri's rejected promise.
    invokeMock.mockReset()
    invokeMock.mockImplementation(() => Promise.reject(new Error('no backend')))
  })

  const manager = (deps: Partial<SyncDeps> = {}) =>
    createSyncManager({ book: () => null, fingerprint: () => 'fp', syncOff: () => false, remembers: () => true, ...deps })
  const book = { view: { lastLocation: { cfi: 'a', fraction: 0.5 } } } as unknown as BookView

  it('hides the offer bar', () => {
    document.getElementById('sync-bar')!.hidden = false
    const sync = manager()
    sync.hide()
    expect(document.getElementById('sync-bar')!.hidden).toBe(true)
  })

  it('reset forgets the book without touching the backend', async () => {
    const sync = manager()
    sync.markDirty()
    sync.reset()
    // No book, nothing dirty: pushing resolves quietly, without invoking.
    await expect(sync.push()).resolves.toBeUndefined()
    expect(document.getElementById('sync-bar')!.hidden).toBe(true)
  })

  it('hands a moved position to the engine once', async () => {
    const sync = manager({ book: () => book })
    invokeMock.mockImplementation((command: string) => {
      if (command === 'sync_document') return Promise.resolve('doc1')
      if (command === 'sync_pull') return Promise.resolve({ offer: null, push: false })
      if (command === 'sync_queue_position') return Promise.resolve()
      throw new Error(`unexpected ${command}`)
    })
    await sync.pull()
    sync.markDirty()
    await sync.push()
    // Nothing moved since: the engine already has it.
    await sync.push()
    const queued = invokeMock.mock.calls.filter(call => call[0] === 'sync_queue_position')
    expect(queued).toEqual([['sync_queue_position', { document: 'doc1', fingerprint: 'fp', cfi: 'a', fraction: 0.5 }]])
  })

  it('hands the position over again when the engine could not take it', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const sync = manager({ book: () => book })
    let refuse = true
    invokeMock.mockImplementation((command: string) => {
      if (command === 'sync_document') return Promise.resolve('doc1')
      if (command === 'sync_pull') return Promise.resolve({ offer: null, push: false })
      if (command === 'sync_queue_position') return refuse ? Promise.reject(new Error('store busy')) : Promise.resolve()
      throw new Error(`unexpected ${command}`)
    })
    await sync.pull()
    sync.markDirty()
    await sync.push()
    refuse = false
    await sync.push()
    expect(invokeMock.mock.calls.filter(call => call[0] === 'sync_queue_position')).toHaveLength(2)
    warn.mockRestore()
  })

  it('sends no position while the window remembers none, but still offers another device\'s', async () => {
    let remembers = false
    const sync = manager({ book: () => book, remembers: () => remembers })
    invokeMock.mockImplementation((command: string) => {
      if (command === 'sync_document') return Promise.resolve('doc1')
      // The place saved here before the setting went off is newer than the server's.
      if (command === 'sync_pull') return Promise.resolve({ offer: { cfi: 'b', fraction: 0.7, device: 'Phone', time: Date.now() }, push: true })
      if (command === 'sync_queue_position') return Promise.resolve()
      throw new Error(`unexpected ${command}`)
    })
    const queued = () => invokeMock.mock.calls.filter(call => call[0] === 'sync_queue_position').length
    await sync.pull()
    expect(document.getElementById('sync-bar')!.hidden).toBe(false)
    sync.markDirty()
    await sync.push()
    expect(queued()).toBe(0)
    remembers = true
    await sync.push()
    expect(queued()).toBe(1)
  })

  it('sends the saved position, not the place on screen, when the server lags behind', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const sync = manager({ book: () => book })
    let refuse = true
    invokeMock.mockImplementation((command: string) => {
      if (command === 'sync_document') return Promise.resolve('doc1')
      if (command === 'sync_pull') return Promise.resolve({ offer: null, push: true })
      if (command === 'sync_queue_saved') return refuse ? Promise.reject(new Error('store busy')) : Promise.resolve()
      if (command === 'sync_queue_position') return Promise.resolve()
      throw new Error(`unexpected ${command}`)
    })
    const queued = () => invokeMock.mock.calls.filter(call => call[0].startsWith('sync_queue')).map(call => call[0])
    await sync.pull()
    await sync.push()
    refuse = false
    await sync.push()
    await sync.push()
    expect(queued()).toEqual(['sync_queue_saved', 'sync_queue_saved'])
    expect(invokeMock).toHaveBeenLastCalledWith('sync_queue_saved', { document: 'doc1', fingerprint: 'fp' })
    // A page turned: from now on the place on screen counts.
    await sync.pull()
    sync.markDirty()
    await sync.push()
    await sync.push()
    expect(queued().slice(2)).toEqual(['sync_queue_position'])
    warn.mockRestore()
  })

  it('stays quiet when progress sync is turned off', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const sync = manager({ syncOff: () => true })
    sync.markDirty()
    await expect(sync.pull()).resolves.toBeUndefined()
    await expect(sync.push()).resolves.toBeUndefined()
    expect(warn).not.toHaveBeenCalled()
    expect(document.getElementById('sync-bar')!.hidden).toBe(true)
    warn.mockRestore()
  })

  describe('jump', () => {
    /** Takes an offer of the place `cfi` at 70% in a two-section book whose `goTo` answers as given; `away` closes the book meanwhile. */
    const jumped = async (goTo: () => Promise<unknown>, away = false, cfi = 'b') => {
      const view = { book: { sections: [{}, {}] }, goTo: vi.fn(goTo), goToFraction: vi.fn(() => Promise.resolve()) }
      let open: BookView | null = { view } as unknown as BookView
      const sync = manager({ book: () => open })
      invokeMock.mockImplementation((command: string) => {
        if (command === 'sync_document') return Promise.resolve('doc1')
        if (command === 'sync_pull') return Promise.resolve({ offer: { cfi, fraction: 0.7, device: 'Phone', time: Date.now() }, push: false })
        throw new Error(`unexpected ${command}`)
      })
      await sync.pull()
      const jump = sync.jump()
      if (away) open = null
      await jump
      expect(view.goTo.mock.calls).toEqual(cfi ? [[cfi]] : [])
      return view.goToFraction.mock.calls
    }

    it('stays at the offered position when it is found', async () => {
      expect(await jumped(() => Promise.resolve({ index: 1 }))).toEqual([])
    })

    // foliate-js logs what went wrong and resolves with nothing.
    it('goes to the share read when the position leads nowhere', async () => {
      expect(await jumped(() => Promise.resolve(undefined))).toEqual([[0.7]])
    })

    // foliate-js stays where it is, and still answers with the section it looked for.
    it.each([-1, 2])('goes to the share read when the book has no section %i', async index => {
      expect(await jumped(() => Promise.resolve({ index }))).toEqual([[0.7]])
    })

    it('goes to the share read when the jump fails', async () => {
      expect(await jumped(() => Promise.reject(new Error('no such place')))).toEqual([[0.7]])
    })

    it('goes to the share read when the offer has no place', async () => {
      expect(await jumped(() => Promise.resolve({ index: 1 }), false, '')).toEqual([[0.7]])
    })

    it('leaves a book closed meanwhile alone', async () => {
      expect(await jumped(() => Promise.resolve(undefined), true)).toEqual([])
    })
  })

  it('pull and jump resolve quietly with no book', async () => {
    const sync = manager()
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    await expect(sync.pull()).resolves.toBeUndefined()
    await expect(sync.jump()).resolves.toBeUndefined()
    expect(document.getElementById('sync-bar')!.hidden).toBe(true)
    warn.mockRestore()
  })
})
