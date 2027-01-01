// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest'

/** What the backend answers: the window's book (null on the library screen). */
let current: unknown = null
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (command: string) => {
    if (command === 'current_book') return current
    if (command === 'read_book') return new ArrayBuffer(0)
    if (command === 'get_bookmarks' || command === 'get_corrections') return []
    if (command === 'sync_document') return 'doc'
    return command === 'sync_pull' ? { offer: null, push: false } : null
  }),
}))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }))
vi.mock('reader-core/foliate-js/ui/tree.js', () => ({ createTOCView: vi.fn(() => ({ element: document.createElement('div'), setCurrentHref: vi.fn() })) }))
vi.mock('./platform', () => ({ setReading: vi.fn(), keyHint: (title: string) => title }))
/** The book being laid out: settles when the test says so; its events go to `events`. */
let settle: (view: unknown) => void = () => {}
let events: { relocate(location: unknown): void } = { relocate: () => {} }
vi.mock('reader-core', async original => ({
  ...(await original<typeof import('reader-core')>()),
  BookView: {
    open: vi.fn((_stage: unknown, _source: unknown, _options: unknown, handlers: typeof events) => {
      events = handlers
      return new Promise(done => (settle = done))
    }),
  },
}))

const { createReadingView } = await import('./reading-view')

const IDS = 'bookmark-button bookmark-count bookmark-list bookmarks-empty correct-button correction-count correction-list corrections-empty bottombar error progress progress-chapter progress-done progress-fill progress-knob progress-ticks progress-where stage start toc-author toc-title toc-tree topbar-author topbar-book sync-bar sync-text'

/** A reading view over the page's elements, recording when it shows the library. */
function setup(settings: { savePositions?: boolean } = {}) {
  document.body.innerHTML = IDS.split(' ')
    .map(id => `<div id="${id}"></div>`)
    .join('')
  const library = vi.fn(async () => {})
  const reading = createReadingView({
    getSettings: () => ({ flow: 'paginated', swipePages: true, savePositions: true, offerLibrary: false, disabledModules: [], ...settings }) as never,
    settingsReady: Promise.resolve(),
    currentBookStyle: () => ({}) as never,
    showLibraryScreen: library,
    showOpenError: vi.fn(),
    showError: vi.fn(),
    onKey: vi.fn(),
    onPointer: vi.fn(),
    toggleTopbar: vi.fn(),
    scrimlessOpen: () => false,
    closePanels: vi.fn(),
    updateTopbarButtons: vi.fn(),
    showOffer: vi.fn(),
    hideOffer: vi.fn(),
    clearErrors: vi.fn(),
    setTitle: vi.fn(),
    embedSettings: vi.fn(),
    endSelection: vi.fn(),
    setChrome: vi.fn(),
  })
  return { reading, library }
}

/** A laid-out book showing `place`, with the renderer that tells why it relocates. */
const laidOut = (place: { cfi: string }, renderer = new EventTarget()) =>
  ({ setMarks: vi.fn(), location: place.cfi, view: { lastLocation: place, renderer }, title: 'A', author: '', toc: [], chapterStarts: () => [], setSwipe: vi.fn(), destroy: vi.fn() })

/** Lets pending promise callbacks run. */
const tick = () => new Promise(done => setTimeout(done, 0))

describe('open', () => {
  beforeEach(() => {
    current = { fileName: 'big.fb2', fingerprint: 'fp', position: null, noSave: false, offer: null }
  })

  it('counts a book still loading as opening', async () => {
    const { reading } = setup()
    void reading.open()
    await tick()
    expect(reading.book).toBeNull()
    expect(reading.opening).toBe(true)
  })

  it('drops a book that finishes loading after Back took the window to the library', async () => {
    const { reading, library } = setup()
    const first = reading.open()
    await tick()
    const late = settle
    const lateEvents = events
    // Back: the window's book is gone, and the library shows.
    current = null
    await reading.open()
    expect(library).toHaveBeenCalled()
    // The late book settling on its page is no move of the reader's.
    lateEvents.relocate({ fraction: 0.5, cfi: 'epubcfi(/6/2)' })
    await reading.flush()
    const { invoke } = await import('@tauri-apps/api/core')
    expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'save_position')).toBe(false)
    const destroy = vi.fn()
    late({ destroy })
    await first
    expect(destroy).toHaveBeenCalled()
    expect(reading.book).toBeNull()
    expect(reading.opening).toBe(false)
  })
})

