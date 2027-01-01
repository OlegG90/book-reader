import { invoke } from '@tauri-apps/api/core'
import { openUrl } from '@tauri-apps/plugin-opener'
import { BookView, el, type BookStyle, type Relocation } from 'reader-core'
import { createTOCView } from 'reader-core/foliate-js/ui/tree.js'
import { keyHint, setReading } from './platform'
import { createSyncManager, type SyncManager } from './sync-manager'
import { SAVE_DELAY_MS, type Settings } from './settings'
import { bookmarkLabel, hasBookmark, toggleBookmark, upgradeBookmarks, type Bookmark } from './bookmarks'
import { closePopup } from './book-menu'
import { bookFile } from './carry-over'
import { createCorrectionsView } from './corrections-view'
import { $ } from './dom'
import { MODULE } from './modules'

export interface Position {
  cfi: string
  fraction: number
}

export interface BookInfo {
  fileName: string
  fingerprint: string
  position: Position | null
  /** This time the book opens at its beginning; the saved position stays until the reader moves. */
  fromStart: boolean
  noSave: boolean
  /** What the bar under the book offers: adding it to the library, or choosing a library first. */
  offer: Offer | null
}

export type Offer = 'add' | 'setup'

export type AddMode = 'move' | 'copy'

interface PendingSave {
  fingerprint: string
  position: Position
}

export interface ReadingDeps {
  getSettings(): Settings
  settingsReady: Promise<unknown>
  currentBookStyle(): BookStyle
  showLibraryScreen(): Promise<void>
  showOpenError(fileName: string | undefined, error: unknown): void
  showError(title: string, error: unknown): void
  onKey(e: KeyboardEvent): void
  onPointer(y: number): void
  toggleTopbar(): void
  scrimlessOpen(): boolean
  closePanels(): void
  updateTopbarButtons(): void
  showOffer(offer: Offer): void
  hideOffer(): void
  /** A book opens: the errors shown before it go, but not a failing save. */
  clearErrors(): void
  setTitle(title: string): void
  embedSettings(embed: boolean): void
  /** A book shows: no books stay chosen in the library. */
  endSelection(): void
  setChrome(shown: boolean): void
}

export interface ReadingView {
  readonly sync: SyncManager
  readonly book: BookView | null
  readonly fingerprint: string
  readonly noSave: boolean
  /** A book is on its way: the library is gone, but the book isn't shown yet. */
  readonly opening: boolean
  /** Opens the window's book at its saved position. */
  open(): Promise<void>
  /** Writes an unsaved position, if any. Never throws. */
  flush(): Promise<void>
  /** `Remember reading position` went on: saves the place on screen, without waiting for a page turn. */
  rememberPlace(): void
  close(): void
  relocated(location: Relocation): void
  /** Bookmarks the current page, or removes the bookmark that is there. */
  toggleBookmark: () => void
  /** Corrections changed elsewhere: the open book shows them as they are now. */
  refreshCorrections(): Promise<void>
  showTrackAt(fraction: number): void
}

