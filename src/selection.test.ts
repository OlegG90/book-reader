import { describe, expect, it } from 'vitest'
import { Selection } from './selection'

const order = ['a', 'b', 'c', 'd', 'e']
const chosen = (s: Selection<string>) => [...s.keys].sort()

describe('Selection', () => {
  it('starts on a page, with or without a book', () => {
    const s = new Selection<'books' | 'recent'>()
    s.start('books')
    expect([s.page, chosen(s)]).toEqual(['books', []])
    s.start('recent', 'b')
    expect([s.page, chosen(s)]).toEqual(['recent', ['b']])
    s.clear()
    expect([s.page, chosen(s)]).toEqual([null, []])
  })

  it('toggles a book', () => {
    const s = new Selection<string>()
    s.start('books', 'a')
    s.toggle('c')
    s.toggle('a')
    expect(chosen(s)).toEqual(['c'])
  })

  it('takes in a range with Shift, either way', () => {
    const s = new Selection<string>()
    s.start('books', 'b')
    s.extend(order, 'd')
    expect(chosen(s)).toEqual(['b', 'c', 'd'])
    s.toggle('a')
    s.extend(order, 'a')
    s.start('books', 'e')
    s.extend(order, 'c')
    expect(chosen(s)).toEqual(['c', 'd', 'e'])
  })

  it('chooses just the book when Shift has no start', () => {
    const s = new Selection<string>()
    s.start('books')
    s.extend(order, 'c')
    expect(chosen(s)).toEqual(['c'])
  })

  it('chooses all, and forgets books no longer shown', () => {
    const s = new Selection<string>()
    s.start('books', 'e')
    s.all(order)
    expect(chosen(s)).toEqual(order)
    s.keep(['a', 'b'])
    expect(chosen(s)).toEqual(['a', 'b'])
    // The anchor went with "e": Shift chooses just the book.
    s.toggle('b')
    s.keep(['a'])
    s.extend(['a', 'x', 'y'], 'y')
    expect(chosen(s)).toEqual(['a', 'y'])
  })
})