describe('a saved position', () => {
  it.each([
    ['stays as it was until the reader moves', { cfi: '', fraction: 1 }, 0],
    ['is made by opening a new book', null, 1],
  ])('%s', async (_name, position, saves) => {
    current = { fileName: 'a.fb2', fingerprint: 'fp', position, noSave: false, offer: null }
    const { invoke } = await import('@tauri-apps/api/core')
    const saved = () => vi.mocked(invoke).mock.calls.filter(([command]) => command === 'save_position').length
    vi.mocked(invoke).mockClear()
    const { reading } = setup()
    const opened = reading.open()
    await tick()
    const place = { cfi: 'epubcfi(/6/2)', fraction: 0 }
    const renderer = new EventTarget()
    settle(laidOut(place, renderer))
    await opened
    const relocate = async (reason: string, cfi: string) => {
      renderer.dispatchEvent(new CustomEvent('relocate', { detail: { reason } }))
      events.relocate({ cfi, fraction: 0 })
      await reading.flush()
    }
    await relocate('anchor', 'epubcfi(/6/2!/4)')
    expect(saved()).toBe(saves)
    // A tap ends in a "snap" to the page already shown.
    await relocate('snap', 'epubcfi(/6/2!/4)')
    expect(saved()).toBe(saves * 2)
    await relocate('page', 'epubcfi(/6/4)')
    await relocate('anchor', 'epubcfi(/6/4)')
    expect(saved()).toBe(saves * 2 + 2)
  })
})

it('opens at the beginning on request, and keeps the saved position meanwhile', async () => {
  current = { fileName: 'a.fb2', fingerprint: 'fp', position: { cfi: 'epubcfi(/6/8)', fraction: 0.6 }, fromStart: true, noSave: false, offer: null }
  const { BookView } = await import('reader-core')
  const { invoke } = await import('@tauri-apps/api/core')
  vi.mocked(invoke).mockClear()
  const { reading } = setup()
  const opened = reading.open()
  await tick()
  expect(vi.mocked(BookView.open).mock.lastCall?.[2].lastLocation).toBeUndefined()
  const place = { cfi: 'epubcfi(/6/2)', fraction: 0 }
  settle(laidOut(place))
  await opened
  events.relocate(place)
  await reading.flush()
  expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'save_position')).toBe(false)
})

describe('Remember reading position', () => {
  it('off, keeps the place from this device and from sync; on again, saves the one on screen', async () => {
    current = { fileName: 'a.fb2', fingerprint: 'fp', position: null, noSave: false, offer: null }
    const { invoke } = await import('@tauri-apps/api/core')
    const calls = (name: string) => vi.mocked(invoke).mock.calls.filter(([command]) => command === name).map(([, args]) => args)
    vi.mocked(invoke).mockClear()
    const settings = { savePositions: false }
    const { reading } = setup(settings)
    const opened = reading.open()
    await tick()
    const place = { cfi: 'epubcfi(/6/4)', fraction: 0.6 }
    settle(laidOut(place))
    await opened
    await tick()

    events.relocate(place)
    await reading.flush()
    await reading.sync.push()
    expect(calls('save_position')).toEqual([])
    expect(calls('sync_queue_position')).toEqual([])

    settings.savePositions = true
    reading.rememberPlace()
    await reading.flush()
    await reading.sync.push()
    expect(calls('save_position')).toEqual([{ fingerprint: 'fp', position: place }])
    expect(calls('sync_queue_position')).toEqual([{ document: 'doc', fingerprint: 'fp', ...place }])
  })
})
