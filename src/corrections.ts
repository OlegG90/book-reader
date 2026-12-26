import * as CFI from 'reader-core/foliate-js/epubcfi.js'
import type { TextSelection } from 'reader-core'

/** What the reader noted to correct in a book's text. The book's file stays as it is. */
export interface Correction {
  id: string
  /** Where the wrong text is, as a range. */
  cfi: string
  fraction: number
  /** The chapter it is in, when the book has one there. */
  chapter: string
  /** The wrong text, as the book has it. */
  text: string
  /** What should stand there; nothing takes the text out. */
  fix: string
  /** The text right around it, to know the place by. */
  before: string
  after: string
  /** When it was last changed, in Unix milliseconds: set by the backend. */
  changed?: number
}

/** A longer selection is no slip in a word or two. */
const LONGEST = 200

/** Whether a selection can be corrected: a short piece of one paragraph. */
export const isCorrectable = (selection: TextSelection) => selection.oneParagraph && selection.text.length <= LONGEST

/** The correction the selected text runs into, if any: that one is changed instead of adding another over it. */
export const overlapping = (list: Correction[], cfi: string) =>
  list.find(c => CFI.compare(CFI.collapse(c.cfi), CFI.collapse(cfi, true)) < 0 && CFI.compare(CFI.collapse(cfi), CFI.collapse(c.cfi, true)) < 0)

/** The corrections in book order. */
export const inBookOrder = (list: Correction[]) => [...list].sort((a, b) => CFI.compare(a.cfi, b.cfi))

/** A text as one line, as it reads on the page: in the book's file it may be broken over two. */
export const oneLine = (text: string) => text.replace(/[ \t\r\n]+/g, ' ')

/** "wrnog → wrong", as the list and the menu show it. */
export const correctionLabel = ({ text, fix }: Pick<Correction, 'text' | 'fix'>) => `${oneLine(text)} → ${fix || '(taken out)'}`
