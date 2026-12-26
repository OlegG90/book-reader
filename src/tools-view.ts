import { el } from 'reader-core'

/** The Python the tools run with. */
export interface Python {
  path: string
  version: string
}

/** What the Tools page asks the app to do. */
export interface ToolsActions {
  /** Has the reader pick `python.exe`. */
  pickPython(): void
}

/**
 * The Tools page (desktop): what each tool for the reader's books does and
 * how to run it, and whether the Python they need is there.
 */
export function createToolsView(host: HTMLElement, actions: ToolsActions) {
  const state = el('p', { role: 'status' })
  const where = el('p', { className: 'muted path' })
  const pick = el('button', { type: 'button', textContent: 'Choose python.exe…', onclick: () => actions.pickPython() })
  host.replaceChildren(
    el('h2', { textContent: 'Tools' }),
    el('h3', { textContent: 'Repair EPUB' }),
    el('p', {
      textContent:
        'Some EPUBs have their paragraphs broken in the middle of a sentence, a paragraph for every printed line. This joins them, in a new copy of the book; the original stays as it is.',
    }),
    el('p', { className: 'muted', textContent: 'Right-click a book in the library and choose Repair EPUB…' }),
    el('h3', { textContent: 'Apply corrections' }),
    el('p', {
      textContent:
        'Writes the corrections you noted while reading into the text of an EPUB or FB2, in a new copy of the book; the original stays as it is. If the book needs Repair EPUB too, repair it first.',
    }),
    el('p', { className: 'muted', textContent: 'Right-click a book with corrections in the library and choose Apply corrections…' }),
    el('h3', { textContent: 'Python' }),
    state,
    where,
    el('p', {}, pick),
  )

  /** Shows the Python the tools run with; `null` when none was found, nothing while the app looks. */
  function show(python?: Python | null) {
    state.textContent = python
      ? `Repair EPUB is ready: it runs with Python ${python.version}.`
      : python === null
        ? 'Repair EPUB needs Python 3.10 or later, which was not found on this computer. Install it from python.org, or show where it is.'
        : 'Looking for Python…'
    where.textContent = python?.path ?? ''
  }

  show()
  return { show }
}
