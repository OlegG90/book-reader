import { invoke } from '@tauri-apps/api/core'
import { busyDialog, confirmDialog, tellDialog } from './book-menu'
import type { LibraryBook } from './library'

/** What the repair says about a book after looking at it. */
interface Report {
  status: 'broken' | 'sound'
  /** Why there is nothing to repair. */
  reason: string
  paragraphs: number
  broken: number
}

/**
 * Looks whether an EPUB's paragraphs are broken, says what it found, and once
 * the reader agrees has a repaired copy made beside it. Resolves to the
 * copy's key, or null when there is none to make; rejects when it fails.
 */
export async function repairEpub(book: LibraryBook): Promise<string | null> {
  const report = await busyDialog(`Looking at “${book.title}”…`, invoke<Report>('check_epub', { key: book.key }))
  if (report.status !== 'broken') {
    await tellDialog({ title: `“${book.title}” needs no repair`, text: `The book was left as it is: ${report.reason}.` })
    return null
  }
  const ok = await confirmDialog({
    title: `Repair “${book.title}”?`,
    text: `${report.broken.toLocaleString('en')} of its ${report.paragraphs.toLocaleString('en')} paragraphs look broken in the middle of a sentence. They are joined in a new copy, put in the library beside the book; the book itself stays as it is.`,
    confirm: 'Repair',
    harmless: true,
  })
  return ok ? busyDialog(`Repairing “${book.title}”…`, invoke<string>('repair_epub', { key: book.key })) : null
}
