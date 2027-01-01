import { invoke } from '@tauri-apps/api/core'
import { fetchSources, formatLabel, findInLibrary, needsPassword, preferredFile, saveSource, sourceFormat, versionLabel, type CatalogBook, type CatalogEntry, type Feed, type OpdsVersion, type Source } from './catalog'
import { el } from 'reader-core'
import { crumbs } from './crumbs'
import { icon } from './icons'
import type { LibraryBook } from './library'
import { $ } from './dom'

/** A page the reader went to, kept so Back shows it again without a refetch. */
interface Page {
  /** The page's name in the breadcrumbs; the catalog's start (`start`) shows the catalog's current name. */
  title: string
  start?: boolean
  entries: CatalogEntry[]
  next: string | null
}

interface CatalogViewDeps {
  /** The library's books, to mark what is already there and open it. */
  library(): LibraryBook[]
  /** Opens the settings, where catalogs are added. */
  openSettings(): void
}

/** The Catalogs tab: browse a catalog's folders, search it, download books into the library. */
export function createCatalogView(deps: CatalogViewDeps) {
  const sourceSelect = $('catalog-source') as HTMLSelectElement
  const search = $('catalog-search') as HTMLInputElement
  const more = $('catalog-more') as HTMLButtonElement
  const list = $('catalog-list')

  let sources: Source[] = []
  let source: Source | undefined
  let pages: Page[] = []
  /** Ignores answers to requests that a later one has replaced. */
  let request = 0

  const message = (text: string, ...actions: HTMLElement[]) => {
    $('catalog-message').replaceChildren(text, ...actions.flatMap(action => [' ', action]))
    $('catalog-message').hidden = !text
  }

  /**
   * Says what went wrong. With a page showing, above it; a catalog that didn't
   * open has the place to itself: its name, why, and what to do.
   */
  function failed(error: unknown, again: () => void) {
    if (!source || pages.length) return message(String(error))
    const password = needsPassword(source) ? " Its password isn't on this device yet." : ''
    $('catalog-message').replaceChildren(
      el('strong', { textContent: `${source.name} isn't available` }),
      el('span', { className: 'error', textContent: String(error).replace(/[^.?!]$/, '$&.') + password }),
      el(
        'span',
        { className: 'buttons' },
        el('button', { textContent: 'Try again', onclick: again }),
        el('button', { textContent: 'Catalog settings', onclick: deps.openSettings }),
      ),
    )
    $('catalog-message').hidden = false
  }

  async function loadSources() {
    sources = await fetchSources()
    sourceSelect.replaceChildren(...sources.map(s => el('option', { value: s.id, textContent: `${s.name} (${sourceFormat(s)})` })))
    sourceSelect.hidden = sources.length < 2
    if (!sources.length) {
      request++
      source = undefined
      pages = []
      render()
      message(
        'No catalogs yet.',
        el('button', { className: 'link', textContent: 'Add one in the settings', onclick: deps.openSettings }),
      )
      return
    }
    // By its id, or as the same catalog when it was joined with another device's.
    const kept =
      sources.find(s => s.id === source?.id) ??
      sources.find(s => s.url === source?.url && s.user === source.user && s.version === source.version)
    // Another catalog, or this one moved to another address or version: start over there.
    if (!kept || kept.url !== source?.url || kept.version !== source.version || kept.unchecked) pages = []
    source = kept ?? sources[0]
    sourceSelect.value = source.id
    // Renamed meanwhile: the way shows the new name even if the server doesn't answer.
    render()
    if (!pages.length) await open(null)
  }

  /** Opens a feed: the catalog's start (null), a folder (named `label`, as its entry was), or a search. */
  async function open(href: string | null, query?: string, label?: string) {
    if (!source) return
    const id = source.id
    if (source.unchecked) return find(source, null)
    const mine = ++request
    message('Loading…')
    try {
      const feed = query
        ? await invoke<Feed>('catalog_search', { id, query })
        : await invoke<Feed>('catalog_feed', { id, url: href })
      if (mine !== request) return
      // Servers often give every page the same feed title (CWA does), so a page is named
      // after the folder it was opened from; the start, after the catalog.
      const title = query ? `Search: ${query}` : (label ?? source.name)
      pages.push({ title, entries: feed.entries, next: feed.next, start: !href && !query })
      message(feed.entries.length ? '' : 'Nothing here.')
      render()
    } catch (e) {
      if (mine === request) failed(e, () => void open(href, query, label))
    }
  }

  /**
   * Looks for the catalog of a source that was saved with its server out of
   * reach. Found, it is saved as such, and opens through catalogs-changed.
   */
  async function find(waiting: Source, versions: OpdsVersion[] | null) {
    const mine = ++request
    message('Looking for the catalog…')
    try {
      const { id, name, url, user, sync } = waiting
      const outcome = await saveSource({ id, name, url, user, sync, password: null, versions })
      if (mine !== request || outcome.kind === 'saved') return
      if (outcome.kind === 'offline') throw outcome.message
      message(
        `${waiting.name} comes in several formats. Open it as`,
        ...outcome.options.map(o => el('button', { textContent: versionLabel(o.version), onclick: () => void find(waiting, [o.version]) })),
      )
    } catch (e) {
      if (mine === request) failed(e, () => void find(waiting, versions))
    }
  }

  async function loadMore() {
    const page = pages.at(-1)
    if (!source || !page?.next) return
    const mine = ++request
    more.disabled = true
    try {
      const feed = await invoke<Feed>('catalog_feed', { id: source.id, url: page.next })
      if (mine !== request) return
      page.entries.push(...feed.entries)
      page.next = feed.next
      render()
    } catch (e) {
      if (mine === request) message(String(e))
    } finally {
      more.disabled = false
    }
  }

  function render() {
    const page = pages.at(-1)
    // Where in the catalog: every page on the way, each one a step back to it. The
    // first is the catalog itself, by its current name (also before it answers).
    const titles = pages.length ? pages.map(p => (p.start && source ? source.name : p.title)) : source ? [source.name] : []
    const version = source ? [el('span', { className: 'tag', textContent: sourceFormat(source) })] : []
    $('catalog-title').replaceChildren(...crumbs(titles, backTo), ...version)
    more.hidden = !page?.next
    list.replaceChildren(...(page?.entries ?? []).map(entryRow))
  }

  function entryRow(entry: CatalogEntry) {
    if (entry.kind === 'folder') {
      return el(
        'li',
        { className: 'folder' },
        el(
          'button',
          { onclick: () => void open(entry.href, undefined, entry.title) },
          el('span', { className: 'title', textContent: entry.title }),
          el('span', { className: 'summary', textContent: entry.summary }),
        ),
      )
    }
    return bookRow(entry)
  }

  /** Shows what a book's button does; the phone keeps the words for screen readers, so the title has the room. */
  function label(button: HTMLButtonElement, iconName: string, text: string) {
    button.replaceChildren(icon(iconName), el('span', { className: 'label', textContent: text }))
    button.setAttribute('aria-label', text)
  }

  /** Opens a library book where it was left. */
  function read(key: string) {
    void invoke('open_library_book', { key, fromStart: false }).catch(e => message(String(e)))
  }

  function bookRow(book: CatalogBook) {
    const file = preferredFile(book.files)
    const cover = el('div', { className: 'cover' })
    if (book.cover) loadCover(cover, book.cover)
    const action = el('button', { className: 'download' })
    // Only a hint (same title and author): downloading checks the content.
    const known = findInLibrary(book, deps.library())
    // The phone's short way to it; downloading stays, as the catalog may have another file.
    // Another copy may open when the first one's format is turned off.
    const readable = known?.disabled ? findInLibrary(book, deps.library().filter(b => !b.disabled)) : known
    const readKnown = readable ? el('button', { className: 'download android-only', onclick: () => read(readable.key) }) : null
    if (readKnown) label(readKnown, 'book-open', 'Read')
    // No enabled format: nothing to download, so no button either.
    action.hidden = !file
    if (file) {
      const download = `Download ${formatLabel(file.format)}`
      label(action, 'download', download)
      action.onclick = async () => {
        if (!source) return
        action.disabled = true
        label(action, 'download', 'Downloading…')
        try {
          const added = await invoke<{ path: string; existed: boolean }>('catalog_download', {
            id: source.id,
            url: file.href,
            format: file.format,
            book,
          })
          // The book is in the library now (or was already): offer to read it.
          action.disabled = false
          label(action, 'book-open', 'Read')
          action.title = added.path
          action.onclick = () => read(added.path)
          readKnown?.remove()
        } catch (e) {
          action.disabled = false
          label(action, 'download', download)
          action.title = String(e)
          message(String(e))
        }
      }
    }
    return el(
      'li',
      { className: 'book' },
      cover,
      el(
        'div',
        { className: 'about' },
        el('span', { className: 'title', textContent: book.title }, ...(known ? [el('span', { className: 'tag', textContent: 'In library' })] : [])),
        el('span', { className: 'author', textContent: book.authors.join(', ') }),
        el('span', { className: 'meta', textContent: [...new Set(book.files.map(f => formatLabel(f.format)))].join(' · ') }),
      ),
      el('div', { className: 'actions' }, readKnown ?? '', action),
    )
  }

  /** Covers come through the backend (with the catalog's login), as they scroll into view. */
  const covers = new IntersectionObserver(
    entries => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue
        const host = entry.target as HTMLElement
        covers.unobserve(host)
        invoke<ArrayBuffer>('catalog_image', { id: host.dataset.source, url: host.dataset.url })
          .then(bytes => {
            const src = URL.createObjectURL(new Blob([bytes]))
            host.replaceChildren(el('img', { src, alt: '', onload: () => URL.revokeObjectURL(src) }))
          })
          .catch(() => {})
      }
    },
    { rootMargin: '400px' },
  )

  function loadCover(host: HTMLElement, url: string) {
    if (!source) return
    host.dataset.source = source.id
    host.dataset.url = url
    covers.observe(host)
  }

  sourceSelect.addEventListener('change', () => {
    source = sources.find(s => s.id === sourceSelect.value)
    pages = []
    // The catalog left behind goes at once, whether this one opens or not.
    render()
    void open(null)
  })
  function goBack() {
    backTo(pages.length - 2)
  }

  /** Back to the page at `index` on the way (0: the catalog's start). */
  function backTo(index: number) {
    request++
    pages.length = Math.max(1, index + 1)
    message('')
    render()
  }

  more.addEventListener('click', () => void loadMore())
  search.addEventListener('keydown', e => {
    if (e.key !== 'Enter' || !search.value.trim()) return
    void open(null, search.value.trim())
  })

  return {
    /** Shows the tab: reloads the sources (they may have changed in the settings). */
    show: loadSources,
    /** Back inside the catalog: true when there was a page to go back to. */
    back(): boolean {
      if (pages.length < 2) return false
      goBack()
      return true
    },
  }
}
