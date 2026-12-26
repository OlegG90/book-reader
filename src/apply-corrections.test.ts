// @vitest-environment jsdom
import { invoke } from '@tauri-apps/api/core'
import * as CFI from 'reader-core/foliate-js/epubcfi.js'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { applyCorrections, spotsOf, type Spot } from './apply-corrections'
import { makeBook } from 'reader-core/foliate-js/view.js'
import type { OpenedBook } from './carry-over'
import type { Correction } from './corrections'
import type { LibraryBook } from './library'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('reader-core/foliate-js/view.js', () => ({ makeBook: vi.fn() }))

/** A book of these sections, without a way of its own to find a CFI, as a short FB2 has none. */
const opened = (sections: [string | number, string][]): OpenedBook => ({
  sections: sections.map(([id, body]) => ({ id, createDocument: () => new DOMParser().parseFromString(`<html xmlns="http://www.w3.org/1999/xhtml"><head/><body><p>${body}</p></body></html>`, 'application/xhtml+xml') })),
})

/** A correction of `text`, found in the paragraph of section `index`. */
function noted(id: string, index: number, within: string, text: string, fix: string): Correction {
  const doc = new DOMParser().parseFromString(`<html xmlns="http://www.w3.org/1999/xhtml"><head/><body><p>${within}</p></body></html>`, 'application/xhtml+xml')
  const range = doc.createRange()
  const node = doc.querySelector('p')!.firstChild!
  range.setStart(node, within.indexOf(text))
  range.setEnd(node, within.indexOf(text) + text.length)
  return { id, cfi: CFI.joinIndir(CFI.fake.fromIndex(index), CFI.fromRange(range)), fraction: 0, chapter: 'One', text, fix, before: '', after: '', changed: 7 }
}

describe('spotsOf', () => {
  const [first, second] = ['One wrnog  word.', 'And teh other.']
  const corrections = [noted('a', 0, first, 'wrnog', 'wrong'), noted('b', 1, second, 'teh', 'the'), { ...noted('c', 0, first, 'word', 'x'), cfi: 'epubcfi(/6/90!/4/2)' }]

  it('counts in the chapter of an EPUB', async () => {
    expect(await spotsOf(opened([['one.xhtml', first], ['two.xhtml', second]]), corrections)).toEqual([
      { id: 'a', changed: 7, file: 'one.xhtml', offset: 3, total: 13 },
      { id: 'b', changed: 7, file: 'two.xhtml', offset: 3, total: 12 },
      { id: 'c', changed: 7, file: null, offset: null, total: 25 },
    ])
  })

  it('names the chapter also when the place in it is lost', async () => {
    const lost = { ...corrections[1], cfi: 'epubcfi(/6/4!/4/90/1:3)' }
    expect(await spotsOf(opened([['one.xhtml', first], ['two.xhtml', second]]), [lost])).toEqual([{ id: 'b', changed: 7, file: 'two.xhtml', offset: null, total: 12 }])
  })

  it('counts in the whole text of an FB2', async () => {
    const spots = await spotsOf(opened([[0, first], [1, second]]), corrections)
    expect(spots.map(({ file, offset, total }) => [file, offset, total])).toEqual([[null, 3, 25], [null, 16, 25], [null, null, 25]])
  })
})

describe('applyCorrections', () => {
  const book = { key: 'A/Book.FB2', fingerprint: 'fp', title: 'Book' } as LibraryBook
  let fates: Record<string, string>

  beforeEach(() => {
    HTMLDialogElement.prototype.showModal ??= () => {}
    HTMLDialogElement.prototype.close ??= () => {}
    vi.mocked(makeBook).mockResolvedValue(opened([[0, 'One wrnog  word.'], [1, 'And teh other.']]) as never)
    const corrections = [noted('b', 1, 'And teh other.', 'teh', 'the'), noted('a', 0, 'One wrnog  word.', 'wrnog', 'wrong')]
    vi.mocked(invoke).mockReset()
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      if (command === 'book_places') return { position: null, bookmarks: [], corrections }
      if (command === 'read_library_book') return new ArrayBuffer(0)
      if (command === 'check_corrections') return fates
      return 'A/Book (2).fb2'
    })
  })
  afterEach(() => document.querySelectorAll('dialog').forEach(d => d.remove()))

  /** Waits for the button of an open dialog and presses it; returns the dialog's list. */
  async function answer(label: string) {
    const button = await vi.waitFor(() => {
      const found = [...document.querySelectorAll('dialog button')].find(b => b.textContent === label)
      if (!found) throw new Error('not asked yet')
      return found as HTMLButtonElement
    })
    const lines = [...document.querySelectorAll('dialog li')].map(li => [li.firstChild!.textContent, li.querySelector('span')?.textContent, li.className])
    button.click()
    return lines
  }

  it('lists the corrections in book order before it writes the copy', async () => {
    fates = { a: 'ready', b: 'missing' }
    const done = applyCorrections(book)
    expect(await answer('Write a copy')).toEqual([
      ['wrnog → wrong', 'One', ''],
      ['teh → the', 'One · not found in the text', 'off'],
    ])
    expect(await done).toBe('A/Book (2).fb2')
    // foliate-js tells an FB2 by its name.
    expect((vi.mocked(makeBook).mock.lastCall![0] as unknown as File).name).toBe('book.fb2')
    const [, sent] = vi.mocked(invoke).mock.calls.find(([command]) => command === 'apply_corrections')!
    expect((sent as { spots: Spot[] }).spots.map(s => s.id)).toEqual(['a', 'b'])
  })

  it('writes nothing on Cancel, or when no text was found', async () => {
    fates = { a: 'ready', b: 'ready' }
    let done = applyCorrections(book)
    await answer('Cancel')
    expect(await done).toBeNull()
    fates = {}
    done = applyCorrections(book)
    await answer('OK')
    expect(await done).toBeNull()
    expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'apply_corrections')).toBe(false)
  })
})
