import { invoke } from '@tauri-apps/api/core'
import { makeBook } from 'reader-core/foliate-js/view.js'
import { busyDialog, confirmDialog, tellDialog } from './book-menu'
import { bookFile, pointOf, readText, type OpenedBook, type Places } from './carry-over'
import { correctionLabel, inBookOrder, type Correction } from './corrections'
import type { LibraryBook } from './library'

/** Where a correction's text is in the book's file, for the backend to write it there. Offsets leave white space out. */
export interface Spot {
  id: string
  /** The version of the correction that is shown to the reader. */
  changed: number
  /** The chapter's file in an EPUB; null for an FB2, which is one text. */
  file: string | null
  /** Null when the correction's place can't be found: then its text is looked for. */
  offset: number | null
  /** The length of that whole text. */
  total: number
}

/** What the backend says about a correction: it goes into the text, isn't found there, or a later one changes the same words. */
type Fate = 'ready' | 'missing' | 'overlaps'

/** What the list says of a correction that stays out. */
const LEFT_OUT: Record<Exclude<Fate, 'ready'>, string> = {
  missing: 'not found in the text',
  overlaps: 'a later correction changes the same words',
}

/** Finds the corrections of an opened book in its files. */
export async function spotsOf(book: OpenedBook, corrections: Correction[]): Promise<Spot[]> {
  const { sections, text } = await readText(book)
  const spots: Spot[] = []
  for (const { id, cfi, changed = 0 } of corrections) {
    const point = await pointOf(book, cfi)
    const section = point && sections[point.index]
    const file = point && book.sections[point.index].id
    spots.push(
      section && typeof file === 'string'
        ? { id, changed, file, offset: point.before, total: section.text.length }
        : { id, changed, file: null, offset: section && point.before !== null ? section.start + point.before : null, total: text.length },
    )
  }
  return spots
}

/** `spotsOf` with a book's file, read without showing it. */
async function spotsInFile(key: string, corrections: Correction[]): Promise<Spot[]> {
  const book = (await makeBook(bookFile(await invoke<ArrayBuffer>('read_library_book', { key }), key))) as OpenedBook
  try {
    return await spotsOf(book, corrections)
  } finally {
    book.destroy?.()
  }
}

/**
 * Shows which of a book's corrections can go into its text, and once the
 * reader agrees has a corrected copy made beside it. Resolves to the copy's
 * key, or null when none is made; rejects when it fails.
 */
export async function applyCorrections(book: LibraryBook): Promise<string | null> {
  const look = async () => {
    // The clouds are asked for the latest corrections.
    const corrections = inBookOrder((await invoke<Places>('book_places', { fingerprint: book.fingerprint })).corrections)
    const spots = await spotsInFile(book.key, corrections)
    return { corrections, spots, fates: await invoke<Record<string, Fate>>('check_corrections', { key: book.key, spots }) }
  }
  const { corrections, spots, fates } = await busyDialog(`Looking for the corrections of “${book.title}”…`, look())
  const fateOf = (c: Correction) => fates[c.id] ?? 'missing'
  const list = corrections.map(c => {
    const fate = fateOf(c)
    return { text: correctionLabel(c), note: [c.chapter, fate === 'ready' ? '' : LEFT_OUT[fate]].filter(Boolean).join(' · '), off: fate !== 'ready' }
  })
  const ready = corrections.filter(c => fateOf(c) === 'ready').length
  if (!ready) {
    await tellDialog({ title: 'No corrections to write', text: `None of the corrections of “${book.title}” was found in its text. The book was left as it is.`, list })
    return null
  }
  const some = ready < corrections.length ? `${ready} of ${corrections.length} corrections` : ready === 1 ? 'The correction' : `All ${ready} corrections`
  const ok = await confirmDialog({
    title: `Write the corrections into “${book.title}”?`,
    text: `${some} will be written into a new copy, put in the library beside the book; the book itself stays as it is.`,
    list,
    confirm: 'Write a copy',
    harmless: true,
  })
  return ok ? busyDialog(`Writing the corrected copy of “${book.title}”…`, invoke<string>('apply_corrections', { key: book.key, spots })) : null
}