/** The reading window: opens a book, keeps and syncs its position, keeps its bookmarks, shows its corrections, and runs the progress row and contents. */
export function createReadingView(deps: ReadingDeps): ReadingView {
  let book: BookView | null = null
  let fingerprint = ''
  /** `--no-save`: this window keeps no positions (the backend skips recent books too). */
  let noSave = false
  let tocView: { element: HTMLElement; setCurrentHref(href: string): void } | null = null
  /** The book is opening: its relocates restore the saved position, they don't move it. */
  let restoring = false
  /**
   * The place on screen of a book with a saved position, until the reader moves from it: laying the page
   * out again, or a touch that turns no page, keeps the saved one. Null from the first move on.
   */
  let resting: string | null = null
  /** The relocate being told of only lays the page out again (the window's size, the fonts); foliate-js calls it "anchor". */
  let reflow = false
  /** How many opens have started: one overtaken while it loads (Back, another book) drops its book. */
  let opens = 0
  /** A book is loading (a large one takes seconds): no `book` yet, and the library is hidden. */
  let opening = false
  let bookmarks: Bookmark[] = []

  let pendingSave: PendingSave | null = null
  let saveTimer: number | undefined

  /** Whether this window remembers where the reader is: not with the setting off, nor with `--no-save`. */
  const remembers = () => deps.getSettings().savePositions && !noSave

  /** Saves the position after a short pause, so turning pages quickly writes once. */
  function scheduleSave({ cfi, fraction }: Position) {
    if (!remembers()) return
    pendingSave = { fingerprint, position: { cfi, fraction } }
    clearTimeout(saveTimer)
    saveTimer = window.setTimeout(flushSave, SAVE_DELAY_MS)
  }

  /** Saves the place on screen, as a page turn would. */
  function rememberPlace() {
    const location = book?.view.lastLocation
    if (location) scheduleSave(location)
  }

  /** Writes a waiting position now (before closing, or when the pause ends). */
  async function flushSave() {
    clearTimeout(saveTimer)
    const save = pendingSave
    pendingSave = null
    if (save) await invoke('save_position', { ...save }).catch(console.error)
  }

  const sync = createSyncManager({
    book: () => book,
    fingerprint: () => fingerprint,
    syncOff: () => deps.getSettings().disabledModules.includes(MODULE.progressSync),
    remembers,
  })

  const corrections = createCorrectionsView({ book: () => book, closePanels: deps.closePanels, showError: deps.showError })

  /** Reads the window's book as a file for foliate-js. */
  async function loadBook({ fileName }: BookInfo): Promise<File> {
    return bookFile(await invoke<ArrayBuffer>('read_book'), fileName)
  }

  /** Opens the window's book at its saved position. */
  async function open() {
    const turn = ++opens
    await flushSave()
    close()
    let info: BookInfo | null = null
    let view: BookView
    try {
      opening = true
      info = await invoke<BookInfo | null>('current_book')
      if (turn !== opens) return
      if (!info) return await deps.showLibraryScreen()
      fingerprint = info.fingerprint
      noSave = info.noSave
      restoring = true
      const source = await loadBook(info)
      await deps.settingsReady
      if (turn !== opens) return
      view = await BookView.open(
        $('stage'),
        source,
        {
          flow: deps.getSettings().flow,
          lastLocation: info.fromStart ? undefined : info.position?.cfi,
          style: deps.currentBookStyle(),
          // They count the chapter's pages, and read as pages of the book.
          pageNumbers: false,
        },
        {
          // An overtaken book's moves are not the reader's: nothing is saved for them.
          relocate: location => turn === opens && relocated(location),
          key: deps.onKey,
          pointer: deps.onPointer,
          menu: deps.toggleTopbar,
          pointerDown: () => {
            if (closePopup()) return true
            if (!deps.scrimlessOpen()) return false
            deps.closePanels()
            return true
          },
          externalLink: href => void openUrl(href).catch(console.error),
          select: corrections.select,
          mark: corrections.openMark,
          marksMissing: corrections.markMissing,
        },
      )
    } catch (e) {
      if (turn !== opens) return
      deps.showOpenError(info?.fileName, e)
      // The library, Ctrl+O and the recent books stay one step away.
      return deps.showLibraryScreen()
    } finally {
      // A later open owns these now.
      if (turn === opens) restoring = opening = false
    }
    // Overtaken while it loaded: the later open shows its own book, or the library.
    if (turn !== opens) return view.destroy()
    book = view
    resting = info.position ? (book.location ?? '') : null
    // Captured, to know the reason before BookView passes the place on without it.
    book.view.renderer.addEventListener('relocate', e => (reflow = (e as CustomEvent<{ reason?: string }>).detail.reason === 'anchor'), { capture: true })
    book.setSwipe(deps.getSettings().swipePages)
    const title = book.title || info.fileName
    deps.setTitle(title)
    void invoke('remember_book', { fingerprint, title, author: book.author }).catch(console.error)
    $('toc-title').textContent = title
    $('toc-author').textContent = book.author
    $('topbar-book').textContent = title
    $('topbar-author').textContent = book.author
    $('progress-ticks').replaceChildren(...book.chapterStarts().map(start => el('span', { style: `left: ${start * 100}%` })))
    tocView = createTOCView(book.toc, (href: string) => {
      book?.view.goTo(href).catch(console.error)
      deps.closePanels()
    })
    $('toc-tree').replaceChildren(tocView.element)
    currentTocHref = undefined
    highlightToc(book.view.lastLocation?.tocItem?.href)
    $('progress').hidden = false
    $('bottombar').hidden = false
    deps.updateTopbarButtons()
    if (info.offer && deps.getSettings().offerLibrary) deps.showOffer(info.offer)
    const opened = book
    void corrections.open(fingerprint, noSave)
    const stored = await invoke<Bookmark[]>('get_bookmarks', { fingerprint }).catch((e): Bookmark[] => {
      console.error(e)
      return []
    })
    // Another book opened meanwhile: its own open() shows its bookmarks.
    if (book !== opened) return
    // Bookmarks made before reader-core cut this book's long chapters move,
    // and are saved moved where the window saves. reader-core's Book type
    // doesn't list FB2's upgradeCFI yet.
    const parsed = opened.view.book as { upgradeCFI?: (cfi: string) => string } | undefined
    const upgraded = upgradeBookmarks(stored, parsed?.upgradeCFI)
    bookmarks = upgraded ?? stored
    renderBookmarks()
    if (upgraded && !noSave) saveBookmarks()
    setReading(true, deps.getSettings())
    void sync.pull()
  }

  /** Closes the open book: hands its last position to the sync engine and clears the reading chrome. */
  function close() {
    if (book) setReading(false, deps.getSettings())
    void sync.push()
    sync.reset()
    deps.hideOffer()
    book?.destroy()
    book = null
    tocView = null
    bookmarks = []
    renderBookmarks()
    corrections.close()
    deps.closePanels()
    deps.updateTopbarButtons()
    $('toc-tree').replaceChildren()
    $('start').hidden = true
    document.body.classList.remove('library-mode')
    deps.endSelection()
    deps.embedSettings(false)
    deps.clearErrors()
    $('progress').hidden = true
    $('bottombar').hidden = true
    deps.setChrome(false)
  }

  /** Follows a page turn: the progress row, the chapter, the bookmark button, and a save of the new position. */
  function relocated(location: Relocation) {
    const { fraction, tocItem } = location
    const percent = Math.round(fraction * 100)
    $('progress-fill').style.width = `${fraction * 100}%`
    showTrackAt(fraction)
    $('progress-chapter').textContent = tocItem?.label?.trim() ?? ''
    // Only the book-wide position: pages exist only within the chapter on
    // screen, and a chapter's page beside the book's percentage reads as a
    // page of the book.
    $('progress-where').textContent = `${percent}%`
    highlightToc(tocItem?.href)
    updateBookmarkButton()
    corrections.moved(fraction)
    if (restoring) return
    if (resting !== null && (reflow || location.cfi === resting)) {
      resting = location.cfi
      return
    }
    resting = null
    scheduleSave(location)
    sync.markDirty()
  }

  let currentTocHref: string | undefined

  /** Marks the current chapter in the contents. */
  function highlightToc(href: string | undefined) {
    if (!href || href === currentTocHref) return
    currentTocHref = href
    tocView?.setCurrentHref(href)
  }

  /** Moves the progress track's fill and knob to `fraction`. */
  function showTrackAt(fraction: number) {
    $('progress-done').style.width = `${fraction * 100}%`
    $('progress-knob').style.left = `${fraction * 100}%`
  }

  /** Bookmarks the current page, or removes the bookmark on it. */
  function toggleCurrentBookmark() {
    const location = book?.view.lastLocation
    if (!location || noSave) return
    const mark = { cfi: location.cfi, fraction: location.fraction, chapter: location.tocItem?.label?.trim() ?? '' }
    setBookmarks(toggleBookmark(bookmarks, mark))
  }

  /** Keeps the book's bookmarks, shows them and saves them. */
  function setBookmarks(list: Bookmark[]) {
    bookmarks = list
    renderBookmarks()
    saveBookmarks()
  }

  /** Saves the book's bookmarks as they are now. */
  function saveBookmarks() {
    void invoke('set_bookmarks', { fingerprint, bookmarks }).catch(console.error)
  }

  /** Draws the drawer's Bookmarks tab and its count. */
  function renderBookmarks() {
    $('bookmark-count').textContent = bookmarks.length ? `(${bookmarks.length})` : ''
    $('bookmarks-empty').hidden = bookmarks.length > 0
    $('bookmark-list').replaceChildren(
      ...bookmarks.map(mark =>
        el(
          'li',
          {},
          el('button', {
            className: 'go',
            textContent: bookmarkLabel(mark),
            onclick: () => {
              book?.view.goTo(mark.cfi).catch(console.error)
              deps.closePanels()
            },
          }),
          el('button', {
            className: 'remove',
            textContent: '×',
            title: 'Remove bookmark',
            onclick: () => setBookmarks(bookmarks.filter(b => b !== mark)),
          }),
        ),
      ),
    )
    updateBookmarkButton()
  }

  /** Fills the top bar's bookmark when the current page has one. */
  function updateBookmarkButton() {
    const marked = hasBookmark(bookmarks, book?.view.lastLocation?.cfi)
    $('bookmark-button').setAttribute('aria-pressed', String(marked))
    // The icon fills in when the page is bookmarked (style.css).
    $('bookmark-button').setAttribute('aria-label', marked ? 'Bookmarked' : 'Bookmark')
    $('bookmark-button').title = keyHint(marked ? 'Remove the bookmark on this page (B)' : 'Bookmark this page (B)')
  }

  return {
    sync,
    flush: flushSave,
    rememberPlace,
    get book() {
      return book
    },
    get fingerprint() {
      return fingerprint
    },
    get noSave() {
      return noSave
    },
    get opening() {
      return opening
    },
    open,
    close,
    relocated,
    toggleBookmark: toggleCurrentBookmark,
    refreshCorrections: corrections.refresh,
    showTrackAt,
  }
}
