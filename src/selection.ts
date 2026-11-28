/**
 * Books chosen for one action (delete, mark as finished), on one page at a
 * time, by their keys. Choosing with Shift takes in every book between the
 * last one chosen and this one, in the order the page shows them.
 */
export class Selection<Page extends string> {
  /** The page being chosen on; null when nothing is being chosen. */
  page: Page | null = null
  readonly keys = new Set<string>()
  /** The book the next Shift choice runs from. */
  private anchor: string | null = null

  /** Starts choosing on `page`, anew, with `key` chosen if given. */
  start(page: Page, key?: string) {
    this.page = page
    this.keys.clear()
    this.anchor = null
    if (key != null) this.toggle(key)
  }

  /** Stops choosing: nothing is chosen. */
  clear() {
    this.page = null
    this.keys.clear()
    this.anchor = null
  }

  /** Chooses a book, or unchooses a chosen one. */
  toggle(key: string) {
    if (!this.keys.delete(key)) this.keys.add(key)
    this.anchor = key
  }

  /** Chooses every book from the last one chosen through `key`, in the page's `order`; just `key` without a start. */
  extend(order: string[], key: string) {
    const from = this.anchor == null ? -1 : order.indexOf(this.anchor)
    const to = order.indexOf(key)
    if (from < 0 || to < 0) return this.toggle(key)
    for (const k of order.slice(Math.min(from, to), Math.max(from, to) + 1)) this.keys.add(k)
    this.anchor = key
  }

  /** Chooses every book of the page. */
  all(order: string[]) {
    for (const k of order) this.keys.add(k)
  }

  /** Forgets chosen books the page no longer shows (deleted, read elsewhere). */
  keep(order: string[]) {
    const shown = new Set(order)
    for (const k of this.keys) if (!shown.has(k)) this.keys.delete(k)
    if (this.anchor != null && !shown.has(this.anchor)) this.anchor = null
  }
}
