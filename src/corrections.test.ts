import { describe, expect, it } from 'vitest'
import { correctionLabel, inBookOrder, isCorrectable, overlapping, type Correction } from './corrections'

/** A correction in paragraph `p` of section `section`, from character `from` to `to`. */
const at = (section: number, p: number, from: number, to: number) =>
  ({ id: `${section}/${p}/${from}`, cfi: `epubcfi(/6/${section}!/4/${p},/1:${from},/1:${to})`, text: 'x', fix: 'y' }) as Correction

describe('corrections', () => {
  it('finds the one a selection runs into, not one beside it', () => {
    const list = [at(4, 2, 10, 15), at(4, 6, 0, 5)]
    expect(overlapping(list, at(4, 2, 10, 15).cfi)).toBe(list[0])
    expect(overlapping(list, at(4, 2, 14, 20).cfi)).toBe(list[0])
    expect(overlapping(list, at(4, 2, 12, 13).cfi)).toBe(list[0])
    expect(overlapping(list, at(4, 2, 15, 20).cfi)).toBeUndefined()
    expect(overlapping(list, at(6, 2, 10, 15).cfi)).toBeUndefined()
  })

  it('stands in book order', () => {
    const list = [at(6, 2, 0, 5), at(4, 10, 0, 5), at(4, 2, 0, 5)]
    expect(inBookOrder(list)).toEqual([list[2], list[1], list[0]])
  })

  it('takes a short selection in one paragraph', () => {
    const selection = { cfi: '', text: 'wrnog', before: '', after: '', oneParagraph: true, rect: {} as DOMRect }
    expect(isCorrectable(selection)).toBe(true)
    expect(isCorrectable({ ...selection, oneParagraph: false })).toBe(false)
    expect(isCorrectable({ ...selection, text: 'x'.repeat(201) })).toBe(false)
  })

  it('says what it should read', () => {
    expect(correctionLabel({ text: 'wrnog', fix: 'wrong' })).toBe('wrnog → wrong')
    expect(correctionLabel({ text: 'two\n  words', fix: 'one' })).toBe('two words → one')
    expect(correctionLabel({ text: 'the the', fix: '' })).toBe('the the → (taken out)')
  })
})
