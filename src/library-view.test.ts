// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cloudMark, createLibraryView, fixedMark, type LibraryDeps, type View } from './library-view'
import type { Settings } from './settings'

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn(async (): Promise<unknown> => undefined) }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock, addPluginListener: vi.fn() }))

function setup(view: View | null, catalogsBack = false, seriesBack = false, hasBook = false, hasTools = false, create = createLibraryView) {
  // As on the library screen, where the settings sit in the content.
  document.body.innerHTML = '<div id="settings" class="embedded"></div><div id="cloud-offer" hidden><span id="cloud-offer-text"></span><span id="cloud-offer-buttons"><button id="cloud-download">Download</button><button id="cloud-later">Not now</button></span></div><section id="book-details" hidden><h2 id="book-details-title"></h2><dl id="book-details-rows"></dl><p id="book-details-annotation"></p><p class="book-details-actions"><button id="book-details-close">Close</button></p></section>' +
    '<button id="library-select"></button><button id="recent-select"></button><ul id="library-books"></ul><ol id="recent"></ol>' +
    '<div id="selection-bar" hidden><span id="selection-count"></span><button id="selection-finished"></button><button id="selection-delete"></button><button id="selection-more"></button><button id="selection-all"></button><button id="selection-cancel"></button></div>'
  const shown: View[] = []
  const left: string[] = []
  const deps: LibraryDeps = {
    getSettings: () => ({}) as Settings,
    changeSettings: () => {},
    showError: () => {},
    showOpenError: () => {},
    showView: to => void shown.push(to),
    leaveSettings: () => void left.push('settings'),
    closePanels: () => {},
    setTitle: () => {},
    setLibraryFolder: () => {},
    hasBook: () => hasBook,
    hasTools: () => hasTools,
    getView: () => view,
    backInCatalogs: () => catalogsBack,
    backInSeries: () => seriesBack,
    seriesShown: () => {},
  }
  return { library: create(deps), shown, left }
}

describe('stepBack', () => {
  it('stays out of the way with a book open', () => {
    const { library, shown } = setup('catalogs', true, false, true)
    expect(library.stepBack()).toBe(false)
    expect(shown).toEqual([])
  })

  it('goes up a catalog folder', () => {
    const { library, shown } = setup('catalogs', true)
    expect(library.stepBack()).toBe(true)
    expect(shown).toEqual([])
  })

  it('goes up a series folder', () => {
    const { library, shown } = setup('series', false, true)
    expect(library.stepBack()).toBe(true)
    expect(shown).toEqual([])
  })

  it('is already home on the history and the books', () => {
    for (const view of ['recent', 'books'] as const) {
      const { library, shown } = setup(view)
      expect(library.stepBack()).toBe(false)
      expect(shown).toEqual([])
    }
  })

  it('returns to the history, else the books, from elsewhere', () => {
    const { library, shown } = setup('catalogs')
    expect(library.stepBack()).toBe(true)
    expect(shown).toEqual(['books'])
  })

  it('leaves the settings for the page they were opened from', () => {
    const { library, shown, left } = setup('settings:reading')
    expect(library.stepBack()).toBe(true)
    expect(left).toEqual(['settings'])
    expect(shown).toEqual([])
  })
})

describe('selection', () => {
  it('starts from the Select switch, and Esc / Back end it first', () => {
    const { library, shown } = setup('recent')
    const bar = document.getElementById('selection-bar')!
    document.getElementById('recent-select')!.click()
    expect(bar.hidden).toBe(false)
    expect(document.getElementById('recent-select')!.getAttribute('aria-pressed')).toBe('true')
    expect(document.getElementById('selection-count')!.textContent).toBe('Choose books')
    expect((document.getElementById('selection-delete') as HTMLButtonElement).disabled).toBe(true)
    expect(library.stepBack()).toBe(true)
    expect(bar.hidden).toBe(true)
    expect(library.stepBack()).toBe(false)
    expect(shown).toEqual([])
  })

  it('chooses the cards with a click while it lasts', () => {
    const { library } = setup('books')
    const book = { key: 'a.epub', fingerprint: 'fp-a', title: 'A', authors: [], catalogName: null, authorSort: '', series: null, seriesIndex: null, format: 'EPUB', fraction: null, added: 0, hasCover: false, repaired: false, corrections: 0, disabled: false }
    const card = library.bookCard(book, 'books')
    document.getElementById('library-books')!.append(card)
    document.getElementById('library-select')!.click()
    card.querySelector('button')!.click()
    expect(card.classList.contains('selected')).toBe(true)
    expect(document.getElementById('selection-count')!.textContent).toBe('1 selected')
    expect(document.getElementById('selection-more')!.hidden).toBe(false)
    // Unchoosing the last book ends the choosing.
    card.querySelector('button')!.click()
    expect(document.getElementById('selection-bar')!.hidden).toBe(true)
  })
})

