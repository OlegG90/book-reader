import { invoke } from '@tauri-apps/api/core'
import type { ModuleInfo } from './settings-panel'
import { MODULE } from './modules'
/** What the backend reports about OPDS catalogs (see catalog.rs / opds.rs). */

/** The version of OPDS a catalog is read in. */
export type OpdsVersion = '1.x' | '2.0'

export interface Source {
  id: string
  name: string
  url: string
  user: string
  sync: boolean
  version: OpdsVersion
  /** Saved with its server out of reach: the catalog is looked for when it first opens. */
  unchecked: boolean
  hasPassword: boolean
}

/** A catalog found on a server when adding it. */
export interface FoundCatalog {
  version: OpdsVersion
  url: string
  title: string
}

/** A catalog to save, as `save_catalog_source` takes it (see catalog_cmds.rs). */
export interface SourceInput {
  /** Null for a new catalog. */
  id: string | null
  name: string
  url: string
  user: string
  /** Null keeps the one there is. */
  password: string | null
  sync: boolean
  /** Null to see what the server has. */
  versions: OpdsVersion[] | null
  /** Save it without asking the server, which is out of reach. */
  unchecked?: boolean
}

/** What saving came to: kept, or nothing yet, as the reader is to choose among versions or the server is out of reach. */
export type SaveOutcome =
  | { kind: 'saved'; warning: string | null }
  | { kind: 'choose'; options: FoundCatalog[] }
  | { kind: 'offline'; message: string }

/** Saves a catalog, after looking for it on its server. */
export function saveSource(input: SourceInput): Promise<SaveOutcome> {
  return invoke<SaveOutcome>('save_catalog_source', { input })
}

/** What a catalog is read in, for the reader; one not found yet has no version. */
export function sourceFormat(source: Source): string {
  return source.unchecked ? 'Not checked yet' : versionLabel(source.version)
}

/** How a version is written for the reader. */
export function versionLabel(version: OpdsVersion): string {
  return `OPDS ${version}`
}

/** Whether a catalog has a user but no password on this device, as one that came from another device does. */
export function needsPassword(source: Source): boolean {
  return !!source.user && !source.hasPassword
}

export type FileFormat = 'epub' | 'fb2' | 'fb2Zip' | 'pdf'

export interface BookFile {
  href: string
  format: FileFormat
}

/** A book's title and authors, as its file or a catalog has them. */
export interface BookName {
  title: string
  authors: string[]
}

export interface CatalogBook extends BookName {
  kind: 'book'
  id: string
  summary: string
  cover: string | null
  files: BookFile[]
}

export interface CatalogFolder {
  kind: 'folder'
  title: string
  href: string
  summary: string
}

export type CatalogEntry = CatalogBook | CatalogFolder

export interface Feed {
  title: string
  entries: CatalogEntry[]
  next: string | null
}

const EXTENSION_FORMAT: Record<string, FileFormat> = { epub: 'epub', fb2: 'fb2', 'fb2.zip': 'fb2Zip', fbz: 'fb2Zip', pdf: 'pdf' }
let formatOrder: FileFormat[] = ['epub', 'fb2Zip', 'fb2', 'pdf']
let formatLabels: Record<FileFormat, string> = { epub: 'EPUB', fb2: 'FB2', fb2Zip: 'FB2', pdf: 'PDF' }
let formatModule: Record<FileFormat, string> = { epub: MODULE.epub, fb2: MODULE.fb2, fb2Zip: MODULE.fb2, pdf: MODULE.pdf }
let formatsOff = new Set<string>()

/** Learns the formats from the backend's module list: order, labels and switches. */
export function setFormats(modules: ModuleInfo[]) {
  const order: FileFormat[] = []
  const labels = {} as Record<FileFormat, string>
  const owners = {} as Record<FileFormat, string>
  const off = new Set<string>()
  for (const m of modules) {
    if (m.kind !== 'format') continue
    if (!m.enabled) off.add(m.id)
    for (const ext of m.extensions) {
      const format = EXTENSION_FORMAT[ext]
      if (!format || order.includes(format)) continue
      order.push(format)
      labels[format] = m.label
      owners[format] = m.id
    }
  }
  if (!order.length) return
  formatOrder = order
  formatLabels = labels
  formatModule = owners
  formatsOff = off
}

/** The label for a download button. */
export function formatLabel(format: FileFormat): string {
  return formatLabels[format]
}

/** Whether the format's module is turned off. */
export function formatOff(format: FileFormat): boolean {
  return formatsOff.has(formatModule[format])
}

/** The file downloaded by default: the enabled formats in backend order. */
export function preferredFile(files: BookFile[]): BookFile | undefined {
  for (const format of formatOrder) {
    if (formatOff(format)) continue
    const file = files.find(f => f.format === format)
    if (file) return file
  }
  return undefined
}

const fold = (text: string) =>
  text
    .toLocaleLowerCase()
    .normalize('NFKD')
    .replace(/\p{M}/gu, '')
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim()

/** Last word of a name: authors are written "First Last" in feeds and in the library alike. */
const surname = (author: string) => fold(author).split(' ').pop() ?? ''

/** A library book as the catalog's list compares it: by its file's name, or by the one its catalog gave it. */
export interface KnownBook extends BookName {
  /** What the catalog it was downloaded from calls it. */
  catalogName: BookName | null
}

/**
 * The library's book that seems to be this one: the same title and the first
 * author's surname, in the file or in the catalog it was downloaded from.
 * Only a hint for the list; downloading checks the content.
 */
export function findInLibrary<Book extends KnownBook>(book: BookName, library: Book[]): Book | undefined {
  const title = fold(book.title)
  const author = surname(book.authors[0] ?? '')
  const same = (name: BookName | null) => !!name && fold(name.title) === title && surname(name.authors[0] ?? '') === author
  return library.find(b => same(b) || same(b.catalogName))
}

/** The catalog sources, or none when they can't be read. */
export async function fetchSources(): Promise<Source[]> {
  return invoke<Source[]>('catalog_sources').catch((e): Source[] => {
    console.error(e)
    return []
  })
}
