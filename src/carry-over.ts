/** Finds places of one copy of a book in another copy of it, whose paragraphs were joined anew: by the text around them. */
import * as CFI from 'reader-core/foliate-js/epubcfi.js'
import { makeBook } from 'reader-core/foliate-js/view.js'
import type { Bookmark } from './bookmarks'
import { FINISHED_AT } from './library'

/** A place kept for a book: its position, or a bookmark (which has more to it). */
export interface Place {
  cfi: string
  fraction: number
}

/** What is used of a book foliate-js opened. */
export interface OpenedBook {
  sections: { createDocument?: () => Document | Promise<Document>; cfi?: string; size?: number; linear?: string }[]
  resolveCFI?(cfi: string): { index: number; anchor: (doc: Document) => Range | Element | null } | null
  destroy?(): void
}

/** A section's text without its white space, and where it starts in the book's. */
interface Section {
  text: string
  start: number
}

/**
 * How much text names a place: less when the longer piece runs into something
 * the repair took out. When the place itself was taken out, it is looked for
 * further on.
 */
const SNIPPETS = [60, 24]
const REACH = 400
/** A shorter piece (at the book's end) may stand anywhere, so it names nothing. */
const SHORTEST = 12

/** The text without its white space. */
const strip = (text: string) => text.replace(/\s+/g, '')

/**
 * Reads all of a book's text. White space is left out: joining paragraphs
 * changes only that. The parsed sections aren't kept: two whole books of them
 * are a lot for a phone.
 */
async function readText(book: OpenedBook): Promise<{ sections: Section[]; text: string }> {
  const sections: Section[] = []
  let text = ''
  for (const section of book.sections) {
    const doc = await section.createDocument?.()
    const own = strip(doc?.body?.textContent ?? '')
    sections.push({ text: own, start: text.length })
    text += own
  }
  return { sections, text }
}

/** Where a CFI points in the book's text, or null when it leads nowhere. */
async function offsetOf(book: OpenedBook, sections: Section[], cfi: string): Promise<number | null> {
  try {
    const target = book.resolveCFI?.(cfi)
    if (!target) return null
    const doc = await book.sections[target.index]?.createDocument?.()
    const at = doc && target.anchor(doc)
    if (!at) return null
    const before = doc.createRange()
    before.setStart(doc.body, 0)
    if ('startContainer' in at) before.setEnd(at.startContainer, at.startOffset)
    else before.setEndBefore(at)
    return sections[target.index].start + strip(before.toString()).length
  } catch {
    return null
  }
}

/** The CFI of the character at `offset` of the book's text, and the share of the book before it. */
async function placeAt(book: OpenedBook, sections: Section[], offset: number): Promise<Place | null> {
  const index = sections.reduce((last, s, i) => (s.text && s.start <= offset ? i : last), -1)
  const section = sections[index]
  const doc = await book.sections[index]?.createDocument?.()
  if (!doc) return null
  const inside = Math.min(offset - section.start, section.text.length - 1)
  const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_CDATA_SECTION)
  let left = inside
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const text = node.nodeValue ?? ''
    const length = strip(text).length
    if (left >= length) {
      left -= length
      continue
    }
    let at = 0
    while (/\s/.test(text[at]) || left-- > 0) at++
    const range = doc.createRange()
    range.setStart(node, at)
    range.collapse(true)
    const base = book.sections[index].cfi ?? CFI.fake.fromIndex(index)
    return { cfi: CFI.joinIndir(base, CFI.fromRange(range)), fraction: shareBefore(book, index, inside / section.text.length) }
  }
  return null
}

/** The share of the book before a point of a section, counted by the sections' sizes as the reading window does. */
function shareBefore(book: OpenedBook, index: number, inSection: number): number {
  const sizes = book.sections.map(s => (s.linear !== 'no' && s.size ? s.size : 0))
  const sum = (list: number[]) => list.reduce((a, b) => a + b, 0)
  return (sum(sizes.slice(0, index)) + inSection * sizes[index]) / (sum(sizes) || 1)
}

/**
 * Where the text at `offset` of `from` stands in `to`: the likeness nearest
 * to the same share of the book. When the repair took that very text out (a
 * repeated heading), the text a little further on; when there is none, the
 * same share.
 */
export function matchOffset(from: string, to: string, offset: number): number {
  const ratio = from.length ? to.length / from.length : 0
  for (let start = offset; start <= offset + REACH; start++) {
    const expected = Math.floor(start * ratio)
    for (const length of SNIPPETS) {
      const snippet = from.slice(start, start + length)
      if (snippet.length < SHORTEST) break
      const after = to.indexOf(snippet, expected)
      const before = to.lastIndexOf(snippet, expected)
      if (after < 0 && before < 0) continue
      if (before < 0) return after
      if (after < 0) return before
      return after - expected < expected - before ? after : before
    }
  }
  return Math.floor(offset * ratio)
}

/**
 * The same places in another copy of the book, everything else about them
 * kept. A book read to the end stays so, and a place without a CFI (a book
 * only marked as finished) stays as it is.
 */
export async function movePlaces<T extends Place>(from: OpenedBook, to: OpenedBook, places: T[]): Promise<T[]> {
  const [old, next] = [await readText(from), await readText(to)]
  const moved: T[] = []
  for (const place of places) {
    const offset = place.cfi ? ((await offsetOf(from, old.sections, place.cfi)) ?? place.fraction * old.text.length) : null
    const found = offset === null ? null : await placeAt(to, next.sections, matchOffset(old.text, next.text, Math.floor(offset)))
    if (offset !== null && !found) throw new Error('The repaired copy has no text')
    moved.push(found ? { ...place, cfi: found.cfi, fraction: place.fraction >= FINISHED_AT ? place.fraction : found.fraction } : place)
  }
  return moved
}

/** What a device keeps of a book: where it was left and its bookmarks. */
export interface Places {
  position: Place | null
  bookmarks: Bookmark[]
}

/**
 * What the repaired copy gets of the old book's places: the position (the
 * backend keeps the copy's own, if it was read), and the bookmarks of both in
 * book order, one for each point.
 */
export async function placesFor(from: OpenedBook, to: OpenedBook, old: Places, own: Bookmark[]): Promise<Places> {
  const moved = await movePlaces<Place>(from, to, [...(old.position ? [old.position] : []), ...old.bookmarks])
  const position = old.position ? moved.shift()! : null
  const marks = [...own, ...(moved as Bookmark[])]
  const bookmarks = marks.filter((mark, i) => marks.findIndex(other => other.cfi === mark.cfi) === i)
  return { position, bookmarks: bookmarks.sort((a, b) => a.fraction - b.fraction) }
}

/** `placesFor` with two EPUB files, read without showing them, and only when there is a place to find. */
export async function placesInFile(from: ArrayBuffer, to: ArrayBuffer, old: Places, own: Bookmark[]): Promise<Places> {
  if (!old.position?.cfi && !old.bookmarks.length) return { position: old.position, bookmarks: own }
  const opened: OpenedBook[] = []
  try {
    for (const bytes of [from, to]) opened.push((await makeBook(new File([bytes], 'book.epub'))) as OpenedBook)
    return await placesFor(opened[0], opened[1], old, own)
  } finally {
    for (const book of opened) book.destroy?.()
  }
}