describe('a book on the phone', () => {
  const book = { key: 'a.epub', fingerprint: 'fp-a', title: 'A', authors: [], catalogName: null, authorSort: '', series: null, seriesIndex: null, format: 'EPUB', fraction: 0.4, added: 0, hasCover: false, repaired: false, corrections: 0, disabled: false }
  const menu = () => [...document.querySelectorAll('.popup-menu button')].map(b => b.textContent)

  /** The library as the phone has it. */
  async function phone() {
    vi.stubGlobal('navigator', { userAgent: 'Android' })
    vi.resetModules()
    const { createLibraryView: create } = await import('./library-view')
    return setup('books', false, false, false, false, create).library
  }

  /** Holds a finger on a card until its long press acts, and lifts it. */
  function hold(card: HTMLElement) {
    const button = card.querySelector('button')!
    button.dispatchEvent(Object.assign(new Event('pointerdown', { bubbles: true }), { pointerType: 'touch', clientX: 1, clientY: 1 }))
    vi.advanceTimersByTime(500)
    button.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail: 1 }))
  }

  beforeEach(() => {
    invokeMock.mockClear()
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
    vi.resetModules()
  })

  it('goes on with a tap when it is being read; a finished one asks', async () => {
    const library = await phone()
    library.bookCard(book, 'books').querySelector('button')!.click()
    expect(invokeMock).toHaveBeenCalledWith('open_library_book', { key: 'a.epub', fromStart: false })
    expect(menu()).toEqual([])
    invokeMock.mockClear()
    library.bookCard({ ...book, fraction: 1 }, 'books').querySelector('button')!.click()
    expect(invokeMock).not.toHaveBeenCalled()
    expect(menu()).toContain('Start from the beginning')
  })

  it('has its menu at a long press, from which choosing starts; then a long press chooses', async () => {
    const library = await phone()
    const cards = [library.bookCard(book, 'books'), library.bookCard({ ...book, key: 'b.epub' }, 'books')]
    document.getElementById('library-books')!.append(...cards)
    hold(cards[0])
    expect(menu()).toEqual(['Select', 'Continue · 40%', 'Start from the beginning', 'Book details', 'Mark as finished', 'Delete from library…'])
    expect(invokeMock).not.toHaveBeenCalled()
    document.querySelector<HTMLElement>('.popup-menu button')!.click()
    hold(cards[1])
    expect(menu()).toEqual([])
    expect(document.getElementById('selection-count')!.textContent).toBe('2 selected')
  })

  it('has no Select where books are not chosen together', async () => {
    const library = await phone()
    const card = library.bookCard(book)
    document.body.append(card)
    hold(card)
    expect(menu()[0]).toBe('Continue · 40%')
  })
})

describe('the menu of a book', () => {
  it('asks where to start a book being read, on the desktop', () => {
    const { library } = setup('books')
    invokeMock.mockClear()
    library.bookCard({ key: 'a.epub', fingerprint: 'fp-a', title: 'A', authors: [], catalogName: null, authorSort: '', series: null, seriesIndex: null, format: 'EPUB', fraction: 0.4, added: 0, hasCover: false, repaired: false, corrections: 0, disabled: false }).querySelector('button')!.click()
    expect(invokeMock).not.toHaveBeenCalled()
    expect(document.querySelectorAll('.popup-menu button')).toHaveLength(3)
  })

  it('offers the tools that fit the book, while they are on', () => {
    const epub = { key: 'a.epub', fingerprint: 'fp-a', title: 'A', authors: [], catalogName: null, authorSort: '', series: null, seriesIndex: null, format: 'EPUB', fraction: null, added: 0, hasCover: false, repaired: false, corrections: 0, disabled: false }
    const offered = (book: typeof epub, hasTools = true, item = 'Repair EPUB…') => {
      const { library } = setup('books', false, false, false, hasTools)
      const card = library.bookCard(book)
      document.body.append(card)
      card.querySelector('button')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))
      const labels = [...document.querySelectorAll('.popup-menu button')].map(b => b.textContent)
      expect(labels).toContain('Open')
      return labels.includes(item)
    }
    expect(offered(epub)).toBe(true)
    expect(offered(epub, false)).toBe(false)
    expect(offered({ ...epub, repaired: true })).toBe(false)
    expect(offered({ ...epub, format: 'FB2' })).toBe(false)
    expect(offered({ ...epub, disabled: true })).toBe(false)
    // The corrections, for a book that has some; also a repaired one, or an FB2.
    const apply = 'Apply corrections…3'
    expect(offered({ ...epub, corrections: 3 }, true, apply)).toBe(true)
    expect(offered({ ...epub, corrections: 3, repaired: true, format: 'FB2' }, true, apply)).toBe(true)
    expect(offered({ ...epub, corrections: 3 }, false, apply)).toBe(false)
    expect(offered(epub, true, 'Apply corrections…0')).toBe(false)
  })
})

describe('cloudMark', () => {
  it('names where a book is in the clouds', () => {
    expect(cloudMark(undefined)).toBe('')
    const mark = cloudMark('nofit') as HTMLElement
    expect(mark.title).toBe("Doesn't fit in the cloud")
    expect(mark.classList.contains('nofit')).toBe(true)
    expect((cloudMark('cloud') as HTMLElement).innerHTML).toContain('#i-cloud-check')
  })
})

describe('bookCard', () => {
  it('has the marks on the cover, and before the format for the list', () => {
    const { library } = setup('books')
    const book = { key: 'a.epub', fingerprint: 'f', title: 'A', authors: [], catalogName: null, authorSort: '', series: null, seriesIndex: null, format: 'EPUB', fraction: null, added: 0, hasCover: false, repaired: true, corrections: 0, disabled: false }
    const marks = (card: HTMLElement, place: string) => card.querySelectorAll(`${place} .card-mark`).length
    const fixed = library.bookCard(book)
    expect([marks(fixed, '.cover-marks'), marks(fixed, '.meta')]).toEqual([1, 1])
    const plain = library.bookCard({ ...book, repaired: false })
    expect([marks(plain, '.cover-marks'), marks(plain, '.meta')]).toEqual([0, 0])
  })
})

describe('fixedMark', () => {
  it('marks only a repaired copy', () => {
    expect(fixedMark(false)).toBe('')
    const mark = fixedMark(true) as HTMLElement
    expect(mark.getAttribute('aria-label')).toBe('Fixed: a repaired or corrected copy')
    expect(mark.innerHTML).toContain('#i-wrench')
  })
})
