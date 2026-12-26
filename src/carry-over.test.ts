// @vitest-environment jsdom
import * as CFI from 'reader-core/foliate-js/epubcfi.js'
import { describe, expect, it } from 'vitest'
import { matchOffset, matchPiece, moveCorrections, movePlaces, placesFor, type OpenedBook } from './carry-over'

/** A book of these section bodies, as foliate-js opens one. */
function book(...bodies: string[]): OpenedBook {
  return {
    sections: bodies.map(body => ({
      createDocument: () => new DOMParser().parseFromString(`<html xmlns="http://www.w3.org/1999/xhtml"><head><title>T</title></head><body>${body}</body></html>`, 'application/xhtml+xml'),
      size: body.length,
    })),
    resolveCFI(cfi) {
      const parts = CFI.parse(cfi)
      const index = CFI.fake.toIndex((parts.parent ?? parts).shift())
      return { index, anchor: (doc: Document) => CFI.toRange(doc, parts) }
    },
  }
}

/** The CFI of `words` in a section of a book. */
async function cfiOf(of: OpenedBook, index: number, words: string): Promise<string> {
  const doc = (await of.sections[index].createDocument!())!
  const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT)
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const at = node.nodeValue!.indexOf(words)
    if (at < 0) continue
    const range = doc.createRange()
    range.setStart(node, at)
    range.collapse(true)
    return CFI.joinIndir(CFI.fake.fromIndex(index), CFI.fromRange(range))
  }
  throw new Error(`no "${words}"`)
}

/** The text a CFI points at. */
async function textAt(of: OpenedBook, cfi: string): Promise<string> {
  const { index, anchor } = of.resolveCFI!(cfi)!
  const range = anchor((await of.sections[index].createDocument!())!) as Range
  return range.startContainer.nodeValue!.slice(range.startOffset)
}

const broken = book(
  '<p>Header</p><p>The harbour lay quiet under the first snow, and the</p>\n<p>ferry had not come since Tuesday.</p>',
  '<p>Header</p><p>Nobody in the town could say who had rung the</p><p>bell, but <i>everyone</i> had heard it, twice, before the lamps went out.</p>',
)
const repaired = book(
  '<h1>One</h1><p>The harbour lay quiet under the first snow, and the ferry had not come since Tuesday.</p>' +
    '<p>Nobody in the town could say who had rung the bell, but <i>everyone</i> had heard it, twice, before the lamps went out.</p>',
)

