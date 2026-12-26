/** Finds places of one copy of a book in another copy of it, whose paragraphs were joined anew: by the text around them. */
import * as CFI from 'reader-core/foliate-js/epubcfi.js'
import { makeBook } from 'reader-core/foliate-js/view.js'
import type { Bookmark } from './bookmarks'
import type { Correction } from './corrections'
import { FINISHED_AT } from './library'

/** A place kept for a book: its position, or a bookmark (which has more to it). */
export interface Place {
  cfi: string
  fraction: number
}

/** What is used of a book foliate-js opened. */
export interface OpenedBook {
  /** `id` is the section's file in an EPUB, its number in an FB2. */
  sections: { id?: string | number; createDocument?: () => Document | Promise<Document>; cfi?: string; size?: number; linear?: string }[]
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
/** How much text on one side of a corrected piece names its place. */
const PIECE_CONTEXTS = [24, 12]

/** The text without its white space. `corrected_copy.rs` leaves out the same characters, so that offsets agree. */
const strip = (text: string) => text.replace(/\s+/g, '')

/**
 * Reads all of a book's text. White space is left out: joining paragraphs
 * changes only that. The parsed sections aren't kept: two whole books of them
 * are a lot for a phone.
 */
export async function readText(book: OpenedBook): Promise<{ sections: Section[]; text: string }> {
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

/** Where a CFI leads, as the reading window finds it: a short FB2 has no way of its own. */
function resolveIn(book: OpenedBook, cfi: string) {
  if (book.resolveCFI) return book.resolveCFI(cfi)
  const parts = CFI.parse(cfi)
  const index = CFI.fake.toIndex((parts.parent ?? parts).shift())
  return { index, anchor: (doc: Document): Range | Element | null => CFI.toRange(doc, parts) }
}

/** The section a CFI points in and how much of its text is before that point: null when that can't be told. Null when it leads to no section. */
export async function pointOf(book: OpenedBook, cfi: string): Promise<{ index: number; before: number | null } | null> {
  let index: number | null = null
  try {
    const target = resolveIn(book, cfi)
    if (!target || !book.sections[target.index]) return null
    index = target.index
    const doc = await book.sections[target.index]?.createDocument?.()
    const at = doc && target.anchor(doc)
    if (!at) return { index, before: null }
    const before = doc.createRange()
    before.setStart(doc.body, 0)
    if ('startContainer' in at) before.setEnd(at.startContainer, at.startOffset)
    else before.setEndBefore(at)
    return { index, before: strip(before.toString()).length }
  } catch {
    return index === null ? null : { index, before: null }
  }
}

/** Where a CFI points in the book's text, or null when it leads nowhere. */
async function offsetOf(book: OpenedBook, sections: Section[], cfi: string): Promise<number | null> {
  const point = await pointOf(book, cfi)
  return point === null || point.before === null ? null : sections[point.index].start + point.before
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

/** Where `piece` stands in `text`, the likeness nearest to `expected`; -1 when it isn't there. */
function nearest(text: string, piece: string, expected: number): number {
  const after = text.indexOf(piece, expected)
  const before = text.lastIndexOf(piece, expected)
  if (before < 0 || after < 0) return Math.max(before, after)
  return after - expected < expected - before ? after : before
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
      const at = nearest(to, snippet, expected)
      if (at >= 0) return at
    }
  }
  return Math.floor(offset * ratio)
}

/**
 * Where the `length` characters at `offset` of `from` stand in `to`: known by
 * the text before them or by the text after them, since the repair may have
 * changed one of the two. Null when neither is there.
 */
export function matchPiece(from: string, to: string, offset: number, length: number): number | null {
  const expected = Math.floor(from.length ? (offset * to.length) / from.length : 0)
  for (const context of PIECE_CONTEXTS) {
    const start = Math.max(0, offset - context)
    for (const [begin, end] of [
      [start, offset + length],
      [offset, offset + length + context],
    ]) {
      const piece = from.slice(begin, end)
      if (piece.length < SHORTEST) continue
      const at = nearest(to, piece, expected)
      if (at >= 0) return at + offset - begin
    }
  }
  return null
}

/**
 * The same places in another copy of the book, everything else about them
 * kept. A book read to the end stays so, and a place without a CFI (a book
 * only marked as finished) stays as it is. `match` finds a place's text in the
 * other copy's.
 */
export async function movePlaces<T extends Place>(
  from: OpenedBook,
  to: OpenedBook,
  places: T[],
  match: (old: string, next: string, offset: number, place: T) => number = matchOffset,
): Promise<T[]> {
  const [old, next] = [await readText(from), await readText(to)]
  const moved: T[] = []
  for (const place of places) {
    const offset = place.cfi ? ((await offsetOf(from, old.sections, place.cfi)) ?? place.fraction * old.text.length) : null
    const found = offset === null ? null : await placeAt(to, next.sections, match(old.text, next.text, Math.floor(offset), place))
    if (offset !== null && !found) throw new Error('The repaired copy has no text')
    moved.push(found ? { ...place, cfi: found.cfi, fraction: place.fraction >= FINISHED_AT ? place.fraction : found.fraction } : place)
  }
  return moved
}

/**
 * The range from the point `cfi` over as much text as `text` has, when that is
 * the same text but for its white space; null when it isn't.
 */
async function widen(book: OpenedBook, cfi: string, text: string): Promise<{ cfi: string; text: string } | null> {
  const target = resolveIn(book, cfi)
  const doc = target && (await book.sections[target.index]?.createDocument?.())
  const at = doc && target.anchor(doc)
  if (!at || !('startContainer' in at)) return null
  const range = at.cloneRange()
  const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_CDATA_SECTION)
  walker.currentNode = range.startContainer
  let left = strip(text).length
  for (let node: Node | null = range.startContainer; node && left > 0; node = walker.nextNode()) {
    const value = node.nodeValue ?? ''
    let end = node === range.startContainer ? range.startOffset : 0
    for (; end < value.length && left > 0; end++) if (!/\s/.test(value[end])) left--
    if (left === 0) range.setEnd(node, end)
  }
  if (left || strip(range.toString()) !== strip(text)) return null
  const base = book.sections[target.index].cfi ?? CFI.fake.fromIndex(target.index)
  return { cfi: CFI.joinIndir(base, CFI.fromRange(range)), text: range.toString() }
}

