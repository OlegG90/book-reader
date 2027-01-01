// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createCatalogView } from './catalog-view'
import type { Source } from './catalog'
import type { LibraryBook } from './library'

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))

const source = (id: string, over: Partial<Source> = {}): Source => ({
  id,
  name: `Catalog ${id}`,
  url: `https://${id}.example/opds`,
  user: '',
  sync: false,
  version: '1.x',
  unchecked: false,
  hasPassword: false,
  ...over,
})

const text = (id: string) => document.getElementById(id)!.textContent
const button = (label: string) => [...document.querySelectorAll<HTMLButtonElement>('#catalog-message button')].find(b => b.textContent === label)!
const choose = (id: string) => {
  const select = document.getElementById('catalog-source') as HTMLSelectElement
  select.value = id
  select.dispatchEvent(new Event('change'))
}

/** The page with these catalogs; `feed` answers for the start of each. */
async function page(sources: Source[], feed: (id: string) => Promise<unknown>, save?: (input: { versions: string[] | null }) => unknown, library: LibraryBook[] = []) {
  invokeMock.mockImplementation(async (name, args) => {
    if (name === 'catalog_sources') return sources
    if (name === 'save_catalog_source') return save!(args.input)
    return feed(args.id)
  })
  const view = createCatalogView({ library: () => library, openSettings: () => {} })
  await view.show()
  return view
}

const folder = (title: string) => ({ title: '', next: null, entries: [{ kind: 'folder', title, href: 'x', summary: '' }] })

beforeEach(() => {
  invokeMock.mockReset()
  vi.stubGlobal('IntersectionObserver', class { observe() {} unobserve() {} })
  document.body.innerHTML = `<select id="catalog-source"></select><input id="catalog-search"><nav id="catalog-title"></nav>
    <p id="catalog-message" hidden></p><ul id="catalog-list"></ul><button id="catalog-more"></button>`
})

describe('downloading a book', () => {
  it('tells the backend what the catalog says about it', async () => {
    const book = { kind: 'book', id: '1', title: 'Times', authors: ['Ann Lee'], summary: 'A blurb.', cover: null, files: [{ href: 'https://a.example/1.fb2', format: 'fb2' }] }
    await page([source('a')], async () => ({ title: '', next: null, entries: [book] }))
    document.querySelector<HTMLButtonElement>('#catalog-list .download')!.click()
    await vi.waitFor(() => expect(invokeMock).toHaveBeenCalledWith('catalog_download', { id: 'a', url: 'https://a.example/1.fb2', format: 'fb2', book }))
  })
})

describe('a book the library seems to hold', () => {
  const entry = { kind: 'book', id: '1', title: 'Times', authors: ['Ann Lee'], summary: '', cover: null, files: [{ href: 'https://a.example/1.fb2', format: 'fb2' }] }
  const held: LibraryBook = { key: 'Lee/Times.fb2', fingerprint: 'f', title: 'Times', authors: ['Ann Lee'], catalogName: null, authorSort: '', series: null, seriesIndex: null, format: 'FB2', fraction: null, added: 0, hasCover: false, repaired: false, corrections: 0, disabled: false }
  const action = (name: string) => document.querySelector<HTMLButtonElement>(`#catalog-list [aria-label="${name}"]`)!
  const show = (library: LibraryBook[]) => page([source('a')], async () => ({ title: '', next: null, entries: [entry] }), undefined, library)

  it('opens from the list, and can still be downloaded', async () => {
    await show([held])
    expect(action('Download FB2').hidden).toBe(false)
    action('Read').click()
    await vi.waitFor(() => expect(invokeMock).toHaveBeenCalledWith('open_library_book', { key: 'Lee/Times.fb2', fromStart: false }))
  })

  it('has no Read when it is missing or its format is turned off', async () => {
    await show([])
    expect(action('Read')).toBeNull()
    await show([{ ...held, disabled: true }])
    expect(action('Read')).toBeNull()
  })

  it('reads the copy that opens when the other format is turned off', async () => {
    await show([{ ...held, key: 'Lee/Times.pdf', disabled: true }, held])
    action('Read').click()
    await vi.waitFor(() => expect(invokeMock).toHaveBeenCalledWith('open_library_book', { key: 'Lee/Times.fb2', fromStart: false }))
  })
})

describe('a catalog that is not available', () => {
  it('takes the place of the one shown before, and says why', async () => {
    let up = false
    await page([source('a'), source('b')], async id => {
      if (id === 'b' && !up) throw 'b.example: timeout'
      return folder(`Books of ${id}`)
    })
    expect(text('catalog-list')).toContain('Books of a')
    choose('b')
    expect(text('catalog-list')).toBe('')
    await vi.waitFor(() => expect(text('catalog-message')).toContain("Catalog b isn't available"))
    expect(text('catalog-message')).toContain('b.example: timeout')
    expect(text('catalog-title')).toContain('Catalog b')
    expect(text('catalog-list')).toBe('')
    up = true
    button('Try again').click()
    await vi.waitFor(() => expect(text('catalog-list')).toContain('Books of b'))
    expect(document.getElementById('catalog-message')!.hidden).toBe(true)
  })

  it('is looked for when it was saved with its server out of reach', async () => {
    const sources = [source('a', { unchecked: true })]
    const outcomes: object[] = [
      { kind: 'offline', message: 'a.example: timeout' },
      { kind: 'choose', options: [{ version: '2.0', url: 'u2', title: '' }, { version: '1.x', url: 'u1', title: '' }] },
      { kind: 'saved', warning: null },
    ]
    const asked: unknown[] = []
    const view = await page(sources, async () => folder('Books'), input => {
      asked.push(input.versions)
      return outcomes.shift()
    })
    expect(text('catalog-title')).toContain('Not checked yet')
    expect(text('catalog-message')).toContain('a.example: timeout')
    button('Try again').click()
    await vi.waitFor(() => expect(text('catalog-message')).toContain('several formats'))
    button('OPDS 2.0').click()
    await vi.waitFor(() => expect(asked).toEqual([null, null, ['2.0']]))
    // Saved: catalogs-changed shows the page again.
    sources[0] = source('a', { version: '2.0' })
    await view.show()
    expect(text('catalog-list')).toContain('Books')
  })
})