describe('movePlaces', () => {
  it('finds the place by its text, in joined paragraphs and other sections', async () => {
    const places = [
      { cfi: await cfiOf(broken, 0, 'ferry had'), fraction: 0.2, chapter: 'One' },
      { cfi: await cfiOf(broken, 1, 'everyone'), fraction: 0.8, chapter: 'Two' },
    ]
    const moved = await movePlaces(broken, repaired, places)
    expect(await textAt(repaired, moved[0].cfi)).toMatch(/^ferry had not come/)
    expect(await textAt(repaired, moved[1].cfi)).toBe('everyone')
    expect(moved.map(m => m.chapter)).toEqual(['One', 'Two'])
    expect(moved[0].fraction).toBeGreaterThan(0.2)
    expect(moved[1].fraction).toBeGreaterThan(moved[0].fraction)
    expect(moved[1].fraction).toBeLessThan(1)
  })

  it('takes the text further on when the repair took the place itself out', async () => {
    const [moved] = await movePlaces(broken, repaired, [{ cfi: await cfiOf(broken, 1, 'Header'), fraction: 0.5 }])
    expect(await textAt(repaired, moved.cfi)).toMatch(/^Nobody in the town/)
  })

  it('goes by the share when the CFI leads nowhere', async () => {
    const [moved] = await movePlaces(broken, repaired, [{ cfi: 'epubcfi(/6/40!/4/2/1:0)', fraction: 0 }])
    expect(moved.cfi).toMatch(/^epubcfi\(/)
    expect(moved.fraction).toBeLessThan(0.2)
  })

  it('keeps a finished book finished, and a place without a CFI as it is', async () => {
    const cfi = await cfiOf(broken, 0, 'ferry had')
    const moved = await movePlaces(broken, repaired, [{ cfi, fraction: 1 }, { cfi: '', fraction: 1 }])
    expect(moved[0].fraction).toBe(1)
    expect(moved[1]).toEqual({ cfi: '', fraction: 1 })
  })
})

describe('placesFor', () => {
  it("adds the old book's bookmarks to the copy's own, once each and in book order", async () => {
    const position = { cfi: await cfiOf(broken, 0, 'ferry had'), fraction: 0.2 }
    const late = { cfi: await cfiOf(broken, 1, 'everyone'), fraction: 0.8, chapter: 'Two' }
    const first = await placesFor(broken, repaired, { position, bookmarks: [late], corrections: [] }, { bookmarks: [], corrections: [] })
    expect(await textAt(repaired, first.position!.cfi)).toMatch(/^ferry had/)
    const own = { cfi: await cfiOf(repaired, 0, 'harbour'), fraction: 0.05, chapter: 'One' }
    const again = await placesFor(broken, repaired, { position: null, bookmarks: [late], corrections: [] }, { bookmarks: [...first.bookmarks, own], corrections: [] })
    expect(again).toEqual({ position: null, bookmarks: [own, ...first.bookmarks], corrections: [] })
  })
})

describe('moveCorrections', () => {
  /** A correction of `text`, found in the first section by its words. */
  async function correction(of: OpenedBook, text: string) {
    const doc = (await of.sections[0].createDocument!())!
    const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT)
    const range = doc.createRange()
    let found = false
    for (let node = walker.nextNode(); node && !found; node = walker.nextNode()) {
      const at = node.nodeValue!.indexOf(text)
      if (at < 0) continue
      range.setStart(node, at)
      range.setEnd(node, at + text.length)
      found = true
    }
    return { id: text, cfi: CFI.joinIndir(CFI.fake.fromIndex(0), CFI.fromRange(range)), fraction: 0.1, chapter: '', text, fix: 'x', before: '', after: '' }
  }

  /** The text a correction's range holds in a book. */
  async function held(of: OpenedBook, cfi: string) {
    const target = of.resolveCFI!(cfi)!
    return String(target.anchor((await of.sections[target.index].createDocument!())!))
  }

  it('finds the same words in the copy', async () => {
    const from = book('<p>In the morning the ferry</p><p>had already gone from the harbour, and nobody knew.</p>')
    const to = book('<p>In the morning the ferry had already gone from the harbour, and nobody knew.</p>')
    const [moved] = await moveCorrections(from, to, [await correction(from, 'already gone')])
    expect(await held(to, moved.cfi)).toBe('already gone')
    expect(moved).toMatchObject({ id: 'already gone', text: 'already gone', fix: 'x' })
  })

  it("keeps one whose words the copy hasn't, on a point that doesn't hold them", async () => {
    const from = book('<p>In the morning the fer- ry had already gone from the harbour, and nobody knew.</p>')
    const to = book('<p>In the morning the ferry had already gone from the harbour, and nobody knew.</p>')
    const [moved] = await moveCorrections(from, to, [await correction(from, 'fer- ry')])
    expect(moved.text).toBe('fer- ry')
    expect(await held(to, moved.cfi)).toBe('')
  })

  it('finds words beside a piece the repair took out', async () => {
    const from = book('<p>In the morning the ferry had already gone</p><p>12 CHAPTER ONE</p><p>from the harbour, and nobody knew where it went.</p>')
    const to = book('<p>In the morning the ferry had already gone from the harbour, and nobody knew where it went.</p>')
    const moved = await moveCorrections(from, to, await Promise.all(['ferry', 'gone', 'from'].map(text => correction(from, text))))
    expect(await Promise.all(moved.map(c => held(to, c.cfi)))).toEqual(['ferry', 'gone', 'from'])
  })

  it('keeps the later version of a correction the copy has already', async () => {
    const from = book('<p>In the morning the fer- ry had already gone from the harbour, and nobody knew.</p>')
    const to = book('<p>In the morning the ferry had already gone from the harbour, and nobody knew.</p>')
    const [older, newer] = [5, 6].map(changed => ({ id: 'same', fix: `at ${changed}`, changed }))
    const old = { ...(await correction(from, 'fer- ry')), ...newer }
    const own = { ...(await correction(to, 'ferry')), ...older }
    const join = async (a: typeof old, b: typeof own) =>
      (await placesFor(from, to, { position: null, bookmarks: [], corrections: [a] }, { bookmarks: [], corrections: [b] })).corrections.map(c => c.fix)
    expect(await join(old, own)).toEqual(['at 6'])
    expect(await join({ ...old, ...older }, { ...own, ...newer })).toEqual(['at 6'])
  })

  it('joins both copies\' corrections, those not found too', async () => {
    const from = book('<p>In the morning the fer- ry and the oth- er boat had gone from the harbour, and nobody knew.</p>')
    const to = book('<p>In the morning the ferry and the other boat had gone from the harbour, and nobody knew.</p>')
    const old = { position: null, bookmarks: [], corrections: [await correction(from, 'fer- ry'), await correction(from, 'oth- er'), await correction(from, 'harbour')] }
    const own = { ...(await correction(to, 'harbour')), id: 'own' }
    const { corrections } = await placesFor(from, to, old, { bookmarks: [], corrections: [own] })
    expect(corrections.map(c => c.id).sort()).toEqual(['fer- ry', 'oth- er', 'own'])
  })
})

describe('matchPiece', () => {
  it('knows nothing when neither side is there', () => {
    expect(matchPiece('a'.repeat(100), 'b'.repeat(100), 50, 5)).toBeNull()
  })
})

describe('matchOffset', () => {
  it('takes the likeness nearest to the same share', () => {
    const verse = 'andthebellrangoutoverthewater'
    const text = verse + 'x'.repeat(200) + verse + 'y'.repeat(200) + verse
    expect(matchOffset(text, text, 0)).toBe(0)
    const last = text.lastIndexOf(verse)
    expect(matchOffset('zz' + text, text, last + 2)).toBe(last)
  })

  it('stays within a text that has nothing alike', () => {
    expect(matchOffset('a'.repeat(100), 'b'.repeat(50), 80)).toBe(40)
    expect(matchOffset('', 'b', 0)).toBe(0)
  })
})