/**
 * The corrections on the same text in another copy of the book. One whose text
 * isn't there any more goes to where it would be, and shows as not found.
 */
export async function moveCorrections(from: OpenedBook, to: OpenedBook, list: Correction[]): Promise<Correction[]> {
  if (!list.length) return []
  const places = await movePlaces(
    from,
    to,
    list,
    (old, next, offset, { text }) => matchPiece(old, next, offset, strip(text).length) ?? matchOffset(old, next, offset),
  )
  return Promise.all(places.map(async moved => ({ ...moved, ...(await widen(to, moved.cfi, moved.text)) })))
}

/** What a device keeps of a book: where it was left, its bookmarks and its corrections. */
export interface Places {
  position: Place | null
  bookmarks: Bookmark[]
  corrections: Correction[]
}

/**
 * What the repaired copy gets of the old book's places: the position (the
 * backend keeps the copy's own, if it was read), and the bookmarks and the
 * corrections of both in book order: one bookmark for each point, and one
 * correction for each piece of text. Those not found may share a point.
 */
export async function placesFor(from: OpenedBook, to: OpenedBook, old: Places, own: Omit<Places, 'position'>): Promise<Places> {
  const moved = await movePlaces<Place>(from, to, [...(old.position ? [old.position] : []), ...old.bookmarks])
  const position = old.position ? moved.shift()! : null
  // The copy may have a correction already, from a device that replaced the book earlier: its later version counts.
  const later = (await moveCorrections(from, to, old.corrections)).filter(c => !own.corrections.some(o => o.id === c.id && (o.changed ?? 0) >= (c.changed ?? 0)))
  const kept = own.corrections.filter(o => !later.some(c => c.id === o.id))
  return {
    position,
    bookmarks: joined(own.bookmarks, moved as Bookmark[], (a, b) => a.cfi === b.cfi),
    corrections: joined(kept, later, (a, b) => a.cfi === b.cfi && a.text === b.text),
  }
}

/** The copy's own places and those that came over, in book order, one of those that are the `same` (its own first). */
function joined<T extends Place>(own: T[], moved: T[], same: (a: T, b: T) => boolean): T[] {
  const all = [...own, ...moved]
  return all.filter((place, i) => all.findIndex(other => same(other, place)) === i).sort((a, b) => a.fraction - b.fraction)
}

/** A book's file as foliate-js wants it: it tells some formats by the extension, in lower case. */
export const bookFile = (bytes: ArrayBuffer, name: string) => new File([bytes], name.slice(name.lastIndexOf('/') + 1).toLowerCase())

/** `placesFor` with two books' files, read without showing them, and only when there is a place to find. */
export async function placesInFile(from: File, to: File, old: Places, own: Omit<Places, 'position'>): Promise<Places> {
  if (!old.position?.cfi && !old.bookmarks.length && !old.corrections.length) return { position: old.position, ...own }
  const opened: OpenedBook[] = []
  try {
    for (const file of [from, to]) opened.push((await makeBook(file)) as OpenedBook)
    return await placesFor(opened[0], opened[1], old, own)
  } finally {
    for (const book of opened) book.destroy?.()
  }
}
